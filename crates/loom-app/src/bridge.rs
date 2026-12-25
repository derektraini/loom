//! The hub ↔ UI bridge. The hub pushes `UiEvent`s into a queue and calls Rune's waker; `poll`
//! drains the queue into `UiState` on the UI thread. The same path runs in a window and in
//! `headless_runtime` tests.

use crate::state::{Inbox, UiState};
use loom_core::hub::{self, HubOptions, UiEvent};
use loom_core::model::NotifyKind;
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
        s.harness.fixture = true;
        s.startup.probed = true;
        return s;
    }
    let inbox: Inbox = s.inbox.clone();
    let waker: Arc<Mutex<Option<rune::Waker>>> = s.waker.clone();
    let sink = Box::new(move |ev: UiEvent| {
        inbox.lock().unwrap_or_else(|e| e.into_inner()).push_back(ev);
        wake(&waker);
    });
    let home = boot.home.unwrap_or_else(loom_core::store::default_home);
    s.home = home.clone();
    let mut opts = HubOptions::new(home, sink);
    // Hold-while-away reads the Mac's idle time, only with the real CLIs: driven tests with fake
    // providers must not depend on whether someone touched the test machine lately.
    if boot.providers.is_none() {
        opts.idle = Some(Arc::new(hub::system_idle));
        opts.power_monitor = true;
        opts.wake_backoff = loom_core::schedule::DEFAULT_WAKE_BACKOFF;
    }
    // Driven tests (fake providers) tick and batch reports faster; real launches keep the defaults.
    if boot.providers.is_some() {
        opts.tick = std::time::Duration::from_millis(15);
        opts.report_debounce = std::time::Duration::from_millis(50);
    }
    let real = boot.providers.is_none();
    if !real {
        s.harness.suppress_auto_whats_new = true;
    }
    opts.providers = boot.providers;
    s.hub = Some(hub::spawn(opts));
    // Real launches only (tests pass providers): a Loom Dev bundle offers Rebuild & Relaunch,
    // we warm the login-shell PATH off the UI thread for prose command classification, and we
    // probe `loomctl` PATH status so Step 2 of first-run onboarding is ready without waiting.
    if real {
        loom_engine::resolve::warm_login_shell_path();
        crate::cli_install::refresh_async(&mut s);
        s.tot = crate::totbuild::TotState::detect_live();
        crate::totbuild::consume_startup_receipt(&mut s);
        s.dev = crate::devbuild::DevInfo::detect().map(crate::devbuild::Dev::new);
    }
    s
}

/// Minimum gap between window-focus auto-rechecks so rapid app switching does not spam probes.
pub const FOCUS_RECHECK_COOLDOWN: f64 = 2.0;

/// `App::on_focus`: when Loom regains window focus while a required CLI is missing or signed out,
/// trigger `Command::Recheck` automatically so the user does not have to press Recheck after
/// installing or signing in from Terminal.
pub fn on_focus(s: &mut UiState, focused: bool, _tx: &mut Tx) {
    let regained = focused && !s.window.focused;
    s.window.focused = focused;
    if regained && !s.harness.fixture && s.cli_problem().is_some() && s.clock - s.focus_recheck_at >= FOCUS_RECHECK_COOLDOWN {
        s.focus_recheck_at = s.clock;
        s.send(loom_core::hub::Command::Recheck);
    }
}

/// Asks for a frame, from any thread. Clones out of the lock: the waker may re-enter the UI thread.
pub fn wake(waker: &Mutex<Option<rune::Waker>>) {
    let w = waker.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(w) = w {
        w();
    }
}

/// `AppSpec::setup`: keep the waker where the hub's sink and the terminal's sessions (each spawn
/// clones it into its output wake-up) can reach it.
pub fn setup(s: &mut UiState, waker: rune::Waker) {
    *s.waker.lock().unwrap_or_else(|e| e.into_inner()) = Some(waker);
}

