//! Hold-while-away: thread results wait while the person is away from the Mac, then arrive as
//! one catch-up message when they are back. While they are present, results that land while
//! other threads are still working are batched into one coordinator turn, except a thread that
//! needs them, which still goes through at once.
//!
//! Presence comes from an idle probe (seconds since the last keyboard or mouse input) that the
//! app passes in [`HubOptions::idle`]. Without one (`loomctl`, most tests) nobody is ever away
//! and reports flow exactly as before. `away_after_secs = 0` turns holding off.

use super::*;
use crate::checkin::PendingReport;
use crate::coordinator::prompt::Event;

/// Seconds since the last user input, or `None` when it cannot be read right now.
pub type IdleProbe = Arc<dyn Fn() -> Option<u64> + Send + Sync>;

/// How often the probe is read.
const PROBE_EVERY: Duration = Duration::from_millis(500);
/// Maximum unmentioned friction entries kept queued for the next Coordinator `catch_up`.
pub(crate) const PENDING_FRICTION_CAP: usize = 20;

/// App-wide presence, owned by the hub.
pub(crate) struct Presence {
    pub probe: Option<IdleProbe>,
    /// Unix seconds of the last input before the person went away; `None` while present.
    pub away_since: Option<i64>,
    pub last_probe: Option<MonoInstant>,
}

impl Presence {
    pub fn new(probe: Option<IdleProbe>) -> Presence {
        Presence { probe, away_since: None, last_probe: None }
    }
}

/// Batching state for the reports in [`CheckIn::pending`].
#[derive(Default)]
pub(crate) struct Batch {
    /// When the oldest pending report arrived (unix seconds).
    pub since: Option<i64>,
    /// A pending report needs the person (a question, blocked): send it without waiting.
    pub urgent: bool,
    /// The person came back after this many seconds away: the next flush is a catch-up.
    pub catch_up: Option<i64>,
}

/// One project's check-in buffer: thread results waiting for the coordinator, and the notes
/// and failure memory around them.
#[derive(Default)]
pub(crate) struct CheckIn {
    /// Reports waiting to be batched into one `thread_reports` turn.
    pub pending: Vec<PendingReport>,
    /// When the batch is due.
    pub due: Option<MonoInstant>,
    pub batch: Batch,
    /// Quiet-thread and coalesced notes `(tid, line)` prepended to the coordinator's next prompt.
    pub quiet: Vec<(String, String)>,
    /// Failure signatures already reported in a coordinator turn (`signature -> unix secs`).
    pub told: HashMap<String, i64>,
    /// New `friction.jsonl` entries recorded since the last Coordinator `catch_up`.
    pub pending_friction: Vec<FrictionEntry>,
}

impl CheckIn {
    /// Results and notes held across a quit. Held results flush once it is safe.
    pub fn load(store: &Store, slug: &str, now: MonoInstant) -> CheckIn {
        let dir = store.project_dir(slug).join("coordinator");
        let pending: Vec<PendingReport> = store.read_json(&dir.join("pending_reports.json")).unwrap_or_default();
        let due = (!pending.is_empty()).then_some(now);
        CheckIn {
            pending,
            due,
            quiet: store.read_json(&dir.join("quiet_notes.json")).unwrap_or_default(),
            pending_friction: store.read_json(&dir.join("pending_friction.json")).unwrap_or_default(),
            ..CheckIn::default()
        }
    }

    /// Drop the queued reports and the batch.
    pub fn reset(&mut self) {
        self.pending.clear();
        self.due = None;
        self.batch = Batch::default();
    }
}

/// Write a list, or remove its file when the list is empty.
fn persist<T: serde::Serialize>(store: &Store, path: &std::path::Path, list: &[T]) -> anyhow::Result<()> {
    if list.is_empty() {
        match store.remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    } else {
        store.write_json(path, &list)
    }
}

impl Hub {
    pub(crate) fn is_away(&self) -> bool {
        self.presence.away_since.is_some()
    }

