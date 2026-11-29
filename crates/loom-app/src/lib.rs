//! The Loom desktop app: a Rune UI over `loom-core`'s hub.
//!
//! Stable element keys are a contract with the tests and `scripts/check_tree.py`; they are listed
//! in `docs/keys.md`.

pub mod bridge;
pub mod scenes;
pub mod state;
pub mod theme;
pub mod view;

use rune::{App, AppSpec, Chrome, KeyEvent, Tx};
use state::{Screen, UiState};

pub const TITLE: &str = "Loom";
pub const SIZE: (f32, f32) = (1280.0, 800.0);

fn init() -> UiState {
    bridge::initial_state(bridge::Boot::from_env())
}

fn on_key(s: &mut UiState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if rune_kit::shell::is_sidebar_toggle(ev) {
        s.sidebar.toggle();
        return true;
    }
    if ev.is_command('i') && ev.mods.alt {
        s.inspector.toggle();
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
    if matches!(ev.key, rune::Key::Escape) && s.screen != Screen::Main {
        s.screen = Screen::Main;
        return true;
    }
    false
}

/// The app's spec: what `loom`, the headless CLI and `headless_runtime` tests all run.
pub fn spec() -> AppSpec<UiState> {
    AppSpec { min_size: Some((900.0, 560.0)), scenes: scenes::SCENES, setup: Some(bridge::setup), poll: Some(bridge::poll), on_key: Some(on_key), ..AppSpec::new(TITLE, SIZE, init, view::view) }
}

pub fn chrome() -> Chrome {
    Chrome { full_size_content: true, traffic_lights: Some((16.0, 25.0)), drag_regions: true }
}

pub fn app() -> App<UiState> {
    App::new(spec()).chrome(chrome()).standard_menus().on_quit(|s, _| bridge::shutdown(s)).on_close(|s, _| bridge::shutdown(s))
}

pub fn run() {
    // `loom --loom-notify-check`: say whether desktop notifications can be posted from this
    // launch (only a bundled .app can) and exit. Used by the bundle check in scripts/verify.py.
    if std::env::args().any(|a| a == "--loom-notify-check") {
        println!("notifications available: {}", rune_notify::available());
        return;
    }
    let app = app();
    // Clicking a notification brings Loom forward on the project it was about.
    let handle = app.handle();
    rune_notify::on_click(move |click| {
        let slug = click.get("project").map(str::to_owned);
        handle.update(move |s, _| {
            if let Some(slug) = slug.filter(|sl| s.projects.iter().any(|p| &p.slug == sl)) {
                s.select_project(&slug);
                s.inspector.set_open(true);
            }
        });
        handle.focus();
    });
    app.run();
}