/// `AppSpec::poll`: drain hub events, expire toasts. True only when something visible changed.
pub fn poll(s: &mut UiState, clock: f64, tx: &mut Tx) -> bool {
    let before_clock = s.clock;
    s.clock = clock;
    let mut changed = s.sync_sidebar_drag_collapse();
    if crate::layers::has_overlay(s) && s.sidebar_ui.rail_hover.take().is_some() {
        changed = true;
    }
    changed |= flush_reveals(s, tx);
    let (ev_changed, grew) = drain_events(s, clock, tx);
    changed |= ev_changed;
    if grew && !s.reduced_motion.get() {
        tx.animated();
    }
    let (expired, next) = s.expire_presses();
    changed |= expired;
    if let Some(next) = next {
        tx.wake_at(next);
    }
    changed |= crate::terminal::poll(s, clock, tx);
    crate::view::queue::announce(s, tx);
    changed |= crate::ports::poll(s, clock, tx);
    changed |= expire_toasts_and_saved(s, clock, tx);
    changed |= strip_tick(s, clock, clock - before_clock, tx);
    changed |= pace_tick(s, clock, clock - before_clock, tx);
    changed |= tick_subsystems(s, clock, before_clock, tx);
    changed |= tick_prefs_and_startup(s, clock, before_clock, tx);
    let active_frame = changed || clock == before_clock;
    changed |= crate::focus_recovery::poll(s, clock, tx, active_frame);
    changed
}

fn flush_reveals(s: &mut UiState, tx: &mut Tx) -> bool {
    let mut changed = false;
    if let Some(key) = s.reveal.take() {
        tx.scroll_into_view(key);
        changed = true;
    }
    if let Some(key) = s.reveal_top.take() {
        tx.scroll_key_to(key, 0.0);
        changed = true;
    }
    if let Some((key, range)) = s.scene_select.take() {
        tx.select_text(key, range);
        changed = true;
    }
    changed
}

fn drain_events(s: &mut UiState, clock: f64, tx: &mut Tx) -> (bool, bool) {
    let events: Vec<UiEvent> = s.inbox.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect();
    let (mut changed, mut grew) = (false, false);
    for ev in events {
        grew |= grows_open_thread(s, &ev);
        changed |= s.apply(ev);
    }
    if !s.scene_events.is_empty() {
        let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut s.scene_events).into_iter().partition(|(at, _)| *at <= clock);
        s.scene_events = later;
        for (_, ev) in due {
            grew |= grows_open_thread(s, &ev);
            changed |= s.apply(ev);
        }
        if let Some(next) = s.scene_events.iter().map(|(at, _)| *at).reduce(f64::min) {
            tx.wake_at(next);
        }
    }
    (changed, grew)
}

fn expire_toasts_and_saved(s: &mut UiState, clock: f64, tx: &mut Tx) -> bool {
    let before = s.toasts.len();
    s.toasts.retain(|t| t.due > clock);
    let mut changed = s.toasts.len() != before;
    if let Some(next) = s.toasts.iter().map(|t| t.due).reduce(f64::min) {
        tx.wake_at(next);
    }
    match s.settings_saved {
        Some((_, due)) if due <= clock => {
            s.settings_saved = None;
            changed = true;
        }
        Some((_, due)) => tx.wake_at(due),
        None => {}
    }
    changed
}

fn tick_subsystems(s: &mut UiState, clock: f64, before_clock: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    if !s.harness.fixture && s.views.values().any(|v| !v.stalls.is_empty()) {
        if (clock / 60.0).floor() != (before_clock / 60.0).floor() {
            changed = true;
        }
        tx.wake_at(((clock / 60.0).floor() + 1.0) * 60.0);
    }
    seen_tick(s);
    changed |= crate::view::palette::tick(s, clock, tx);
    changed |= crate::view::files::tick(s, clock, tx);
    changed |= crate::view::plan::tick(s);
    if crate::view::plan::showing(s) {
        tx.wake_at(clock + 30.0);
    }
    changed |= crate::notify::permission_tick(s, clock, tx);
    changed |= crate::cli_install::poll(s);
    changed |= crate::totbuild::tick(s, clock, before_clock, tx);
    changed |= crate::devbuild::tick(s, clock, before_clock, tx);
    changed
}

fn tick_prefs_and_startup(s: &mut UiState, clock: f64, before_clock: f64, tx: &mut Tx) -> bool {
    let saving = !s.harness.fixture && s.hub.is_some() && s.startup.probed;
    if saving && clock - s.prefs_saved_at >= 1.0 && !s.sidebar.is_resizing() && !s.inspector.is_resizing() {
        let prefs = s.prefs();
        if s.saved_prefs.as_ref() != Some(&prefs) {
            s.send(loom_core::hub::Command::SaveUi(Box::new(prefs.clone())));
            s.saved_prefs = Some(prefs);
            s.prefs_saved_at = clock;
        }
    } else if saving && clock - s.prefs_saved_at < 1.0 {
        tx.wake_at(s.prefs_saved_at + 1.0);
    }
    let mut changed = false;
    if !s.startup.probed && !s.harness.fixture {
        if clock > 8.0 && before_clock <= 8.0 {
            changed = true;
        }
        if clock <= 9.0 {
            tx.wake_at(clock + 1.0);
        }
    }
    changed
}

