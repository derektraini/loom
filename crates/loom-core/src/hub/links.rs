//! Land-order links ("this thread lands after that one"): declared by the Coordinator, a
//! thread's report or the user, or implied when a thread's base is another thread's branch.
//! `crate::readiness` derives the holds; this file keeps the links and clears them when the
//! prerequisite lands.

use super::Hub;
use crate::model::{AfterLink, LinkSource, ThreadMeta, Workspace};
use crate::readiness::{self, LinkCheck, LinkState};

impl Hub {
    fn all_threads(&self, slug: &str) -> Vec<ThreadMeta> {
        self.projects.get(slug).map(|p| p.threads.values().cloned().collect()).unwrap_or_default()
    }

    pub(crate) fn title_of(&self, slug: &str, tid: &str) -> String {
        self.projects.get(slug).and_then(|p| p.threads.get(tid)).map_or_else(|| tid.to_owned(), |t| t.title.clone())
    }

    /// Declare that `from` lands after each of `ons` (ids or exact titles). Each outcome is one
    /// line, for the Coordinator's action result or the thread's transcript.
    pub(crate) fn add_links(&mut self, slug: &str, from: &str, ons: &[String], source: LinkSource) -> Vec<String> {
        let mut out = Vec::new();
        for on in ons.iter().map(|o| o.trim()).filter(|o| !o.is_empty()) {
            let all = self.all_threads(slug);
            match readiness::check_link(&all, from, on) {
                Ok(LinkCheck::Add(tid)) => {
                    let title = self.title_of(slug, &tid);
                    self.push_link(slug, from, &tid, source);
                    out.push(format!("lands after {tid} \"{title}\""));
                }
                Ok(LinkCheck::Landed(tid)) => {
                    let title = self.title_of(slug, &tid);
                    self.tr_note(slug, from, format!("{title} already landed; no link needed."));
                    out.push(format!("{tid} \"{title}\" already landed"));
                }
                Err(why) => {
                    self.tr_note(slug, from, format!("Not linked to {on}: {why}."));
                    out.push(format!("not linked to {on}: {why}"));
                }
            }
        }
        out
    }

    /// Add one checked link (no duplicate), save and tell the UI.
    fn push_link(&mut self, slug: &str, from: &str, on: &str, source: LinkSource) {
        let now = self.now();
        let Some(p) = self.projects.get(slug).and_then(|p| p.threads.get(on)) else { return };
        let link = AfterLink { on: on.to_owned(), title: p.title.clone(), branch: p.branch().map(str::to_owned), source, added: now };
        let Some(t) = self.thread_mut(slug, from) else { return };
        if t.after.iter().any(|l| l.on == on) {
            return;
        }
        t.after.push(link);
        self.save_thread(slug, from);
        self.emit_threads(slug);
    }

