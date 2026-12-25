//! Sessions by scope, with an LRU cap on idle shells.
//!
//! One shell per context (brief §2.5): `coord:<slug>:<repo>` for the Coordinator of each repo,
//! `thread:<slug>:<tid>` for each thread. At most [`IDLE_CAP`] idle sessions stay alive; the
//! least recently shown are ended first. A busy session (a foreground job running) is never
//! reaped, however old.

use std::collections::HashMap;
use std::fmt;

use crate::session::Session;

/// Idle sessions kept alive before the least recently used one is ended.
pub const IDLE_CAP: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ScopeKey(String);

impl ScopeKey {
    pub fn coord(slug: &str, repo: &str) -> Self {
        ScopeKey(format!("coord:{slug}:{repo}"))
    }

    pub fn thread(slug: &str, tid: &str) -> Self {
        ScopeKey(format!("thread:{slug}:{tid}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Key for a specific split pane within this base scope (`pane == 0` keeps the base key).
    pub fn with_pane(&self, pane: u32) -> Self {
        let base = self.base_str();
        if pane == 0 {
            ScopeKey(base.to_owned())
        } else {
            ScopeKey(format!("{base}\x1fpane:{pane}"))
        }
    }

    /// Base scope without any split-pane suffix.
    pub fn base(&self) -> Self {
        ScopeKey(self.base_str().to_owned())
    }

    fn base_str(&self) -> &str {
        match self.0.rsplit_once("\x1fpane:") {
            Some((base, p)) if p.parse::<u32>().is_ok() => base,
            _ => &self.0,
        }
    }

    /// Split pane id (`0` for the primary pane).
    pub fn pane_id(&self) -> u32 {
        self.0.rsplit_once("\x1fpane:").and_then(|(_, p)| p.parse().ok()).unwrap_or(0)
    }

    /// The project slug this scope belongs to.
    pub fn project(&self) -> &str {
        self.base_str().split(':').nth(1).unwrap_or("")
    }

    /// The thread id when this scope is a thread (`thread:<slug>:<tid>` or `#<pane>`), else `None`.
    pub fn thread_id(&self) -> Option<&str> {
        let mut parts = self.base_str().splitn(3, ':');
        (parts.next() == Some("thread"))
            .then(|| parts.nth(1))
            .flatten()
            .filter(|s| !s.is_empty())
    }
}

impl fmt::Display for ScopeKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What the manager needs from a session (a trait so the LRU logic is testable without PTYs).
pub trait Managed {
    /// A foreground job other than the shell holds the terminal.
    fn busy(&self) -> bool;
    /// Hang up the shell. The value is dropped right after.
    fn end(&self);
}

impl Managed for Session {
    fn busy(&self) -> bool {
        self.is_busy()
    }
    fn end(&self) {
        self.kill();
    }
}

struct Entry<S> {
    session: S,
    used: u64,
}

pub struct Manager<S: Managed = Session> {
    entries: HashMap<ScopeKey, Entry<S>>,
    cap: usize,
    tick: u64,
}

impl<S: Managed> Default for Manager<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S: Managed> Manager<S> {
    pub fn new() -> Self {
        Self::with_cap(IDLE_CAP)
    }

    fn with_cap(cap: usize) -> Self {
        Self {
            entries: HashMap::new(),
            cap: cap.max(1),
            tick: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn contains(&self, key: &ScopeKey) -> bool {
        self.entries.contains_key(key)
    }

    pub fn get(&self, key: &ScopeKey) -> Option<&S> {
        self.entries.get(key).map(|e| &e.session)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&ScopeKey, &S)> {
        self.entries.iter().map(|(k, e)| (k, &e.session))
    }

    pub fn keys(&self) -> Vec<ScopeKey> {
        let mut ks: Vec<ScopeKey> = self.entries.keys().cloned().collect();
        ks.sort();
        ks
    }

    /// Mark a scope as just shown (moves it to the back of the reaping queue).
    pub fn touch(&mut self, key: &ScopeKey) {
        self.tick += 1;
        if let Some(e) = self.entries.get_mut(key) {
            e.used = self.tick;
        }
    }

    /// Add a session (ending any it replaces), then reap. Sibling split panes of `key.base()`
    /// are never evicted by this insert. Returns the scopes that were ended.
    pub fn insert(&mut self, key: ScopeKey, session: S) -> Vec<ScopeKey> {
        let protect = key.base();
        self.tick += 1;
        if let Some(old) = self.entries.insert(key, Entry { session, used: self.tick }) {
            old.session.end();
        }
        self.reap_except(Some(&protect))
    }

    /// End idle sessions, least recently used first, until at most `cap` idle ones remain.
    pub fn reap(&mut self) -> Vec<ScopeKey> {
        self.reap_except(None)
    }

    fn reap_except(&mut self, protect_base: Option<&ScopeKey>) -> Vec<ScopeKey> {
        let total_idle = self.entries.values().filter(|e| !e.session.busy()).count();
        if total_idle <= self.cap {
            return Vec::new();
        }
        let mut candidates: Vec<(u64, ScopeKey)> = self
            .entries
            .iter()
            .filter(|(k, e)| !e.session.busy() && protect_base.is_none_or(|b| k.base() != *b))
            .map(|(k, e)| (e.used, k.clone()))
            .collect();
        candidates.sort();
        let over = total_idle - self.cap;
        candidates
            .into_iter()
            .take(over)
            .map(|(_, k)| {
                self.remove(&k);
                k
            })
            .collect()
    }

    /// End a scope's session now, busy or not (the UI confirms a busy one first).
    pub fn end(&mut self, key: &ScopeKey) -> bool {
        self.remove(key)
    }

    fn remove(&mut self, key: &ScopeKey) -> bool {
        match self.entries.remove(key) {
            Some(e) => {
                e.session.end();
                true
            }
            None => false,
        }
    }

    /// Scopes running a job, for the quit confirm ("2 terminal commands are running").
    pub fn busy(&self) -> Vec<&ScopeKey> {
        let mut v: Vec<&ScopeKey> = self
            .entries
            .iter()
            .filter(|(_, e)| e.session.busy())
            .map(|(k, _)| k)
            .collect();
        v.sort();
        v
    }

    /// App quit: hang up every shell. Returns how many were ended.
    pub fn end_all(&mut self) -> usize {
        let n = self.entries.len();
        for (_, e) in self.entries.drain() {
            e.session.end();
        }
        n
    }
}

impl<S: Managed> Drop for Manager<S> {
    fn drop(&mut self) {
        self.end_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[derive(Clone)]
    struct Fake {
        busy: Rc<Cell<bool>>,
        ended: Rc<Cell<bool>>,
    }

    impl Fake {
        fn new() -> Self {
            Fake {
                busy: Rc::new(Cell::new(false)),
                ended: Rc::new(Cell::new(false)),
            }
        }
    }

    impl Managed for Fake {
        fn busy(&self) -> bool {
            self.busy.get()
        }
        fn end(&self) {
            self.ended.set(true);
        }
    }

    fn t(n: usize) -> ScopeKey {
        ScopeKey::thread("loom", &format!("t-{n:04}"))
    }

    #[test]
    fn scope_keys_name_the_context() {
        assert_eq!(ScopeKey::coord("loom", "loom").as_str(), "coord:loom:loom");
        assert_eq!(
            ScopeKey::thread("loom", "t-0071").as_str(),
            "thread:loom:t-0071"
        );
        assert_eq!(ScopeKey::thread("web", "t-0001").project(), "web");
    }

    /// Table: (sessions opened in order, which are busy, cap) → scopes reaped by the last open.
    #[test]
    fn the_lru_reaps_the_oldest_idle_and_never_a_busy_one() {
        struct Case {
            name: &'static str,
            open: usize,
            busy: &'static [usize],
            touch: &'static [usize],
            cap: usize,
            reaped: &'static [usize],
        }
        #[rustfmt::skip]
        let cases = [
            Case { name: "under the cap keeps all", open: 8, busy: &[], touch: &[], cap: 8, reaped: &[] },
            Case { name: "ninth idle ends the oldest", open: 9, busy: &[], touch: &[], cap: 8, reaped: &[0] },
            Case { name: "busy oldest is skipped", open: 9, busy: &[0], touch: &[], cap: 8, reaped: &[] },
            Case { name: "busy do not count toward the idle cap", open: 10, busy: &[0], touch: &[], cap: 8, reaped: &[1] },
            Case { name: "touch moves a scope to the back", open: 9, busy: &[], touch: &[0], cap: 8, reaped: &[1] },
            Case { name: "all busy: nothing reaped", open: 4, busy: &[0, 1, 2, 3], touch: &[], cap: 1, reaped: &[] },
            Case { name: "small cap ends several", open: 5, busy: &[], touch: &[], cap: 2, reaped: &[0, 1, 2] },
        ];
        for c in cases {
            let mut m: Manager<Fake> = Manager::with_cap(c.cap);
            let fakes: Vec<Fake> = (0..c.open).map(|_| Fake::new()).collect();
            let mut reaped = Vec::new();
            for (i, f) in fakes.iter().enumerate() {
                f.busy.set(c.busy.contains(&i));
                if i == c.open - 1 {
                    for &j in c.touch {
                        m.touch(&t(j));
                    }
                }
                reaped.extend(m.insert(t(i), f.clone()));
            }
            let want: Vec<ScopeKey> = c.reaped.iter().map(|&i| t(i)).collect();
            assert_eq!(reaped, want, "{}", c.name);
            for (i, f) in fakes.iter().enumerate() {
                assert_eq!(
                    f.ended.get(),
                    c.reaped.contains(&i),
                    "{}: session {i} ended?",
                    c.name
                );
                assert_eq!(
                    m.contains(&t(i)),
                    !c.reaped.contains(&i),
                    "{}: session {i} kept?",
                    c.name
                );
            }
        }
    }

    #[test]
    fn quit_ends_everything_and_replacing_ends_the_old() {
        let mut m: Manager<Fake> = Manager::new();
        let (a, b, c) = (Fake::new(), Fake::new(), Fake::new());
        b.busy.set(true);
        m.insert(t(1), a.clone());
        m.insert(t(1), c.clone());
        assert!(a.ended.get(), "a replaced session is ended");
        m.insert(ScopeKey::coord("loom", "loom"), b.clone());
        assert_eq!(m.end_all(), 2);
        assert!(b.ended.get() && c.ended.get());
        assert!(m.is_empty());
    }

    #[test]
    fn split_pane_keys_preserve_project_and_thread_identity() {
        let base = ScopeKey::thread("loom", "t-0297");
        assert_eq!(base.with_pane(0), base);
        assert_eq!(base.pane_id(), 0);
        let p2 = base.with_pane(2);
        assert_eq!(p2.pane_id(), 2);
        assert_eq!(p2.base(), base);
        assert_eq!(p2.project(), "loom");
        assert_eq!(p2.thread_id(), Some("t-0297"));
        assert_eq!(p2.with_pane(3).pane_id(), 3);
        assert_eq!(p2.with_pane(3).base(), base);
        // Repo names containing '#' are never mangled or collided.
        let r1 = ScopeKey::coord("loom", "web#1");
        let r2 = ScopeKey::coord("loom", "web#2");
        assert_eq!(r1.with_pane(0), r1);
        assert_eq!(r2.with_pane(0), r2);
        assert_ne!(r1.base(), r2.base());
        assert_eq!(r1.pane_id(), 0);
        assert_eq!(r1.with_pane(2).base(), r1);
        assert_eq!(r1.with_pane(2).pane_id(), 2);
    }

    #[test]
    fn inserting_a_split_pane_never_evicts_a_sibling_pane_of_the_same_view() {
        let mut m: Manager<Fake> = Manager::with_cap(3);
        let base = ScopeKey::thread("loom", "t-0001");
        let other = ScopeKey::thread("loom", "t-0002");
        let (p0, p1, p2, o0) = (Fake::new(), Fake::new(), Fake::new(), Fake::new());
        m.insert(base.clone(), p0.clone());
        m.insert(base.with_pane(1), p1.clone());
        m.insert(other.clone(), o0.clone());
        // Returning to base and inserting a third pane evicts `other`, never sibling p0/p1.
        let reaped = m.insert(base.with_pane(2), p2.clone());
        assert_eq!(reaped, vec![other]);
        assert!(o0.ended.get());
        assert!(!p0.ended.get() && !p1.ended.get() && !p2.ended.get());
        // Even with a 4th split pane exceeding cap=3, siblings of `base` are protected.
        let p3 = Fake::new();
        let reaped2 = m.insert(base.with_pane(3), p3.clone());
        assert!(reaped2.is_empty());
        assert!(!p0.ended.get() && !p1.ended.get() && !p2.ended.get() && !p3.ended.get());
    }
}