/// Whether `ev` adds an entry to the transcript on screen: a new item, or a reply starting to
/// stream. Updates to an item already there, and whole transcripts loaded on open, do not.
fn grows_open_thread(s: &UiState, ev: &UiEvent) -> bool {
    let open = |slug: &str, tid: &str| s.screen == crate::state::Screen::Main && s.current.as_deref() == Some(slug) && s.open_thread.as_deref() == Some(tid);
    if let UiEvent::TranscriptItem { slug, tid, item } = ev {
        open(slug, tid) && !s.views.get(slug).and_then(|v| v.transcripts.get(tid)).is_some_and(|t| t.iter().any(|i| i.n == item.n))
    } else if let UiEvent::ThreadStream { slug, tid, text } = ev {
        open(slug, tid) && !text.trim().is_empty() && s.views.get(slug).and_then(|v| v.streams.get(tid)).is_none_or(|t| t.trim().is_empty())
    } else {
        false
    }
}

/// Streamed replies reveal at a steady rate (see [`crate::prose::Pace`]). Only the streams on
/// screen move frame by frame; the others show everything, so opening one never replays it.
fn pace_tick(s: &mut UiState, clock: f64, dt: f64, tx: &mut Tx) -> bool {
    let (changed, pending) = pace_step(s, dt);
    if pending {
        tx.wake_at(clock + 1.0 / 60.0);
    }
    changed
}

fn pace_step(s: &mut UiState, dt: f64) -> (bool, bool) {
    let on_main = s.screen == crate::state::Screen::Main;
    // The centre shows the coordinator or, under it, the open thread: one stream is on screen.
    // The Checkpoints sheet covers the thread's transcript, so its stream catches up instead.
    let thread_visible = on_main && s.checkpoints_open().is_none() && s.prompt_snapshot_open().is_none();
    let (current, open) = (s.current.clone(), s.open_thread.clone());
    let mut changed = false;
    let mut pending = false;
    for (slug, v) in s.views.iter_mut() {
        let here = on_main && current.as_deref() == Some(slug.as_str());
        if here && open.is_none() {
            changed |= v.stream_pace.step(&v.stream, dt);
            pending |= v.stream_pace.pending(&v.stream);
        } else {
            v.stream_pace.catch_up(&v.stream);
        }
        for (tid, pace) in v.stream_paces.iter_mut() {
            let text = v.streams.get(tid).map_or("", String::as_str);
            if here && thread_visible && open.as_deref() == Some(tid.as_str()) {
                changed |= pace.step(text, dt);
                pending |= pace.pending(text);
            } else {
                pace.catch_up(text);
            }
        }
    }
    (changed, pending)
}

/// Everything the activity strip needs from a frame: expire its moments, notice a change of
/// state (which animates in), advance the dither field, keep elapsed times ticking, and mirror
/// the waiting count on the Dock. Returns whether the view must redraw.
fn strip_tick(s: &mut UiState, clock: f64, dt: f64, tx: &mut Tx) -> bool {
    let mut changed = expire_strip_moments(s, clock, tx);
    let m = crate::strip::model(s);
    let said: Vec<String> = m.waiting.iter().map(|w| w.text.clone()).chain(m.coordinator.iter().cloned()).chain(m.chips.iter().map(|c| format!("{}/{}", c.tid, if c.elapsed.is_some() || c.text.starts_with("parked") { "live" } else { c.text.as_str() }))).collect();
    if said != s.strip_said {
        s.strip_said = said;
        changed = true;
    }
    changed |= step_dither_field(s, clock, dt, m.mode, tx);
    if let Some(p) = &s.landing_pulse
        && (s.reduced_motion.get() || s.motion.force_reduced || clock - p.started_at >= crate::scope::LANDING_PULSE_SECS)
    {
        s.landing_pulse = None;
        changed = true;
    }
    changed |= step_tangle_ease(s, dt);
    step_scope_clock(s, clock, dt, tx);
    let timed = m.chips.iter().any(|c| c.elapsed.is_some() || c.text.starts_with("parked"));
    if timed && !s.harness.fixture {
        let shown = m.sentences().join("|");
        if shown != s.strip_shown {
            s.strip_shown = shown;
            changed = true;
        }
        tx.wake_at(clock + 0.5);
    }
    let next = s.notes.iter().flat_map(|n| [n.until, n.at + crate::strip::FINISHED_BAND_SECS]).chain(s.views.values().filter_map(|v| v.outcome.as_ref().map(|(_, u)| *u))).filter(|t| *t > clock && *t < clock + 3600.0).reduce(f64::min);
    if let Some(next) = next {
        tx.wake_at(next + 0.01);
    }
    let count = dock_badge_count(s);
    if count != s.badge {
        s.badge = count;
        set_badge(count);
    }
    changed
}

