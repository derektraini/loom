//! The hub ↔ UI bridge. The hub pushes `UiEvent`s into a queue and calls Rune's waker; `poll`
//! drains the queue into `UiState` on the UI thread. The same path runs in a window and in
//! `headless_runtime` tests.

use crate::state::{Inbox, UiState};
use loom_core::hub::{self, HubOptions, UiEvent};
use loom_core::model::NotifyMode;
use loom_engine::Provider;
use rune::Tx;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// How the app boots. `loom` reads it from the environment; tests build it directly.
pub struct Boot {
    /// `None` = `LOOM_HOME` or `~/Library/Application Support/Loom`.
    pub home: Option<PathBuf>,
    /// Providers to use instead of the real CLIs (tests).
    pub providers: Option<Vec<Arc<dyn Provider>>>,
    /// False for fixture scenes: no hub, no processes, no disk.
    pub hub: bool,
}

impl Boot {
    pub fn from_env() -> Boot {
        // A headless capture (`--snap`, `--tree`) renders fixture scenes unless asked to go live.
        let headless = rune::tooling::headless_run().is_some();
        Boot { home: None, providers: None, hub: !headless || std::env::var("LOOM_LIVE").is_ok() }
    }
}

pub fn initial_state(boot: Boot) -> UiState {
    let mut s = UiState::blank();
    if !boot.hub {
        s.fixture = true;
        s.probed = true;
        return s;
    }
    let inbox: Inbox = s.inbox.clone();
    let waker: Arc<Mutex<Option<rune::Waker>>> = s.waker.clone();
    let sink = Box::new(move |ev: UiEvent| {
        inbox.lock().unwrap().push_back(ev);
        // Clone out of the lock: the waker may re-enter the UI thread.
        let w = waker.lock().unwrap().clone();
        if let Some(w) = w {
            w();
        }
    });
    let home = boot.home.unwrap_or_else(loom_core::store::default_home);
    s.home = home.clone();
    let mut opts = HubOptions::new(home, sink);
    opts.providers = boot.providers;
    s.hub = Some(hub::spawn(opts));
    s
}

/// `AppSpec::setup`: keep the waker where the hub's sink can reach it.
pub fn setup(s: &mut UiState, waker: rune::Waker) {
    *s.waker.lock().unwrap() = Some(waker);
}

/// `AppSpec::poll`: drain hub events, expire toasts. True only when something visible changed.
pub fn poll(s: &mut UiState, clock: f64, tx: &mut Tx) -> bool {
    let before_clock = s.clock;
    s.clock = clock;
    let events: Vec<UiEvent> = s.inbox.lock().unwrap().drain(..).collect();
    let mut changed = false;
    for ev in events {
        changed |= s.apply(ev);
    }
    let before = s.toasts.len();
    s.toasts.retain(|t| t.due > clock);
    changed |= s.toasts.len() != before;
    if let Some(next) = s.toasts.iter().map(|t| t.due).reduce(f64::min) {
        tx.wake_at(next);
    }
    // Remember layout and the open project, at most once a second and never mid-drag.
    if !s.fixture && s.hub.is_some() && s.probed && clock - s.prefs_saved_at >= 1.0 && !s.sidebar.is_resizing() && !s.inspector.is_resizing() {
        let prefs = s.prefs();
        if s.saved_prefs.as_ref() != Some(&prefs) {
            s.send(loom_core::hub::Command::SaveUi(prefs.clone()));
            s.saved_prefs = Some(prefs);
            s.prefs_saved_at = clock;
        }
    }
    // While the hub has not reported in, look again shortly: after a while the empty state
    // explains what startup may be waiting on.
    if !s.probed && !s.fixture {
        let was_patient = before_clock <= 8.0;
        if clock > 8.0 && was_patient {
            changed = true;
        }
        if clock <= 9.0 {
            tx.wake_at(clock + 1.0);
        }
    }
    changed
}

/// Desktop notifications: Claude posted, a thread errored, a thread needs input (plus every turn
/// when the project asks for it). Only a bundled `.app` can post; otherwise the dot and a toast
/// carry the same news.
pub fn notify(s: &mut UiState, slug: &str, kind: &str, title: &str, body: &str) {
    let mode = s.projects.iter().find(|p| p.slug == slug).map(|p| p.notifications).unwrap_or_default();
    if !wants_notification(mode, kind) || s.fixture {
        return;
    }
    if rune_notify::available() {
        if !rune_notify::app_focused() {
            let id = format!("{slug}:{kind}:{title}");
            rune_notify::post(&rune_notify::Notification::new(id, title).body(body).info("project", slug));
        }
    } else if kind != "coordinator" && kind != "thread_turn" {
        // Unbundled (cargo run): fall back to an in-app toast for the things that need the user.
        s.toast(format!("{title}: {body}"));
    }
}

/// The per-project notification policy: by default Claude posted, a thread errored, or a thread
/// needs input; optionally every thread turn; or nothing.
pub fn wants_notification(mode: NotifyMode, kind: &str) -> bool {
    match (mode, kind) {
        (NotifyMode::Off, _) => false,
        (NotifyMode::EveryTurn, _) => true,
        (NotifyMode::Default, "thread_turn") => false,
        (NotifyMode::Default, _) => true,
    }
}

/// Stop the hub (and with it every child process) when the app quits.
pub fn shutdown(s: &mut UiState) {
    if let Some(h) = s.hub.take() {
        h.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_policy_follows_the_project_setting() {
        for kind in ["coordinator", "thread_error", "thread_needs_input"] {
            assert!(wants_notification(NotifyMode::Default, kind));
            assert!(wants_notification(NotifyMode::EveryTurn, kind));
            assert!(!wants_notification(NotifyMode::Off, kind));
        }
        assert!(!wants_notification(NotifyMode::Default, "thread_turn"));
        assert!(wants_notification(NotifyMode::EveryTurn, "thread_turn"));
    }
}