    /// Persist the pending reports and quiet notes, so results held for hours survive a quit.
    pub(crate) fn save_checkin(&self, slug: &str) {
        if let Some(p) = self.projects.get(slug) {
            let dir = self.store.project_dir(slug).join("coordinator");
            if let Err(e) = persist(&self.store, &dir.join("pending_reports.json"), &p.checkin.pending) {
                self.toast(format!("Could not save pending reports: {e}"));
            }
            if let Err(e) = persist(&self.store, &dir.join("quiet_notes.json"), &p.checkin.quiet) {
                self.toast(format!("Could not save quiet notes: {e}"));
            }
            if let Err(e) = persist(&self.store, &dir.join("pending_friction.json"), &p.checkin.pending_friction) {
                self.toast(format!("Could not save pending friction: {e}"));
            }
        }
    }

    /// Persist worker-reported harness issues to `projects/<slug>/friction.jsonl`, update the
    /// UI entries, and queue them so the next Coordinator `catch_up` mentions new entries.
    pub(crate) fn record_friction(&mut self, slug: &str, entries: &[FrictionEntry]) {
        if entries.is_empty() {
            return;
        }
        match self.store.append_friction(slug, entries) {
            Ok(_) => {
                self.emit_friction(slug, self.store.friction(slug));
                self.recompute_diagnostics(slug);
            }
            Err(e) => {
                self.toast(format!("Could not save tooling notes: {e}"));
                return;
            }
        }
        if let Some(p) = self.projects.get_mut(slug) {
            p.checkin.pending_friction.extend(entries.iter().cloned());
            if p.checkin.pending_friction.len() > PENDING_FRICTION_CAP {
                let drop = p.checkin.pending_friction.len() - PENDING_FRICTION_CAP;
                p.checkin.pending_friction.drain(..drop);
            }
            self.save_checkin(slug);
        }
    }

    /// Dismiss one tooling note from `projects/<slug>/friction.jsonl` and drop it from any
    /// pending away catch-up batch.
    pub(crate) fn dismiss_friction(&mut self, slug: &str, entry: &FrictionEntry) {
        match self.store.dismiss_friction(slug, entry) {
            Ok(active) => self.emit_friction(slug, active),
            Err(e) => {
                self.toast(format!("Could not dismiss tooling note: {e}"));
                self.emit_friction(slug, self.store.friction(slug));
                return;
            }
        }
        if let Some(p) = self.projects.get_mut(slug)
            && let Some(pos) = p.checkin.pending_friction.iter().position(|e| e == entry)
        {
            p.checkin.pending_friction.remove(pos);
            self.save_checkin(slug);
        }
    }

    /// Dismiss all tooling notes from `projects/<slug>/friction.jsonl` and clear pending away
    /// friction entries.
    pub(crate) fn dismiss_all_friction(&mut self, slug: &str) {
        match self.store.dismiss_all_friction(slug) {
            Ok(_) => self.emit_friction(slug, Vec::new()),
            Err(e) => {
                self.toast(format!("Could not dismiss tooling notes: {e}"));
                self.emit_friction(slug, self.store.friction(slug));
                return;
            }
        }
        if let Some(p) = self.projects.get_mut(slug)
            && !p.checkin.pending_friction.is_empty()
        {
            p.checkin.pending_friction.clear();
            self.save_checkin(slug);
        }
    }

    /// Restore previously dismissed tooling notes (Undo toast).
    pub(crate) fn restore_friction(&mut self, slug: &str, entries: &[FrictionEntry]) {
        match self.store.restore_friction(slug, entries) {
            Ok(active) => self.emit_friction(slug, active),
            Err(e) => {
                self.toast(format!("Could not restore tooling notes: {e}"));
                self.emit_friction(slug, self.store.friction(slug));
            }
        }
    }