/// Canonical macOS Dock badge count, derived directly from the unified cross-project urgency
/// selector (`urgency::select`, SG-1 Single Source of Truth).
pub fn dock_badge_count(s: &UiState) -> u32 {
    crate::urgency::select(s).urgent_count() as u32
}

fn expire_strip_moments(s: &mut UiState, clock: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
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
    changed
}

fn step_dither_field(s: &mut UiState, clock: f64, dt: f64, mode: crate::dither::Mode, tx: &mut Tx) -> bool {
    if s.harness.fixture || s.reduced_motion.get() {
        if s.field.mode() != mode {
            s.field = crate::dither::Field::at(mode);
            return true;
        }
        return false;
    }
    s.field.retarget(mode);
    let moving = s.field.step(dt as f32);
    if (moving || s.motion.field_moving) && (!moving || clock - s.field_published_at >= 1.0 / 30.0 - 1e-6) {
        s.field_published_at = clock;
        s.field_live.publish(s.field.frame());
    }
    s.motion.field_moving = moving;
    if moving {
        tx.wake_at(clock + 1.0 / 30.0);
    }
    false
}

fn step_tangle_ease(s: &mut UiState, dt: f64) -> bool {
    if s.reduced_motion.get() || s.motion.force_reduced {
        if s.tangle_ease != 0.0 {
            s.tangle_ease = 0.0;
            return true;
        }
        return false;
    }
    let target = crate::scope::tangle_hover_target(s);
    let diff = target - s.tangle_ease;
    if diff.abs() > 0.005 {
        let step = (dt as f32).clamp(0.0, 0.1);
        let alpha = 1.0 - (-16.0 * step).exp();
        s.tangle_ease += diff * alpha;
        if (target - s.tangle_ease).abs() <= 0.005 {
            s.tangle_ease = target;
            return target == 0.0;
        }
    } else if s.tangle_ease != target {
        s.tangle_ease = target;
        return target == 0.0;
    }
    false
}

fn step_scope_clock(s: &mut UiState, clock: f64, dt: f64, tx: &mut Tx) {
    if s.harness.fixture || s.reduced_motion.get() || s.motion.force_reduced || !crate::scope::animating(s) {
        return;
    }
    let step = (dt as f32).clamp(0.0, 0.1);
    s.scope_clock = (s.scope_clock + step) % 3600.0;
    crate::scope::advance_phases(s, step as f64);
    let pulse_prog = crate::scope::landing_pulse_progress(s, s.open_thread.as_deref());
    let fast = pulse_prog.is_some() || crate::scope::tangle_animating(s);
    let interval = if fast { 1.0 / 60.0 } else { 1.0 / 30.0 };
    if clock - s.scope_published_at >= interval - 1e-6 {
        s.scope_published_at = clock;
        s.scope_live.publish(s.scope_clock, &s.scope_phases, pulse_prog, s.tangle_ease);
    }
    tx.wake_at(clock + interval);
}

/// Desktop notifications: the coordinator posted, a thread errored, a thread needs input, a thread parked
/// on a usage limit (plus every turn when the project asks for it). Only a bundled `.app` can post; otherwise the dot and a toast
/// carry the same news.
pub fn notify(s: &mut UiState, slug: &str, kind: NotifyKind, title: &str, body: &str) {
    let mode = s.projects.iter().find(|p| p.slug == slug).map(|p| s.effective(p).notifications).unwrap_or_else(|| s.project_defaults().notifications);
    if !mode.wants(kind) || s.harness.fixture {
        return;
    }
    // A thread the words name (`@t-0025`) reads as its title, as it does in the app.
    let body = s.views.get(slug).map_or_else(|| body.to_owned(), |v| crate::view::mention::with_titles(&v.threads, body));
    let body = body.as_str();
    if s.poster.available() {
        if !s.poster.app_focused() {
            let id = format!("{slug}:{}:{title}", kind.as_str());
            s.poster.post(&crate::notify::Note { id, title: title.to_owned(), body: body.to_owned(), project: slug.to_owned() });
        }
    } else if !matches!(kind, NotifyKind::Coordinator | NotifyKind::Turn) {
        // Unbundled (cargo run): fall back to an in-app toast for the things that need the user.
        s.toast(format!("{title}: {body}"));
    }
}

