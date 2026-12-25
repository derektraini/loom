//! The Loom desktop app: a Rune UI over `loom-core`'s hub.
//!
//! Stable element keys are a contract with the driven tests and `scripts/verify.py`
//! (`SCENE_KEYS`); they are listed in `docs/keys.md`.

pub mod bridge;
pub mod cli_install;
pub mod compose;
pub mod devbuild;
pub mod dither;
pub mod emphasis;
pub mod focus_recovery;
pub mod genui;
pub mod html_review;
pub mod icons;
pub mod images;
pub mod layers;
pub mod listbox;
pub mod macos_chrome;
pub mod notify;
pub mod ports;
pub mod prose;
pub mod rail;
pub mod scene_batch;
pub mod scenes;
pub mod scope;
pub mod state;
pub mod strip;
pub mod terminal;
pub mod theme;
pub mod tool_runs;
pub mod totbuild;
pub mod trunc;
pub mod urgency;
pub mod view;

use rune::{App, AppSpec, Chrome, KeyEvent, Tx};
use state::{Screen, UiState};

pub const TITLE: &str = "Loom";
/// Names the window when set, so a dev build (`scripts/dev.sh` sets `Loom Dev`) is easy to tell
/// apart from the installed Loom, for you and for agents that look windows up by title.
pub const TITLE_ENV: &str = "LOOM_TITLE";