    /// Queue one thread result for the coordinator. `urgent` = it needs the person.
    /// Replaces any earlier pending report for the same thread (latest wins).
    pub(crate) fn push_report(&mut self, slug: &str, item: PendingReport, urgent: bool) {
        let now = self.now();
        let due = self.mono_now() + self.report_debounce;
        let Some(p) = self.projects.get_mut(slug) else { return };
        crate::checkin::push_dedup(&mut p.checkin.pending, item);
        p.checkin.batch.since.get_or_insert(now);
        p.checkin.batch.urgent |= urgent;
        // A short debounce so results that land together share a turn.
        p.checkin.due = Some(due);
        self.save_checkin(slug);
    }

    /// A turn that ended badly. While the person is present the thread's own error notification
    /// covers it; while they are away it is held so the catch-up can say what failed.
    pub(crate) fn hold_failure(&mut self, slug: &str, tid: &str, what: &str) {
        if !self.is_away() {
            return;
        }
        let now = self.now();
        let title = self.projects.get(slug).and_then(|p| p.threads.get(tid)).map(|t| t.title.clone()).unwrap_or_default();
        self.push_report(
            slug,
            PendingReport {
                tid: tid.to_owned(),
                title: title.clone(),
                kind: crate::checkin::ReportKind::Failed,
                line: format!("Thread {tid} \"{title}\" failed: {what}"),
                error: what.to_owned(),
                at: now,
            },
            false,
        );
    }

    /// May the pending reports go to the coordinator now?
    pub(crate) fn reports_ready(&self, slug: &str) -> bool {
        let Some(p) = self.projects.get(slug) else { return false };
        let mono_now = self.mono_now();
        if p.checkin.pending.is_empty() || p.coord.is_some() || p.read_batch_in_flight.is_some() || self.is_away() {
            return false;
        }
        let waited = p.checkin.batch.since.is_some_and(|s| self.now() - s >= self.cfg.report_batch_secs as i64);
        if !waited && !p.checkin.due.is_some_and(|d| mono_now >= d) {
            return false;
        }
        if p.checkin.batch.urgent || p.checkin.batch.catch_up.is_some() || waited {
            return true;
        }
        // Batch while other threads are still working, up to `report_batch_secs`.
        !p.live.values().any(|l| l.holds_slot())
    }

    /// Read the idle probe and notice the person leaving or coming back.
    pub(crate) fn check_presence(&mut self) {
        let limit = self.cfg.away_after_secs;
        let Some(probe) = self.presence.probe.clone() else { return };
        if self.presence.last_probe.is_some_and(|t| self.mono_elapsed(t) < PROBE_EVERY) {
            return;
        }
        let mono_now = self.mono_now();
        self.presence.last_probe = Some(mono_now);
        let Some(idle) = probe() else { return };
        let now = self.now();
        let away = limit > 0 && idle >= limit;
        match (self.presence.away_since, away) {
            (None, true) => self.presence.away_since = Some(now - idle as i64),
            (Some(since), false) => {
                self.presence.away_since = None;
                let gone = (now - since).max(0);
                for p in self.projects.values_mut().filter(|p| !p.checkin.pending.is_empty()) {
                    p.checkin.batch.catch_up = Some(gone);
                    p.checkin.due = Some(mono_now);
                }
            }
            _ => {}
        }
    }

    /// The event a flush sends: a catch-up after an absence, otherwise the usual batch.
    pub(crate) fn report_event(&mut self, slug: &str, body: String) -> Event {
        let Some(p) = self.projects.get_mut(slug) else { return Event::ThreadReports { body } };
        let batch = std::mem::take(&mut p.checkin.batch);
        match batch.catch_up {
            Some(away_secs) => Event::CatchUp { body, away_secs },
            None => Event::ThreadReports { body },
        }
    }
}

/// Remove only the exact friction entries that were included in a succeeded `catch_up` turn,
/// leaving any newer entries untouched even if front-trimming at `PENDING_FRICTION_CAP` shifted
/// queue indices while the turn was in flight.
pub(crate) fn drain_sent_friction(pending: &mut Vec<FrictionEntry>, sent: &[FrictionEntry]) {
    for item in sent {
        if let Some(pos) = pending.iter().position(|e| e == item) {
            pending.remove(pos);
        }
    }
}