/// Stop the hub (and with it every child process) when the app quits. What changed in the last
/// second (a pin, the sort) is handed over first: the hub saves it before it stops.
pub fn shutdown(s: &mut UiState) {
    // Every terminal shell gets SIGHUP (a busy one's quit confirm comes later, brief §2.5).
    crate::terminal::shutdown(s);
    if let Some(mut srv) = s.html_review.take() {
        srv.shutdown();
    }
    if s.frecency_dirty_at.take().is_some() {
        s.frecency_persisted = s.frecency.entries.clone();
    }
    if !s.harness.fixture && s.startup.probed && s.hub.is_some() {
        let prefs = s.prefs();
        if s.saved_prefs.as_ref() != Some(&prefs) {
            s.send(loom_core::hub::Command::SaveUi(Box::new(prefs.clone())));
            s.saved_prefs = Some(prefs);
        }
    }
    if let Some(h) = s.hub.take() {
        h.shutdown();
    }
}

/// While the coordinator conversation is on screen, everything in it counts as seen; a thread's
/// "Coordinator" crumb shows the unread dot for replies after that. A project opened straight
/// into a thread starts from what is there.
fn seen_tick(s: &mut UiState) {
    let Some(slug) = s.current.clone() else { return };
    let replies = s.views.get(&slug).map_or(0, |v| v.conv.iter().filter(|e| matches!(e.body, loom_core::model::ConvBody::Coordinator { .. })).count());
    // The Overview and What's New sheets cover the conversation, so replies under them are not seen yet.
    let looking = s.screen == crate::state::Screen::Main && s.open_thread.is_none() && !s.overview_open && !s.constellation_open() && !s.whats_new.open;
    // Suggestion cards on screen are read: the project row stops counting them.
    if looking && let Some(last) = s.views.get(&slug).and_then(|v| v.conv.last()).map(|e| e.n) && s.cards_seen.get(&slug) != Some(&last) {
        s.cards_seen.insert(slug.clone(), last);
    }
    match s.conv_seen.get_mut(&slug) {
        Some(seen) if looking => *seen = replies,
        Some(_) => {}
        None => {
            s.conv_seen.insert(slug, replies);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_policy_follows_the_project_setting() {
        use loom_core::model::NotifyMode;
        for kind in [NotifyKind::Coordinator, NotifyKind::ThreadError, NotifyKind::NeedsInput, NotifyKind::Parked] {
            assert!(NotifyMode::Default.wants(kind));
            assert!(NotifyMode::EveryTurn.wants(kind));
            assert!(!NotifyMode::Off.wants(kind));
        }
        assert!(!NotifyMode::Default.wants(NotifyKind::Turn));
        assert!(NotifyMode::EveryTurn.wants(NotifyKind::Turn));
        assert!(!NotifyMode::Off.wants(NotifyKind::Turn));
    }

    /// Suggestion cards count as read only while the project conversation is on screen, and
    /// the mark rides in the saved UI prefs.
    #[test]
    fn viewing_the_conversation_marks_its_cards_read() {
        let mut s = UiState::blank();
        s.current = Some("p".into());
        let card = loom_core::model::ConvEntry { n: 4, ts: 0, body: loom_core::model::ConvBody::Suggestions(loom_core::model::SuggestionCard { text: String::new(), thread: None, items: Vec::new(), status: loom_core::model::CardStatus::Open }) };
        s.views.entry("p".into()).or_default().conv = vec![card];
        s.open_thread = Some("t-0001".into());
        seen_tick(&mut s);
        assert_eq!(s.cards_seen.get("p"), None, "a thread covers the conversation");
        s.open_thread = None;
        seen_tick(&mut s);
        assert_eq!(s.cards_seen.get("p"), Some(&4));
        assert_eq!(s.prefs().cards_seen.get("p"), Some(&4));
    }

    /// A write the hub never received is said beside its control, not dropped; using the
    /// control again, the hub's own report, and leaving the page each clear it.
    #[test]
    fn a_write_the_hub_cannot_take_is_reported_beside_its_control() {
        use loom_core::hub::{Command, ProjectEdit};
        let mut s = UiState::blank();
        s.hub = Some(hub::HubHandle::detached());
        let rename = || Command::UpdateProject { slug: "p".into(), edit: ProjectEdit::Name("New name".into()) };
        s.send(rename());
        let said = s.writes.error("settings-name").map(str::to_owned);
        assert!(said.as_deref().is_some_and(|m| m.contains("was not saved")), "rename failure recorded: {said:?}");
        s.send(Command::StopThread { slug: "p".into(), tid: "t-0001".into() });
        s.send(Command::AnswerPermission { slug: "p".into(), tid: "t-0001".into(), req: "r1".into(), choice: hub::PermChoice::Deny(None) });
        assert!(s.writes.error("thread-stop").is_some() && s.writes.error("perm:r1").is_some());
        // A command that is not a keyed write still says it went nowhere.
        s.send(Command::Refresh);
        assert_eq!(s.toasts.len(), 1);

        // The Saved mark never shows over a failed write.
        s.mark_saved("settings-name");
        assert!(!s.saved_shown("settings-name"));
        // The hub reports a write that went through: its line goes.
        s.apply(UiEvent::WriteOk { key: "thread-stop".into() });
        assert!(s.writes.error("thread-stop").is_none());
        // Retrying clears the old line first; with a live hub it would stay clear.
        s.hub = None;
        s.send(rename());
        assert!(s.writes.error("settings-name").is_none());
        // A hub-reported failure, then leaving Settings, then opening another thread.
        s.apply(UiEvent::WriteError { key: "settings-goal".into(), message: "Could not save project: disk full".into() });
        assert_eq!(s.writes.error("settings-goal"), Some("Could not save project: disk full"));
        s.leave_settings();
        assert!(s.writes.error("settings-goal").is_none());
        s.open_thread("t-0002");
        assert!(s.writes.is_empty(), "nothing lingers: {:?}", s.writes);
    }

    #[test]
    fn pace_only_animates_streams_actually_on_screen() {
        use crate::state::Screen;
        let burst = "one two three four five six seven eight nine ten eleven twelve";
        let setup = |screen: Screen, thread: bool, sheet: bool| {
            let mut s = UiState::blank();
            s.current = Some("demo".into());
            s.open_thread = thread.then(|| "t-1".into());
            s.screen = screen;
            s.checkpoints = (thread && sheet).then(|| "t-1".into());
            s.apply(UiEvent::CoordState { slug: "demo".into(), busy: true, stream: burst.into(), stuck: None, running: None, status: None });
            s.apply(UiEvent::ThreadStream { slug: "demo".into(), tid: "t-1".into(), text: burst.into() });
            s
        };

        // On Review (not Main), neither coordinator nor thread stream animates.
        let mut s = setup(Screen::Review, true, false);
        assert_eq!(pace_step(&mut s, 1.0 / 60.0), (false, false));
        assert_eq!(s.views["demo"].stream_pace.visible(burst), burst);
        assert_eq!(s.views["demo"].stream_paces["t-1"].visible(burst), burst);

        // On Main with no thread open, the coordinator paces and the thread catches up.
        let mut s = setup(Screen::Main, false, false);
        let (_, pending) = pace_step(&mut s, 1.0 / 60.0);
        assert!(pending);
        assert!(s.views["demo"].stream_pace.pending(burst));
        assert!(!s.views["demo"].stream_paces["t-1"].pending(burst));

        // On Main with the thread's Checkpoints sheet over it, both catch up.
        let mut s = setup(Screen::Main, true, true);
        let (_, pending) = pace_step(&mut s, 1.0 / 60.0);
        assert!(!pending);
        assert!(!s.views["demo"].stream_pace.pending(burst));
        assert!(!s.views["demo"].stream_paces["t-1"].pending(burst));

        // On Main with the thread open and no sheet over it, the thread paces and the
        // coordinator, which is not on screen, catches up.
        let mut s = setup(Screen::Main, true, false);
        let (_, pending) = pace_step(&mut s, 1.0 / 60.0);
        assert!(pending);
        assert!(!s.views["demo"].stream_pace.pending(burst));
        assert!(s.views["demo"].stream_paces["t-1"].pending(burst));
    }
}
