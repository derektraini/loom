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
        // So does `--scene NAME` in a real window: the scene is the whole state, and a hub would
        // replace it with whatever is on disk.
        let scene = std::env::args().any(|a| a == "--scene");
        Boot { home: None, providers: None, hub: !(headless || scene) || std::env::var("LOOM_LIVE").is_ok() }
    }
}

/// Set by `run()` for a real window: play the launch letter-mark. Tests and headless captures
/// never set it, so nothing sits over the window while they click.
pub static LAUNCH_MARK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

thread_local! {
    /// The window, for the Dock badge. Set from `App::on_window` on the UI thread.
    pub static WINDOW: std::cell::RefCell<Option<rune::WindowHandle>> = const { std::cell::RefCell::new(None) };
}

/// Mirror the strip's "waiting on you" count on the Dock icon.
fn set_badge(count: u32) {
    WINDOW.with(|w| {
        if let Some(w) = w.borrow().as_ref() {
            let label = match count {
                0 => String::new(),
                1 => "1 thing is waiting on you".to_owned(),
                n => format!("{} are waiting on you", loom_core::words::plural(n as usize, "thing")),
            };
            w.set_taskbar(rune::Taskbar::new().badge(count, label));
        }
    });
}

pub fn initial_state(boot: Boot) -> UiState {
    let mut s = UiState::blank();
    if LAUNCH_MARK.load(std::sync::atomic::Ordering::Relaxed) {
        s.launch = Some(0.0);
    }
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
    // Hold-while-away reads the Mac's idle time, only with the real CLIs: driven tests with fake
    // providers must not depend on whether someone touched the test machine lately.
    if boot.providers.is_none() {
        opts.idle = Some(Arc::new(hub::system_idle));
    }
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
    // A fixture scene that shows something below the fold scrolls to it once.
    if let Some(key) = s.reveal.take() {
        tx.scroll_into_view(key);
        changed = true;
    }
    for ev in events {
        changed |= s.apply(ev);
    }
    let before = s.toasts.len();
    s.toasts.retain(|t| t.due > clock);
    changed |= s.toasts.len() != before;
    if let Some(next) = s.toasts.iter().map(|t| t.due).reduce(f64::min) {
        tx.wake_at(next);
    }
    // A setting's "Saved" mark goes after a moment.
    match s.settings_saved {
        Some((_, due)) if due <= clock => {
            s.settings_saved = None;
            changed = true;
        }
        Some((_, due)) => tx.wake_at(due),
        None => {}
    }
    changed |= strip_tick(s, clock, clock - before_clock, tx);
    changed |= pace_tick(s, clock, clock - before_clock, tx);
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

/// Streamed replies reveal at a steady rate (see [`crate::prose::Pace`]). Only the streams on
/// screen move frame by frame; the others show everything, so opening one never replays it.
fn pace_tick(s: &mut UiState, clock: f64, dt: f64, tx: &mut Tx) -> bool {
    let (current, open) = (s.current.clone(), s.open_thread.clone());
    let mut changed = false;
    let mut pending = false;
    for (slug, v) in s.views.iter_mut() {
        let here = current.as_deref() == Some(slug.as_str());
        if here {
            changed |= v.stream_pace.step(&v.stream, dt);
            pending |= v.stream_pace.pending(&v.stream);
        } else {
            v.stream_pace.catch_up(&v.stream);
        }
        for (tid, pace) in v.stream_paces.iter_mut() {
            let text = v.streams.get(tid).map_or("", String::as_str);
            if here && open.as_deref() == Some(tid.as_str()) {
                changed |= pace.step(text, dt);
                pending |= pace.pending(text);
            } else {
                pace.catch_up(text);
            }
        }
    }
    if pending {
        tx.wake_at(clock + 1.0 / 60.0);
    }
    changed
}

/// Everything the activity strip needs from a frame: expire its moments, notice a change of
/// state (which animates in), advance the dither field, keep elapsed times ticking, and mirror
/// the waiting count on the Dock. Returns whether the view must redraw.
fn strip_tick(s: &mut UiState, clock: f64, dt: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    // The launch mark and the first-project moment are timed; any input ends the launch early.
    if let Some(start) = s.launch {
        if clock - start >= crate::theme::motion::LAUNCH || s.reduced_motion.get() {
            s.launch = None;
        } else {
            tx.wake_at(clock + 1.0 / 60.0);
        }
        changed = true;
    }
    if let Some((_, start)) = &s.materialize {
        if clock - start >= crate::theme::motion::MATERIALIZE {
            s.materialize = None;
        } else {
            tx.wake_at(clock + 1.0 / 60.0);
        }
        changed = true;
    }
    let notes = s.notes.len();
    s.notes.retain(|n| n.until > clock);
    changed |= s.notes.len() != notes;
    for v in s.views.values_mut() {
        if v.outcome.as_ref().is_some_and(|(_, until)| *until <= clock) {
            v.outcome = None;
            changed = true;
        }
    }
    let m = crate::strip::model(s);
    // What the strip says, without the parts that only count time: a change here is a change of
    // state and gets the standard entrance; a tick of the clock does not.
    let said: Vec<String> = m.waiting.iter().map(|w| w.text.clone()).chain(m.coordinator.iter().cloned()).chain(m.chips.iter().map(|c| format!("{}/{}", c.tid, if c.elapsed.is_some() || c.text.starts_with("parked") { "live" } else { c.text.as_str() }))).collect();
    if said != s.strip_said {
        if !s.strip_said.is_empty() || !m.quiet() {
            tx.animated();
        }
        s.strip_said = said;
        changed = true;
    }
    // The dither field: one continuous value set, eased, retargeted every frame.
    if s.fixture || s.reduced_motion.get() {
        if s.field.mode() != m.mode {
            s.field = crate::dither::Field::at(m.mode);
            changed = true;
        }
    } else {
        s.field.retarget(m.mode);
        if s.field.step(dt as f32) {
            changed = true;
            tx.wake_at(clock + 1.0 / 30.0);
        }
    }
    // Elapsed times and countdowns move once a second, and timed moments end on time.
    let timed = m.chips.iter().any(|c| c.elapsed.is_some() || c.text.starts_with("parked"));
    if timed && !s.fixture {
        // Redraw only when a visible number changed.
        let shown = m.sentences().join("|");
        if shown != s.strip_shown {
            s.strip_shown = shown;
            changed = true;
        }
        tx.wake_at(clock + 0.5);
    }
    // The limits strip counts down in minutes.
    if !s.limits.is_empty() && !s.fixture {
        let minute = s.now() / 60;
        if minute != s.limits_minute {
            s.limits_minute = minute;
            changed = true;
        }
        tx.wake_at(clock + 15.0);
    }
    let next = s.notes.iter().flat_map(|n| [n.until, n.at + crate::strip::FINISHED_BAND_SECS]).chain(s.views.values().filter_map(|v| v.outcome.as_ref().map(|(_, u)| *u))).filter(|t| *t > clock && *t < clock + 3600.0).reduce(f64::min);
    if let Some(next) = next {
        tx.wake_at(next + 0.01);
    }
    let count = m.waiting.as_ref().map_or(0, |w| w.count as u32);
    if count != s.badge {
        s.badge = count;
        set_badge(count);
    }
    changed
}

/// Desktop notifications: Claude posted, a thread errored, a thread needs input, a thread parked
/// on a usage limit (plus every turn when the project asks for it). Only a bundled `.app` can post; otherwise the dot and a toast
/// carry the same news.
pub fn notify(s: &mut UiState, slug: &str, kind: &str, title: &str, body: &str) {
    let mode = s.projects.iter().find(|p| p.slug == slug).map(|p| p.notifications).unwrap_or_default();
    if !wants_notification(mode, kind) || s.fixture {
        return;
    }
    if s.poster.available() {
        if !s.poster.app_focused() {
            let id = format!("{slug}:{kind}:{title}");
            s.poster.post(&crate::notify::Note { id, title: title.to_owned(), body: body.to_owned(), project: slug.to_owned() });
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