/// The window title: `LOOM_TITLE` when set and not empty, else [`TITLE`].
pub fn title() -> &'static str {
    static T: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    T.get_or_init(|| match std::env::var(TITLE_ENV) {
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
    tx.instant();
    let top = layers::top_layer(s);
    let blocked = layers::has_blocking_modal(s);
    if ev.is_command('k') && !ev.mods.shift && !ev.mods.alt {
        return toggle_quick_jump(s, tx);
    }
    if ev.is_command('j') && !ev.mods.shift && !ev.mods.alt {
        if blocked || !matches!(s.screen, Screen::Main | Screen::Review) || s.project().is_none() {
            return false;
        }
        terminal::toggle(s, tx);
        return true;
    }
    if !blocked && s.terminal.open && tx.focus_within(terminal::PANE_KEY) && terminal_split_key(s, ev, tx) {
        return true;
    }
    if ev.is_command('d') && !ev.mods.shift && !ev.mods.alt && tx.key_fallback() == Some(rune::KeyFallback::Menu) {
        return true;
    }
    if matches!(ev.key, rune::Key::Escape) && tx.focus_within(terminal::PANE_KEY) && top.is_none() {
        return false;
    }
    if !blocked && s.screen == Screen::Review && s.review.is_some() && matches!(top, None | Some(layers::Layer::SubScreen)) && s.diff.key(ev, tx) {
        return true;
    }
    if matches!(ev.key, rune::Key::Escape) {
        return escape_key(s, tx);
    }
    if top == Some(layers::Layer::Constellation) {
        if ev.is_command('i') && ev.mods.shift && !ev.mods.alt {
            s.close_constellation();
            tx.focus(crate::state::CONSTELLATION_TRIGGER, false);
            return true;
        }
        return view::constellation::handle_key(s, ev, tx);
    }
    if top == Some(layers::Layer::WhatsNew) && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt && whats_new_key(s, ev, tx) {
        return true;
    }
    if blocked {
        return false;
    }
    page_shortcut_key(s, ev, tx)
}

fn terminal_split_key(s: &mut UiState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.is_command('d') && !ev.mods.alt {
        let dir = if ev.mods.shift { terminal::SplitDir::Down } else { terminal::SplitDir::Right };
        terminal::split(s, dir, tx);
        return true;
    }
    if ev.is_command('w') && !ev.mods.shift && !ev.mods.alt {
        if terminal::pane_count(s) > 1 {
            if let Some(pane) = terminal::active_pane_id(s) {
                terminal::close_pane(s, pane, tx);
            }
        } else {
            tx.instant();
            terminal::toggle(s, tx);
        }
        return true;
    }
    if ev.mods.cmd && ev.mods.alt && !ev.mods.shift && terminal::pane_count(s) > 1 {
        #[expect(clippy::wildcard_enum_match_arm, reason = "external rune::Key has many non-navigation variants")]
        let nav = match ev.key {
            rune::Key::Left => Some(terminal::NavDir::Left),
            rune::Key::Right => Some(terminal::NavDir::Right),
            rune::Key::Up => Some(terminal::NavDir::Up),
            rune::Key::Down => Some(terminal::NavDir::Down),
            _ => None,
        };
        if let Some(dir) = nav {
            terminal::navigate_pane(s, dir, tx);
            return true;
        }
    }
    false
}

fn escape_key(s: &mut UiState, tx: &mut Tx) -> bool {
    if layers::dismiss_top(s, tx) {
        return true;
    }
    if s.screen == Screen::Main && !tx.focus_within(terminal::PANE_KEY) {
        let target = if s.open_thread.is_some() { compose::Target::Thread } else { compose::Target::Coordinator };
        if s.has_improve(target) {
            tx.instant();
            s.dismiss_improve(target);
            tx.focus(target.input(), false);
            return true;
        }
        if s.open_thread.is_none() && s.has_btw() {
            tx.instant();
            s.dismiss_btw();
            tx.focus(compose::Target::Coordinator.input(), false);
            return true;
        }
        if s.open_thread.is_some() {
            tx.instant();
            s.open_thread = None;
            s.checkpoints = None;
            return true;
        }
    }
    false
}

fn trigger_improve_shortcut(s: &mut UiState, tx: &mut Tx) -> bool {
    if layers::has_blocking_modal(s) || s.screen != Screen::Main || s.project().is_none() {
        return false;
    }
    let target = if s.open_thread.is_some() { compose::Target::Thread } else { compose::Target::Coordinator };
    if target == compose::Target::Thread
        && s.open_thread.as_deref().and_then(|tid| s.thread(tid)).is_some_and(loom_core::model::ThreadMeta::read_only)
    {
        return false;
    }
    tx.instant();
    if s.improve_slip(target).is_some_and(state::ImproveSlip::is_running) {
        s.dismiss_improve(target);
        tx.focus(target.input(), false);
    } else {
        s.start_improve(target, None);
    }
    true
}

fn whats_new_key(s: &mut UiState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    #[expect(clippy::wildcard_enum_match_arm, reason = "external rune::Key has many non-stepping variants")]
    match &ev.key {
        rune::Key::Left => { tx.instant(); view::whats_new::step(s, -1); true }
        rune::Key::Right => { tx.instant(); view::whats_new::step(s, 1); true }
        rune::Key::Enter => { tx.instant(); view::whats_new::next_or_done(s); true }
        rune::Key::Text(t) if matches!(t.as_str(), "1" | "2" | "3" | "4") => {
            let idx = (t.as_bytes()[0] - b'1') as usize;
            if idx < view::whats_new::slide_count() { tx.instant(); s.whats_new.slide = idx; true } else { false }
        }
        _ => false,
    }
}

fn page_shortcut_key(s: &mut UiState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if nav_shortcut_key(s, ev, tx) {
        return true;
    }
    if ev.is_command('b') && ev.mods.shift && ev.mods.alt {
        tx.instant();
        s.hide_sidebar_completely();
        return true;
    }
    if rune_kit::shell::is_sidebar_toggle(ev) {
        tx.instant();
        s.toggle_sidebar();
        return true;
    }
    if ev.is_command('r') && ev.mods.shift && !ev.mods.alt && s.dev.is_some() {
        devbuild::request(s, tx);
        return true;
    }
    if is_ctrl_cmd_i(ev) {
        return toggle_thread_details_shortcut(s, tx);
    }
    if ev.is_command('i') && ev.mods.shift && !ev.mods.alt && s.screen == Screen::Main && s.project().is_some() {
        s.toggle_constellation();
        return true;
    }
    if ev.is_command('p') && ev.mods.shift && !ev.mods.alt {
        return trigger_improve_shortcut(s, tx);
    }
    if ev.is_command('i') && ev.mods.alt && !ev.mods.shift {
        s.toggle_queue();
        return true;
    }
    if ev.is_command('f') && ev.mods.alt && !ev.mods.shift && s.screen == Screen::Main {
        s.focus_project_filter(tx);
        return true;
    }
    if ev.is_command('n') {
        s.new_project.open = true;
        tx.focus("np-name", false);
        return true;
    }
    if ev.is_command(',') {
        s.open_loom_settings();
        return true;
    }
    if ev.is_command(';') && s.project().is_some() {
        if s.screen != Screen::Settings {
            if s.screen == Screen::LoomSettings {
                s.leave_loom_settings();
            }
            s.open_project_settings();
        }
        return true;
    }
    false
}

fn nav_shortcut_key(s: &mut UiState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.is_command('[') && !ev.mods.shift && !ev.mods.alt {
        if s.screen != Screen::Main {
            tx.instant();
            view::palette::leave_subscreen(s, false);
            return true;
        }
        if s.open_thread.is_some() {
            tx.instant();
            s.open_thread = None;
            s.checkpoints = None;
            return true;
        }
        return false;
    }
    if ev.is_command('d') && ev.mods.shift && !ev.mods.alt && s.screen == Screen::Main {
        return open_review_shortcut(s, tx) || tx.key_fallback() == Some(rune::KeyFallback::Menu);
    }
    if ev.is_command('h') && ev.mods.shift && !ev.mods.alt && s.screen == Screen::Main {
        if let Some(tid) = s.open_thread.clone() {
            s.checkpoints = Some(tid);
            return true;
        }
        return false;
    }
    if ev.mods.cmd && ev.mods.alt && !ev.mods.shift && matches!(ev.key, rune::Key::Down | rune::Key::Up) {
        let dir = if matches!(ev.key, rune::Key::Down) { 1 } else { -1 };
        return view::palette::jump_needs_you(s, dir, tx);
    }
    if ev.is_command(']') && !ev.mods.shift {
        return view::palette::jump_needs_you(s, if ev.mods.alt { -1 } else { 1 }, tx);
    }
    if ev.is_command('}') && !ev.mods.alt {
        return view::palette::jump_needs_you(s, -1, tx);
    }
    false
}

/// The app's spec: what `loom`, the headless CLI and `headless_runtime` tests all run.
pub fn spec() -> AppSpec<UiState> {
    AppSpec { min_size: Some((900.0, 560.0)), scenes: scenes::SCENES, fonts: theme::FONTS, families: theme::FAMILIES, setup: Some(bridge::setup), poll: Some(bridge::poll), on_key: Some(on_key), ..AppSpec::new(title(), SIZE, init, view::view) }
}

fn is_headless_cli() -> bool {
    rune::tooling::headless_run().is_some()
        || std::env::args().any(|a| matches!(a.as_str(), "--snap" | "--tree" | "--clip" | "--script" | "--scene-batch" | "--chrome"))
}

pub fn chrome() -> Chrome {
    // On live macOS windows, `macos_chrome` owns the titlebar `-layout` hook so traffic lights
    // can stack vertically in the 56 pt slim rail without fighting Rune's horizontal hook.
    // Headless captures keep `traffic_lights: Some(..)` for `--chrome` overlay & inset checks.
    #[cfg(target_os = "macos")]
    let traffic_lights = if is_headless_cli() { Some(macos_chrome::HORIZONTAL_ORIGIN) } else { None };
    #[cfg(not(target_os = "macos"))]
    let traffic_lights = Some(macos_chrome::HORIZONTAL_ORIGIN);
    Chrome { full_size_content: true, traffic_lights, drag_regions: true }
}

fn toggle_quick_jump(s: &mut UiState, tx: &mut Tx) -> bool {
    let top = layers::top_layer(s);
    if top == Some(layers::Layer::Palette) {
        s.close_palette();
        return true;
    }
    if !layers::has_blocking_modal(s) || matches!(top, Some(layers::Layer::Overview | layers::Layer::WhatsNew)) {
        s.open_palette(tx);
        return true;
    }
    false
}

fn is_ctrl_cmd_i(ev: &KeyEvent) -> bool {
    ev.mods.cmd
        && ev.mods.ctrl
        && !ev.mods.alt
        && !ev.mods.shift
        && (ev.is_command('i') || matches!(&ev.key, rune::Key::Text(t) if t.eq_ignore_ascii_case("i") || t == "\t"))
}

fn toggle_thread_details_shortcut(s: &mut UiState, tx: &mut Tx) -> bool {
    if layers::has_blocking_modal(s) || s.screen != Screen::Main {
        return false;
    }
    let Some(tid) = s.open_thread.clone() else { return false };
    let key = view::thread::details_menu_key(&tid);
    tx.instant();
    if s.open_menu.as_deref() == Some(key.as_str()) {
        s.open_menu = None;
        tx.focus("thread-details", true);
    } else {
        s.open_menu = Some(key);
    }
    true
}

fn open_review_shortcut(s: &mut UiState, tx: &mut Tx) -> bool {
    if layers::has_blocking_modal(s) || s.screen != Screen::Main {
        return false;
    }
    let Some(slug) = s.current.clone() else { return false };
    let tid = match s.open_thread.as_deref() {
        Some(id) => s.thread(id).filter(|t| t.branch().is_some()).map(|t| t.id.clone()),
        None => view::palette::needs_you_threads(s)
            .into_iter()
            .find(|id| s.thread(id).is_some_and(|t| t.state.kind() == loom_core::model::StateKind::ReadyForReview && t.branch().is_some())),
    };
    let Some(tid) = tid else { return false };
    tx.instant();
    tx.blur();
    view::board::open_review(s, &slug, &tid);
    true
}

fn split_terminal_menu(s: &mut UiState, dir: terminal::SplitDir, tx: &mut Tx) {
    if !s.window.focused || layers::has_blocking_modal(s) || !matches!(s.screen, Screen::Main | Screen::Review) || s.project().is_none() {
        return;
    }
    if !s.terminal.open {
        terminal::open(s, tx);
    }
    terminal::split(s, dir, tx);
}

/// Loom's own items in the macOS menu bar (mac-design Rule 17): Loom > Settings… (⌘,),
/// Project (New Project ⌘N, Quick Jump ⌘K, Improve Prompt ⇧⌘P, Plan, Files, Idea Constellation ⇧⌘I, Project Settings ⌘;),
/// View (Toggle Sidebar ⇧⌘B, Hide Sidebar Completely ⌥⇧⌘B, Toggle Needs You ⌥⌘I, Terminal ⌘J, Split Right ⌘D, Split Down),
/// Thread (Thread Details ⌃⌘I, Review Changes ⇧⌘D, Checkpoints… ⇧⌘H), and Help (What's New in Loom…, Start Interactive Tour).
///
/// Native menu items use macOS HIG Title Case and static `Toggle` verbs (`Toggle Sidebar`,
/// `Toggle Needs You`) because `rune::MenuItem` titles are registered once at launch; in-app UI
/// follows DESIGN.md sentence case (`Toggle Needs you` in Quick Jump matching `Toggle terminal`,
/// and live `Show Needs you` / `Hide Needs you` on the toolbar toggle).
///
/// Every menu key equivalent is strictly unique so AppKit never has an ambiguous chord:
/// `Thread > Review Changes` owns `⇧⌘D` (`cmd+shift+d`) in the menu bar with `keys_first()`,
/// while `View > Split Down` omits a duplicate key equivalent (inside the terminal, `on_key`
/// intercepts `⇧⌘D` first and splits down; outside the terminal, `on_key` consumes `⌘D`'s
/// `KeyFallback::Menu` so `⌘D` and `⇧⌘D` never open or split the terminal).
pub fn menu_items() -> Vec<rune::MenuItem<UiState>> {
    use rune::MenuItem;
    let item = |menu: Option<&str>, id: &str, title: &str, key: Option<&str>, f: fn(&mut UiState, &mut Tx)| {
        let mut m = MenuItem::new(title, f).id(id);
        if let Some(menu) = menu { m = m.menu(menu); }
        if let Some(spec) = key && let Ok(parsed) = spec.parse() { m = m.key_equivalent(parsed).keys_first(); }
        m
    };
    vec![
        item(None, "loom-settings", "Settings…", Some("cmd+comma"), |s, tx| { tx.instant(); s.open_loom_settings(); }),
        item(Some("Project"), "project-new", "New Project…", Some("cmd+n"), |s, tx| {
            if !layers::has_blocking_modal(s) { tx.instant(); s.new_project.open = true; tx.focus("np-name", false); }
        }),
        item(Some("Project"), "project-quick-jump", "Quick Jump…", Some("cmd+k"), |s, tx| { toggle_quick_jump(s, tx); }),
        item(Some("Project"), "project-improve-prompt", "Improve Prompt", Some("cmd+shift+p"), |s, tx| { trigger_improve_shortcut(s, tx); }),
        MenuItem::separator().menu("Project"),
        item(Some("Project"), "project-plan", "Plan", None, |s, _| { if !layers::has_blocking_modal(s) && s.project().is_some() { s.open_overview(state::OverviewTab::Plan); } }),
        item(Some("Project"), "project-files", "Files", None, |s, _| { if !layers::has_blocking_modal(s) && s.project().is_some() { s.open_overview(state::OverviewTab::Context); } }),
        item(Some("Project"), "project-scheduled", "Scheduled", None, |s, _| { if !layers::has_blocking_modal(s) && s.project().is_some() { s.open_overview(state::OverviewTab::Scheduled); } }),
        item(Some("Project"), "project-constellation", "Idea Constellation", Some("cmd+shift+i"), |s, tx| { if !layers::has_blocking_modal(s) && s.screen == Screen::Main && s.project().is_some() { tx.instant(); s.toggle_constellation(); } }),
        MenuItem::separator().menu("Project"),
        item(Some("Project"), "project-settings", "Project Settings…", Some("cmd+semicolon"), |s, tx| {
            if !layers::has_blocking_modal(s) && s.project().is_some() {
                tx.instant();
                if s.screen == Screen::LoomSettings { s.leave_loom_settings(); }
                s.open_project_settings();
            }
        }),
        item(Some("View"), "view-sidebar", "Toggle Sidebar", Some("cmd+shift+b"), |s, tx| { if !layers::has_blocking_modal(s) { tx.instant(); s.toggle_sidebar(); } }),
        item(Some("View"), "view-sidebar-hide", "Hide Sidebar Completely", Some("cmd+alt+shift+b"), |s, tx| { if !layers::has_blocking_modal(s) { tx.instant(); s.hide_sidebar_completely(); } }),
        item(Some("View"), "view-queue", "Toggle Needs You", Some("cmd+alt+i"), |s, tx| { if !layers::has_blocking_modal(s) && s.project().is_some() { tx.instant(); s.toggle_queue(); } }),
        MenuItem::separator().menu("View"),
        item(Some("View"), "view-terminal", "Terminal", Some("cmd+j"), |s, tx| { if matches!(s.screen, Screen::Main | Screen::Review) && !layers::has_blocking_modal(s) && s.project().is_some() { tx.instant(); terminal::toggle(s, tx); } }),
        item(Some("View"), "view-terminal-split-right", "Split Right", Some("cmd+d"), |s, tx| split_terminal_menu(s, terminal::SplitDir::Right, tx)),
        item(Some("View"), "view-terminal-split-down", "Split Down", None, |s, tx| split_terminal_menu(s, terminal::SplitDir::Down, tx)),
        item(Some("Thread"), "thread-details", "Thread Details", Some("ctrl+cmd+i"), |s, tx| { toggle_thread_details_shortcut(s, tx); }),
        item(Some("Thread"), "thread-review-changes", "Review Changes", Some("cmd+shift+d"), |s, tx| { open_review_shortcut(s, tx); }),
        item(Some("Thread"), "thread-checkpoints", "Checkpoints…", Some("cmd+shift+h"), |s, tx| { if !layers::has_blocking_modal(s) && s.screen == Screen::Main && let Some(tid) = s.open_thread.clone() { tx.instant(); s.checkpoints = Some(tid); } }),
        item(Some("Help"), "help-whats-new", "What's New in Loom…", None, |s, _| s.open_whats_new()),
        item(Some("Help"), "help-tour", "Start Interactive Tour", None, |s, tx| { if !layers::has_blocking_modal(s) { view::tour::open(s, tx); } }),
    ]
}

pub fn app() -> App<UiState> {
    let mut app = App::new(spec()).chrome(chrome()).standard_menus();
    for item in menu_items() {
        app = app.menu_item(item);
    }
    // Loom Dev › Rebuild & Relaunch (a Loom Dev bundle only).
    for item in devbuild::menu_items(devbuild::DevInfo::detect().as_ref()) {
        app = app.menu_item(item);
    }
    app.on_focus(bridge::on_focus)
        .on_ime(terminal::on_ime)
        .on_quit_request(terminal::on_quit_request)
        .on_close_request(terminal::on_close_request)
        .on_quit(|s, _| bridge::shutdown(s))
        .on_close(|s, _| bridge::shutdown(s))
}

pub fn run() -> std::process::ExitCode {
    use std::process::ExitCode;
    // `loom --loom-notify-check`: say whether desktop notifications can be posted from this
    // launch (only a bundled .app can) and exit. Used by the bundle check in scripts/verify.py.
    if std::env::args().any(|a| a == "--loom-notify-check") {
        println!("notifications available: {}", rune_notify::available());
        return ExitCode::SUCCESS;
    }
    if std::env::args().any(|a| a == "--scene-batch") {
        if let Err(e) = scene_batch::run_from_args(std::env::args().skip(1)) {
            eprintln!("scene-batch: {e}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }
    // A real window plays the launch mark; headless captures and `--scene` runs do not.
    if rune::tooling::headless_run().is_none() && !std::env::args().any(|a| a == "--scene") {
        bridge::LAUNCH_MARK.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    // Only a real window opens other apps (prose::SYSTEM_OPEN); tests and headless runs
    // never start one.
    if rune::tooling::headless_run().is_none() {
        install_panic_log();
        prose::SYSTEM_OPEN.store(true, std::sync::atomic::Ordering::Relaxed);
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
    ExitCode::SUCCESS
}

/// Append uncaught panics from a bundled window run (where LaunchServices sends stderr to
/// `/dev/null`) to `<home>/logs/panic.log`, then delegate to the previous hook.
fn install_panic_log() {
    let log_path = loom_core::store::default_home().join("logs").join("panic.log");
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(dir) = log_path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&log_path) {
            use std::io::Write;
            let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let thread = std::thread::current();
            let name = thread.name().unwrap_or("<unnamed>");
            let bt = std::backtrace::Backtrace::force_capture();
            let _ = writeln!(f, "--- panic unix={ts} thread={name} ---\n{info}\n{bt}");
        }
        prev(info);
    }));
}

#[cfg(test)]
mod tests {
    #[test]
    fn menu_item_shortcuts_all_parse() {
        let src = include_str!("lib.rs");
        let body = src.split("pub fn menu_items()").nth(1).and_then(|s| s.split("pub fn app()").next()).unwrap();
        let mut count = 0usize;
        let mut rest = body;
        while let Some(i) = rest.find("Some(\"cmd+") {
            rest = &rest[i + 6..];
            let end = rest.find('"').unwrap();
            let spec = &rest[..end];
            let parsed: Result<rune::Shortcut, _> = spec.parse();
            assert!(parsed.is_ok(), "invalid menu shortcut spec: {spec:?}");
            count += 1;
            rest = &rest[end + 1..];
        }
        assert!(count >= 10, "expected >= 10 menu shortcuts, found {count}");
        assert!(body.contains("\"Toggle Needs You\""), "View menu should unify Right Rail name as Toggle Needs You");
        assert!(!body.contains("\"Show/Hide Queue\""), "View menu should not use legacy Show/Hide Queue");
        assert!(body.contains("\"Checkpoints…\""), "Thread > Checkpoints should end with ellipsis");
        assert!(body.contains("\"Idea Constellation\""), "Project menu should include Idea Constellation");
        assert!(body.contains("\"Start Interactive Tour\""), "Help menu should include Start Interactive Tour");
    }
}