    /// A stacked branch or PR must never land first: when `tid`'s base (or its pull request's base)
    /// matches another unlanded thread's local branch or pull request `head_ref`, link it after that thread.
    pub(crate) fn link_stacked_base(&mut self, slug: &str, tid: &str) {
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)) else { return };
        let bases: Vec<String> = [t.base().map(str::to_owned), t.pr.as_ref().and_then(|p| p.base_ref.clone())].into_iter().flatten().collect();
        if bases.is_empty() {
            return;
        }
        let all = self.all_threads(slug);
        let on: Vec<String> = all
            .iter()
            .filter(|p| {
                p.id != tid
                    && !readiness::landed(p)
                    && (p.branch().is_some_and(|b| bases.iter().any(|x| x == b))
                        || p.pr.as_ref().and_then(|pr| pr.head_ref.as_deref()).is_some_and(|h| bases.iter().any(|x| x == h)))
            })
            .filter(|p| !t.after.iter().any(|l| l.on == p.id))
            .map(|p| p.id.clone())
            .collect();
        for p in on {
            if matches!(readiness::check_link(&all, tid, &p), Ok(LinkCheck::Add(_))) {
                self.push_link(slug, tid, &p, LinkSource::Base);
            }
        }
    }

    /// Link any existing unlanded threads whose base or PR `base_ref` matches `tid`'s branch or PR
    /// `head_ref` (covers checking out a lower stack layer after an upper layer was already open).
    pub(crate) fn link_dependents_on(&mut self, slug: &str, tid: &str) {
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)) else { return };
        if readiness::landed(t) {
            return;
        }
        let heads: Vec<String> = [t.branch().map(str::to_owned), t.pr.as_ref().and_then(|p| p.head_ref.clone())].into_iter().flatten().collect();
        if heads.is_empty() {
            return;
        }
        let dependents: Vec<String> = self
            .all_threads(slug)
            .into_iter()
            .filter(|d| {
                d.id != tid
                    && !readiness::landed(d)
                    && !d.after.iter().any(|l| l.on == tid)
                    && (d.base().is_some_and(|b| heads.iter().any(|h| h == b))
                        || d.pr.as_ref().and_then(|pr| pr.base_ref.as_deref()).is_some_and(|b| heads.iter().any(|h| h == b)))
            })
            .map(|d| d.id)
            .collect();
        for dep in dependents {
            self.link_stacked_base(slug, &dep);
        }
    }

    /// Remove `tid`'s link on `on` (the user's Remove link).
    pub(crate) fn remove_link(&mut self, slug: &str, tid: &str, on: &str) {
        let Some(t) = self.thread_mut(slug, tid) else { return };
        let Some(at) = t.after.iter().position(|l| l.on == on) else { return };
        let link = t.after.remove(at);
        self.save_thread(slug, tid);
        self.emit_threads(slug);
        self.tr_note(slug, tid, format!("You removed the link: this thread no longer lands after {}.", link.title));
    }

    /// Put back a link the user removed (Undo), unless it would now make a loop.
    pub(crate) fn restore_link(&mut self, slug: &str, tid: &str, link: AfterLink) {
        let all = self.all_threads(slug);
        match readiness::check_link(&all, tid, &link.on) {
            Ok(LinkCheck::Add(_)) => {}
            Ok(LinkCheck::Landed(_)) => return,
            Err(why) => return self.toast(format!("Link not restored: {why}.")),
        }
        let Some(t) = self.thread_mut(slug, tid) else { return };
        if t.after.iter().any(|l| l.on == link.on) {
            return;
        }
        t.after.push(link);
        self.save_thread(slug, tid);
        self.emit_threads(slug);
    }

    /// Clear the links whose prerequisite landed (or closed without landing, when the branch is
    /// not stacked on it), each with a receipt. A stacked branch moves its base to the
    /// prerequisite's base, so Review offers to merge into that base and not into the gone branch.
    pub(crate) fn settle_links(&mut self, slug: &str) {
        let all = self.all_threads(slug);
        let mut changes: Vec<(String, AfterLink, LinkState)> = Vec::new();
        for d in &all {
            for l in &d.after {
                match readiness::link_state(d, l, &all) {
                    s @ (LinkState::Landed | LinkState::Dropped) => changes.push((d.id.clone(), l.clone(), s)),
                    LinkState::Holds | LinkState::GoneStacked => {}
                }
            }
        }
        if changes.is_empty() {
            return;
        }
        for (tid, link, state) in changes {
            let p = all.iter().find(|p| p.id == link.on);
            let Some(d) = all.iter().find(|d| d.id == tid) else { continue };
            let title = p.map_or_else(|| link.title.clone(), |p| p.title.clone());
            let retarget = (state == LinkState::Landed && readiness::stacked(d, &link, p)).then(|| p.and_then(|p| p.base().map(str::to_owned))).flatten();
            let from = d.base().map(str::to_owned);
            let Some(t) = self.thread_mut(slug, &tid) else { continue };
            t.after.retain(|l| l.on != link.on);
            if let (Some(to), Workspace::Worktree { base, .. }) = (&retarget, &mut t.workspace) {
                // `base_oid` stays pinned: the diff is still against the commit it forked from.
                base.clone_from(to);
            }
            let d_title = t.title.clone();
            self.save_thread(slug, &tid);
            let line = match state {
                LinkState::Landed => format!("{title} landed; {d_title} can land now"),
                LinkState::Holds | LinkState::Dropped | LinkState::GoneStacked => format!("{title} closed without landing; link removed"),
            };
            let mut said = format!("{line}.");
            if let Some(base) = &retarget {
                said.push_str(&format!(" Its base is now {base}."));
            }
            self.tr_note(slug, &tid, said);
            self.note(slug, line);
            if let (Some(from), Some(to)) = (&from, &retarget) {
                self.retarget_pr(slug, &tid, from, to);
            }
        }
        self.emit_threads(slug);
    }
}

impl Hub {
    /// Why Merge must wait for another thread, in the words the user sees, or `None`.
    pub(crate) fn link_refusal(&self, slug: &str, t: &ThreadMeta) -> Option<String> {
        let all = self.all_threads(slug);
        let h = readiness::holds(t, &all).into_iter().next()?;
        Some(match h {
            readiness::Hold::Waiting { title, .. } => format!("Not merged: waiting on {title} to answer."),
            readiness::Hold::After { title, .. } => format!("Not merged: land {title} first."),
            readiness::Hold::AfterGone { title, .. } => format!("Not merged: this branch starts from {title}, which closed without landing. Ask the thread to rebase onto {}, or remove the link.", self.thread_base_of(&all, t)),
            readiness::Hold::Loop { .. } => "Not merged: the land-order links make a loop. Remove one of them.".to_owned(),
        })
    }

    fn thread_base_of(&self, all: &[ThreadMeta], t: &ThreadMeta) -> String {
        // The base the gone prerequisite itself would have landed on, else the thread's own.
        t.after.iter().find_map(|l| all.iter().find(|p| p.id == l.on).and_then(|p| p.base().map(str::to_owned))).or_else(|| t.repo().and_then(|r| self.projects.values().find_map(|p| p.meta.repo(r).map(|x| x.base.clone())))).unwrap_or_else(|| "main".into())
    }
}
