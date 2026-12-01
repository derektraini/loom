//! Hold-while-away: thread results wait while the person is away from the Mac, then arrive as
//! one catch-up message when they are back. While they are present, results that land while
//! other threads are still working are batched into one coordinator turn, except a thread that
//! needs them, which still goes through at once.
//!
//! Presence comes from an idle probe (seconds since the last keyboard or mouse input) that the
//! app passes in [`HubOptions::idle`]. Without one (`loomctl`, most tests) nobody is ever away
//! and reports flow exactly as before. `away_after_secs = 0` turns holding off.

use super::*;
use crate::coordinator::prompt::Event;

/// Seconds since the last user input, or `None` when it cannot be read right now.
pub type IdleProbe = Arc<dyn Fn() -> Option<u64> + Send + Sync>;

/// How often the probe is read.
const PROBE_EVERY: Duration = Duration::from_millis(500);

/// App-wide presence, owned by the hub.
pub(crate) struct Presence {
    pub probe: Option<IdleProbe>,
    /// Unix seconds of the last input before the person went away; `None` while present.
    pub away_since: Option<i64>,
    pub last_probe: Option<Instant>,
}

impl Presence {
    pub fn new(probe: Option<IdleProbe>) -> Presence {
        Presence { probe, away_since: None, last_probe: None }
    }
}

/// Per-project batching state for the reports in `Proj::pending_reports`.
#[derive(Default)]
pub(crate) struct Batch {
    /// When the oldest pending report arrived (unix seconds).
    pub since: Option<i64>,
    /// A pending report needs the person (a question, blocked): send it without waiting.
    pub urgent: bool,
    /// The person came back after this many seconds away: the next flush is a catch-up.
    pub catch_up: Option<i64>,
}

fn pending_path(store: &Store, slug: &str) -> PathBuf {
    store.project_dir(slug).join("coordinator/pending_reports.json")
}

/// Reports held across a quit, for `load_project`.
pub(crate) fn load_pending(store: &Store, slug: &str) -> Vec<String> {
    store::read_json(&pending_path(store, slug)).unwrap_or_default()
}

impl Hub {
    pub(crate) fn is_away(&self) -> bool {
        self.presence.away_since.is_some()
    }

    /// Persist the pending reports, so results held for hours survive a quit.
    pub(crate) fn save_pending(&self, slug: &str) {
        if let Some(p) = self.projects.get(slug) {
            let path = pending_path(&self.store, slug);
            if p.pending_reports.is_empty() {
                let _ = std::fs::remove_file(path);
            } else {
                let _ = store::write_json(&path, &p.pending_reports);
            }
        }
    }

    /// Queue one thread result for the coordinator. `urgent` = it needs the person.
    pub(crate) fn push_report(&mut self, slug: &str, line: String, urgent: bool) {
        let now = self.now();
        let Some(p) = self.projects.get_mut(slug) else { return };
        p.pending_reports.push(line);
        p.batch.since.get_or_insert(now);
        p.batch.urgent |= urgent;
        // A short debounce so results that land together share a turn.
        p.reports_due = Some(Instant::now() + Duration::from_secs(2));
        self.save_pending(slug);
    }

    /// A turn that ended badly. While the person is present the thread's own error notification
    /// covers it; while they are away it is held so the catch-up can say what failed.
    pub(crate) fn hold_failure(&mut self, slug: &str, tid: &str, what: &str) {
        if !self.is_away() {
            return;
        }
        let title = self.projects.get(slug).and_then(|p| p.threads.get(tid)).map(|t| t.title.clone()).unwrap_or_default();
        self.push_report(slug, format!("Thread {tid} \"{title}\" failed: {what}"), false);
    }

    /// May the pending reports go to the coordinator now?
    pub(crate) fn reports_ready(&self, slug: &str) -> bool {
        let Some(p) = self.projects.get(slug) else { return false };
        if p.pending_reports.is_empty() || p.coord.is_some() || !p.reports_due.is_some_and(|d| Instant::now() >= d) {
            return false;
        }
        if self.is_away() {
            return false;
        }
        if p.batch.urgent || p.batch.catch_up.is_some() {
            return true;
        }
        // Batch while other threads are still working, up to a bound.
        let working = p.live.values().any(|l| l.holds_slot());
        let waited = p.batch.since.is_some_and(|s| self.now() - s >= self.cfg.report_batch_secs as i64);
        !working || waited
    }

    /// Read the idle probe and notice the person leaving or coming back.
    pub(crate) fn check_presence(&mut self) {
        let limit = self.cfg.away_after_secs;
        let Some(probe) = self.presence.probe.clone() else { return };
        if self.presence.last_probe.is_some_and(|t| t.elapsed() < PROBE_EVERY) {
            return;
        }
        self.presence.last_probe = Some(Instant::now());
        let Some(idle) = probe() else { return };
        let now = self.now();
        let away = limit > 0 && idle >= limit;
        match (self.presence.away_since, away) {
            (None, true) => self.presence.away_since = Some(now - idle as i64),
            (Some(since), false) => {
                self.presence.away_since = None;
                let gone = (now - since).max(0);
                for p in self.projects.values_mut().filter(|p| !p.pending_reports.is_empty()) {
                    p.batch.catch_up = Some(gone);
                    p.reports_due = Some(Instant::now());
                }
            }
            _ => {}
        }
    }

    /// The event a flush sends: a catch-up after an absence, otherwise the usual batch.
    pub(crate) fn report_event(&mut self, slug: &str, body: String) -> Event {
        let Some(p) = self.projects.get_mut(slug) else { return Event::ThreadReports { body } };
        let batch = std::mem::take(&mut p.batch);
        match batch.catch_up {
            Some(away_secs) => Event::CatchUp { body, away_secs },
            None => Event::ThreadReports { body },
        }
    }
}

/// The real probe on macOS: seconds since the last keyboard or mouse event anywhere on the Mac.
#[cfg(target_os = "macos")]
pub fn system_idle() -> Option<u64> {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(state: i32, event_type: u32) -> f64;
    }
    // kCGEventSourceStateCombinedSessionState = 0, kCGAnyInputEventType = ~0.
    let secs = unsafe { CGEventSourceSecondsSinceLastEventType(0, u32::MAX) };
    secs.is_finite().then(|| secs.max(0.0) as u64)
}

/// Elsewhere there is no probe, so nobody is ever away.
#[cfg(not(target_os = "macos"))]
pub fn system_idle() -> Option<u64> {
    None
}
