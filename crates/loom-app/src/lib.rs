//! The Loom desktop app: a Rune UI over `loom-core`'s hub.
//!
//! Stable element keys are a contract with the driven tests and `scripts/verify.py`
//! (`SCENE_KEYS`); they are listed in `docs/keys.md`.

pub mod bridge;
pub mod compose;
pub mod dither;
pub mod icons;
pub mod notify;
pub mod prose;
pub mod rail;
pub mod scene_batch;
pub mod scenes;
pub mod state;
pub mod strip;
pub mod theme;
pub mod trunc;
pub mod view;

use rune::{App, AppSpec, Chrome, KeyEvent, Tx};
use state::{Screen, UiState};

pub const TITLE: &str = "Loom";

/// The window title: `LOOM_TITLE` when set (`scripts/dev.sh` runs "Loom Dev" beside the installed
/// app, so the two windows are told apart), else "Loom".
pub fn title() -> &'static str {
    static T: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    T.get_or_init(|| match std::env::var("LOOM_TITLE") {
        Ok(t) if !t.trim().is_empty() => Box::leak(t.trim().to_owned().into_boxed_str()),
        _ => TITLE,
    })
}
pub const SIZE: (f32, f32) = (1280.0, 800.0);

fn init() -> UiState {
    bridge::initial_state(bridge::Boot::from_env())
}

fn on_key(s: &mut UiState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    // Any input skips the launch mark (and that is all the key does).
    if s.launch.take().is_some() {
        return true;
    }
    // Keyboard-initiated actions never animate.
    tx.instant();
    if rune_kit::shell::is_sidebar_toggle(ev) {
        s.sidebar.toggle();
        return true;
    }
    if ev.is_command('i') && ev.mods.alt {
        s.toggle_rail();
        return true;
    }
    if ev.is_command('n') {
        s.new_project.open = true;
        tx.focus("np-name", false);
        return true;
    }
    if ev.is_command(',') && s.project().is_some() {
        s.load_settings_drafts();
        s.screen = Screen::Settings;
        return true;
    }
    if s.screen == Screen::Review && s.review.is_some() && s.diff.key(ev, tx) {
        return true;
    }
    // ---- phase 3 lane A (Q1 handoff, Q2 fan-out, Q3 import): add above this line ----
    // ----
    // Cmd+P opens the prompt picker for the composer that has focus (the coordinator's otherwise).
    if ev.is_command('p') && !ev.mods.shift && s.screen == Screen::Main && s.project().is_some() {
        let target = if s.picker.as_ref().is_some_and(|p| p.target == view::prompts::Target::Thread) || tx.focus_within("thread-composer") { view::prompts::Target::Thread } else { view::prompts::Target::Coordinator };
        view::prompts::toggle_from_keyboard(s, target, tx);
        return true;
    }
    // ---- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line ----
    // Escape closes a comment being written before it leaves the page.
    if matches!(ev.key, rune::Key::Escape) && s.screen == Screen::Review && s.comment_draft.is_some() {
        s.cancel_comment();
        return true;
    }
    if matches!(ev.key, rune::Key::Escape) && s.screen == Screen::Settings {
        s.leave_settings();
        return true;
    }
    if matches!(ev.key, rune::Key::Escape) && s.screen != Screen::Main {
        s.screen = Screen::Main;
        return true;
    }
    false
}

/// The app's spec: what `loom`, the headless CLI and `headless_runtime` tests all run.
pub fn spec() -> AppSpec<UiState> {
    AppSpec { min_size: Some((900.0, 560.0)), scenes: scenes::SCENES, setup: Some(bridge::setup), poll: Some(bridge::poll), on_key: Some(on_key), ..AppSpec::new(title(), SIZE, init, view::view) }
}

pub fn chrome() -> Chrome {
    Chrome { full_size_content: true, traffic_lights: Some((16.0, 25.0)), drag_regions: true }
}

pub fn app() -> App<UiState> {
    App::new(spec()).chrome(chrome()).standard_menus().on_quit(|s, _| bridge::shutdown(s)).on_close(|s, _| bridge::shutdown(s))
}

pub fn run() {
    // `loom --scene-batch JOBS.json`: render many scenes from one process start, then exit.
    if let Some(jobs) = scene_batch::arg() {
        std::process::exit(scene_batch::run(&jobs));
    }
    // `loom --loom-notify-check`: say whether desktop notifications can be posted from this
    // launch (only a bundled .app can) and exit. Used by the bundle check in scripts/verify.py.
    if std::env::args().any(|a| a == "--loom-notify-check") {
        println!("notifications available: {}", rune_notify::available());
        return;
    }
    // A real window plays the launch mark; headless captures and `--scene` runs do not.
    if rune::tooling::headless_run().is_none() && !std::env::args().any(|a| a == "--scene") {
        bridge::LAUNCH_MARK.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    let app = app().on_window(|w| bridge::WINDOW.with(|slot| *slot.borrow_mut() = Some(w.clone())));
    // Clicking a notification brings Loom forward on the project it was about.
    let handle = app.handle();
    rune_notify::on_click(move |click| {
        let slug = click.get("project").map(str::to_owned);
        handle.update(move |s, _| {
            if let Some(slug) = slug.filter(|sl| s.projects.iter().any(|p| &p.slug == sl)) {
                s.select_project(&slug);
                s.rail.opened(&mut s.inspector);
            }
        });
        handle.focus();
    });
    app.run();
}