/// The real probe on macOS: seconds since the last keyboard or mouse event anywhere on the Mac.
pub fn system_idle() -> Option<u64> {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(state: i32, event_type: u32) -> f64;
    }
    // kCGEventSourceStateCombinedSessionState = 0, kCGAnyInputEventType = ~0.
    // SAFETY: the function takes two plain integers and returns a double; it touches no memory of ours.
    let secs = unsafe { CGEventSourceSecondsSinceLastEventType(0, u32::MAX) };
    secs.is_finite().then(|| secs.max(0.0) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_checkin_surfaces_toast_on_sync_eio_and_preserves_prior_pending_reports() {
        let dir = crate::store::temp_home("away-eio");
        let fault = Arc::new(FaultFs::os());
        let (sink, rx) = channel_sink();
        let mut opts = HubOptions::new(&dir, sink);
        opts.clock = Some(Arc::new(ManualClock::new(1_800_000_000)));
        opts.fs = Some(fault.clone());
        opts.providers = Some(Vec::new());
        opts.exclusive = false;
        opts.tick = Duration::ZERO;
        let (tx, _hub_rx) = mpsc::channel();
        let mut hub = Hub::new(opts, tx);
        hub.create_project("Demo".into(), String::new(), Vec::new(), Vec::new(), false);
        let slug = hub.projects.keys().next().unwrap().clone();
        while rx.try_recv().is_ok() {}

        let r1 = PendingReport {
            tid: "t-0001".into(),
            title: "Alpha".into(),
            kind: crate::checkin::ReportKind::Done,
            line: "first report".into(),
            error: String::new(),
            at: 1_800_000_001,
        };
        hub.push_report(&slug, r1.clone(), false);
        let path = hub.store.project_dir(&slug).join("coordinator/pending_reports.json");
        let on_disk_v1: Vec<PendingReport> = hub.store.read_json(&path).unwrap();
        assert_eq!(on_disk_v1.len(), 1);

        // Inject fsync EIO when persisting a second report: toast must fire and v1 stays intact.
        fault.fail_next(FsOp::SyncTmp, Some("pending_reports.json"), FaultKind::Eio);
        hub.push_report(
            &slug,
            PendingReport { tid: "t-0002".into(), line: "second report".into(), ..r1 },
            false,
        );
        let mut saw_toast = false;
        while let Ok(ev) = rx.try_recv() {
            if let UiEvent::Toast(msg) = ev
                && msg.contains("Could not save pending reports")
            {
                saw_toast = true;
            }
        }
        assert!(saw_toast, "expected Toast when pending_reports.json fsync fails with EIO");
        fault.clear_rules();
        let on_disk_after_eio: Vec<PendingReport> = hub.store.read_json(&path).unwrap();
        assert_eq!(on_disk_after_eio.len(), 1, "prior committed pending_reports.json must stay intact");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn drain_sent_friction_keeps_newer_entries_after_cap_front_trim() {
        let mk = |i: u32| FrictionEntry {
            ts: 1_800_000_000 + i as i64,
            thread: format!("t-{i:04}"),
            turn: 1,
            what: format!("issue {i}"),
            evidence: String::new(),
        };
        // 15 entries queued and snapshotted into a catch_up turn.
        let mut pending: Vec<FrictionEntry> = (1..=15).map(mk).collect();
        let sent = pending.clone();

        // While the catch_up turn is in flight, 10 new entries arrive, pushing past
        // PENDING_FRICTION_CAP (20) and front-trimming the oldest 5 sent entries (1..=5).
        let newer: Vec<FrictionEntry> = (16..=25).map(mk).collect();
        pending.extend(newer.clone());
        let drop_n = pending.len() - PENDING_FRICTION_CAP;
        pending.drain(..drop_n);
        assert_eq!(pending.len(), PENDING_FRICTION_CAP);

        // When the catch_up turn succeeds, only the remaining sent entries (6..=15) are removed;
        // every newer entry (16..=25) that the Coordinator never saw stays queued.
        drain_sent_friction(&mut pending, &sent);
        assert_eq!(pending, newer);
    }
}
