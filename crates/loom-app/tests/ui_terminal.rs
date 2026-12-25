//! The bottom terminal pane (brief t-0069 §2, P2): ⌘J opens, focuses and hides it and gives the
//! keyboard back; Escape and Ctrl chords reach the shell while ⌘ chords stay Loom's; each view
//! keeps its own shell in its own folder; the pane never pushes the composer off screen.
//!
//! Every shell here is `/bin/sh` (`LOOM_NO_LOGIN_SHELL=1`), never the user's login shell.

mod common;
use common::*;
use loom_app::state::UiState;
use loom_app::terminal;
use rune::{App, Env, Key, KeyEvent, Mods, Runtime};
use std::path::PathBuf;

fn no_login_shell() {
    // Same value from every test thread; the shell resolves it at spawn.
    // SAFETY: every test thread sets the same value, and the shell reads it only when it spawns.
    unsafe { std::env::set_var("LOOM_NO_LOGIN_SHELL", "1") };
}

#[cfg(test)]
/// The thread-open fixture (no hub), with each thread's folder and the repository made real.
fn boot_at(size: (f32, f32)) -> (Runtime<UiState>, PathBuf, PathBuf, PathBuf) {
    no_login_shell();
    let root = std::fs::canonicalize(temp_dir("terminal")).expect("canonicalize terminal test dir");
    let (repo, a, b) = (root.join("repo"), root.join("wt-a"), root.join("wt-b"));
    for d in [&repo, &a, &b] {
        std::fs::create_dir_all(d).expect("create terminal fixture dir");
    }
    let (r2, a2, b2) = (repo.clone(), a.clone(), b.clone());
    let mut rt = App::new(loom_app::spec())
        .chrome(loom_app::chrome())
        .init(move || {
            let mut s = loom_app::bridge::initial_state(loom_app::bridge::Boot { home: None, providers: None, hub: false });
            (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "conversation").expect("conversation scene").1)(&mut s);
            s.projects[0].repos.truncate(1);
            s.projects[0].repos[0].path = r2.to_string_lossy().into_owned();
            let v = s.view_mut().expect("current project view");
            v.threads[0].cwd = a2.to_string_lossy().into_owned();
            v.threads[1].cwd = b2.to_string_lossy().into_owned();
            s
        })
        .headless_runtime(size, Env::new(false, 2.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    (rt, repo, a, b)
}

fn boot() -> (Runtime<UiState>, PathBuf, PathBuf, PathBuf) {
    boot_at(loom_app::SIZE)
}

fn press(rt: &mut Runtime<UiState>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    rt.frame(1.0 / 60.0);
}

fn cmd(rt: &mut Runtime<UiState>, c: char) {
    press(rt, Key::Command(c), Mods { cmd: true, ..Mods::default() });
}

fn ctrl(rt: &mut Runtime<UiState>, c: &str) {
    press(rt, Key::Text(c.into()), Mods { ctrl: true, ..Mods::default() });
}

fn focused(rt: &Runtime<UiState>) -> Option<String> {
    common::a11y::focused(rt)
}

fn screen(rt: &Runtime<UiState>) -> String {
    terminal::visible_text(&rt.state)
}

/// Wait for the shell's prompt (`sh` prints `$ ` or `# `, or `sh-3.2$ `).
fn wait_prompt(rt: &mut Runtime<UiState>) {
    pump_until(rt, 10.0, "the shell prompt", |rt| screen(rt).lines().any(|l| l.trim_end().ends_with('$') || l.trim_end().ends_with('#')));
}

fn run(rt: &mut Runtime<UiState>, line: &str) {
    type_text(rt, line);
    enter(rt);
}

fn shutdown(rt: &mut Runtime<UiState>) {
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn cmd_j_opens_focuses_then_returns_focus() {
    let (mut rt, repo, ..) = boot();
    click(&mut rt, "composer-input");
    let composer = focused(&rt);
    assert!(composer.is_some());
    assert!(!has(&rt, "terminal"));

    cmd(&mut rt, 'j');
    pump_until(&mut rt, 2.0, "the pane", |rt| has(rt, "terminal-grid"));
    pump_until(&mut rt, 2.0, "the grid takes the keyboard", |rt| focused(rt).as_deref() == Some("terminal-grid"));
    assert!(rt.state.terminal.open);
    // The Coordinator's shell runs in the repository, and the header says so by name.
    assert_eq!(text_under(&rt, "terminal-scope"), "Coordinator");
    wait_prompt(&mut rt);
    run(&mut rt, "pwd");
    let want = repo.to_string_lossy().into_owned();
    pump_until(&mut rt, 5.0, "pwd prints the repository", |rt| screen(rt).contains(&want));

    cmd(&mut rt, 'j');
    assert!(!rt.state.terminal.open, "⌘J in the terminal hides it");
    pump_until(&mut rt, 2.0, "focus goes back", |rt| focused(rt) == composer);
    // Hiding never kills the shell: ⌘J again shows the same screen.
    cmd(&mut rt, 'j');
    pump_until(&mut rt, 2.0, "the same session", |rt| screen(rt).contains(&want));
    assert_eq!(rt.state.terminal.manager.len(), 1);
    shutdown(&mut rt);
}

#[test]
fn cmd_j_focuses_an_open_unfocused_terminal() {
    let (mut rt, ..) = boot();
    cmd(&mut rt, 'j');
    pump_until(&mut rt, 2.0, "the grid takes the keyboard", |rt| focused(rt).as_deref() == Some("terminal-grid"));
    // The composer takes the keyboard; the pane stays open.
    click(&mut rt, "composer-input");
    assert_ne!(focused(&rt).as_deref(), Some("terminal-grid"));
    assert!(rt.state.terminal.open);
    cmd(&mut rt, 'j');
    assert!(rt.state.terminal.open, "⌘J means take me to the terminal, not close it");
    pump_until(&mut rt, 2.0, "focus moves to the grid", |rt| focused(rt).as_deref() == Some("terminal-grid"));
    // The toolbar button shows and hides it too.
    click(&mut rt, "terminal-toggle");
    assert!(!rt.state.terminal.open);
    shutdown(&mut rt);
}

#[test]
fn escape_in_the_terminal_reaches_the_shell() {
    let (mut rt, ..) = boot();
    cmd(&mut rt, 'j');
    pump_until(&mut rt, 2.0, "the grid takes the keyboard", |rt| focused(rt).as_deref() == Some("terminal-grid"));
    wait_prompt(&mut rt);
    // `od -c` echoes what it reads: Escape arrives as 033.
    run(&mut rt, "od -c");
    pump_until(&mut rt, 5.0, "od runs", |rt| matches!(rt.state.terminal.status, terminal::Status::Busy(_)));
    press(&mut rt, Key::Escape, Mods::default());
    enter(&mut rt);
    ctrl(&mut rt, "d");
    pump_until(&mut rt, 5.0, "od shows the escape byte", |rt| screen(rt).contains("033"));
    assert!(rt.state.terminal.open, "Escape did not close the pane");
    assert_eq!(focused(&rt).as_deref(), Some("terminal-grid"));
    shutdown(&mut rt);
}

#[test]
fn ctrl_chords_go_to_the_shell_and_cmd_chords_stay_looms() {
    let (mut rt, ..) = boot();
    cmd(&mut rt, 'j');
    pump_until(&mut rt, 2.0, "the grid takes the keyboard", |rt| focused(rt).as_deref() == Some("terminal-grid"));
    wait_prompt(&mut rt);

    // Ctrl+C interrupts the running job.
    run(&mut rt, "sleep 30");
    pump_until(&mut rt, 5.0, "sleep holds the terminal", |rt| rt.state.terminal.status == terminal::Status::Busy("sleep".into()));
    assert!(has(&rt, "terminal-stop"), "Stop shows only while busy");
    ctrl(&mut rt, "c");
    pump_until(&mut rt, 5.0, "Ctrl+C ends sleep", |rt| rt.state.terminal.status == terminal::Status::Idle);
    assert!(!has(&rt, "terminal-stop"));

    // ⌘K opens the palette over the terminal; Escape closes the palette, not the pane.
    cmd(&mut rt, 'k');
    assert!(rt.state.palette_open, "⌘K stays Loom's");
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.palette_open);
    assert!(rt.state.terminal.open);

    // ⌘J hides it from the grid.
    click(&mut rt, "terminal-grid");
    pump_until(&mut rt, 2.0, "grid focus", |rt| focused(rt).as_deref() == Some("terminal-grid"));
    cmd(&mut rt, 'j');
    assert!(!rt.state.terminal.open);
    shutdown(&mut rt);
}

#[test]
fn switching_threads_swaps_sessions_not_cwd() {
    let (mut rt, repo, a, b) = boot();
    rt.update(|s, _| s.open_thread = Some(s.view().unwrap().threads[0].id.clone()));
    rt.frame(1.0 / 60.0);
    cmd(&mut rt, 'j');
    pump_until(&mut rt, 2.0, "grid focus", |rt| focused(rt).as_deref() == Some("terminal-grid"));
    // The header names the thread by its title, never its id.
    let title = rt.state.view().unwrap().threads[0].title.clone();
    assert_eq!(text_under(&rt, "terminal-scope"), title);
    assert!(!text_under(&rt, "terminal-scope").contains("t-000"), "no thread id as its name");
    wait_prompt(&mut rt);
    run(&mut rt, "pwd; echo first-thread");
    let a_s = a.to_string_lossy().into_owned();
    pump_until(&mut rt, 5.0, "the first thread's folder", |rt| screen(rt).contains(&a_s) && screen(rt).contains("first-thread"));

    // The second thread: its own shell in its own folder; the first one's is untouched.
    rt.update(|s, _| s.open_thread = Some(s.view().unwrap().threads[1].id.clone()));
    pump_until(&mut rt, 2.0, "the second session", |rt| rt.state.terminal.manager.len() == 2);
    rt.update(|_, tx| tx.focus("terminal-grid", false));
    wait_prompt(&mut rt);
    assert!(!screen(&rt).contains("first-thread"), "a new screen, not the first one's");
    run(&mut rt, "pwd");
    let b_s = b.to_string_lossy().into_owned();
    pump_until(&mut rt, 5.0, "the second thread's folder", |rt| screen(rt).contains(&b_s));

    // Back to the first: its scrollback exactly as left.
    rt.update(|s, _| s.open_thread = Some(s.view().unwrap().threads[0].id.clone()));
    pump_until(&mut rt, 2.0, "the first screen again", |rt| screen(rt).contains("first-thread") && screen(rt).contains(&a_s));
    // The Coordinator's is a third, in the repository.
    rt.update(|s, _| s.open_thread = None);
    pump_until(&mut rt, 2.0, "the coordinator session", |rt| rt.state.terminal.manager.len() == 3);
    let cwd = rt.state.terminal.source().map(|s| s.cwd().to_path_buf());
    assert_eq!(cwd.as_deref(), Some(repo.as_path()));
    shutdown(&mut rt);
}

#[test]
fn the_pane_keeps_the_composer_on_screen_at_min_window() {
    let (mut rt, ..) = boot_at((900.0, 560.0));
    // Even a saved height far too tall for this window.
    rt.update(|s, _| s.terminal.height = 900.0);
    cmd(&mut rt, 'j');
    pump_until(&mut rt, 2.0, "the pane", |rt| has(rt, "terminal-card"));
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    let rect = |key: &str| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).map(|e| e.rect).unwrap_or_else(|| panic!("{key} on screen"));
    let (composer, pane) = (rect("composer-input"), rect("terminal-card"));
    assert!(composer[1] >= 0.0 && composer[1] + composer[3] <= 560.0, "composer inside the window: {composer:?}");
    assert!(composer[1] + composer[3] <= pane[1], "composer above the pane: composer {composer:?}, pane {pane:?}");
    assert!(pane[3] >= 120.0 - 0.5, "the pane keeps its minimum: {pane:?}");
    assert!(pane[1] + pane[3] <= 560.0 + 0.5, "the pane inside the window: {pane:?}");
    shutdown(&mut rt);
}

#[test]
fn the_recorded_scene_draws_its_rows_and_header() {
    no_login_shell();
    let mut rt = App::new(loom_app::spec())
        .chrome(loom_app::chrome())
        .init(|| {
            let mut s = loom_app::bridge::initial_state(loom_app::bridge::Boot { home: None, providers: None, hub: false });
            (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "terminal-open").unwrap().1)(&mut s);
            s
        })
        .headless_runtime(loom_app::SIZE, Env::new(true, 2.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "terminal-screen"));
    let text = screen(&rt);
    assert!(text.contains("test result: ok. 3 passed"), "{text}");
    assert!(text_under(&rt, "terminal-header").contains("loom/"), "the branch shows");
    // No process started for a recorded screen.
    assert!(matches!(rt.state.terminal.source(), Some(terminal::Source::Replay(_))));
}

/// Perf (brief §5 P2): frame CPU p95 ≤ 4 ms at 120×40 while `yes | head -n 200000` streams.
/// Run it optimized: `cargo test --profile bench-ui -p loom-app --test ui_terminal -- --ignored
/// --nocapture a_streaming_shell`.
#[test]
#[ignore = "perf: run with --profile bench-ui"]
fn a_streaming_shell_keeps_frames_cheap() {
    let (mut rt, ..) = boot_at((1500.0, 1100.0));
    rt.update(|s, _| s.terminal.height = 40.0 * 16.0 + 32.0 + 8.0 + 6.0 + 4.0);
    cmd(&mut rt, 'j');
    wait_prompt(&mut rt);
    pump_until(&mut rt, 5.0, "a 120-wide, 40-tall grid", |rt| rt.state.terminal.source().is_some_and(|s| s.size().1 >= 40 && s.size().0 >= 120));
    let size = rt.state.terminal.source().unwrap().size();
    run(&mut rt, "yes | head -n 200000; echo stream-$((1+1))-done");
    let mut times = Vec::new();
    let t_end = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !screen(&rt).contains("stream-2-done") && std::time::Instant::now() < t_end {
        let t0 = std::time::Instant::now();
        rt.frame(1.0 / 60.0);
        times.push(t0.elapsed().as_secs_f64() * 1000.0);
        std::thread::sleep(std::time::Duration::from_millis(4));
    }
    assert!(screen(&rt).contains("stream-2-done"), "the stream finished");
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p = |q: f64| times[((times.len() as f64 - 1.0) * q) as usize];
    eprintln!("grid {}x{}: {} frames while streaming; frame cpu p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms", size.0, size.1, times.len(), p(0.5), p(0.95), p(1.0));
    if !cfg!(debug_assertions) {
        assert!(p(0.95) <= 4.0, "frame cpu p95 {:.2} ms > 4 ms", p(0.95));
    }
    shutdown(&mut rt);
}

#[cfg(test)]
fn add_coord_message(rt: &mut Runtime<UiState>, text: &str) -> u64 {
    let mut n = 0;
    rt.update(|s, _| {
        let slug = s.current.clone().expect("current project slug");
        let v = s.views.get_mut(&slug).expect("current project view");
        n = v.conv.iter().map(|e| e.n).max().unwrap_or(0) + 1;
        v.conv.push(loom_core::model::ConvEntry {
            n,
            ts: 1_700_000_000,
            body: loom_core::model::ConvBody::Coordinator {
                text: text.into(),
                turn: 1,
                event: String::new(),
                ui: Vec::new(),
            },
        });
    });
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    n
}

#[cfg(test)]
fn find_el(rt: &Runtime<UiState>, k: &str) -> rune::ElementInfo {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some(k)).unwrap_or_else(|| panic!("missing {k}"))
}

#[test]
fn a_sh_fence_shows_run_and_copy_with_zero_cls_and_24pt_targets_while_rust_shows_copy_only() {
    let (mut rt, ..) = boot();
    let seq = add_coord_message(
        &mut rt,
        "Run these:\n\n```sh\necho hello\n```\n\n```sh\ngit push --force-with-lease origin feat\n```\n\n```rust\nfn main() {}\n```",
    );
    let run0 = format!("entry:{seq}:code-run:0");
    let copy0 = format!("entry:{seq}:code-copy:0");
    let run1 = format!("entry:{seq}:code-run:1");
    let copy1 = format!("entry:{seq}:code-copy:1");
    let run2 = format!("entry:{seq}:code-run:2");
    let copy2 = format!("entry:{seq}:code-copy:2");

    assert!(has(&rt, &run0), "safe sh fence has Run button");
    assert!(has(&rt, &copy0), "safe sh fence has Copy button");
    assert!(has(&rt, &run1), "risky sh fence has Stage button");
    assert!(has(&rt, &copy1), "risky sh fence has Copy button");
    assert!(!has(&rt, &run2), "rust fence must not have Run button");
    assert!(has(&rt, &copy2), "rust fence keeps Copy button");

    let (r0, c0, r1) = (find_el(&rt, &run0), find_el(&rt, &copy0), find_el(&rt, &run1));
    assert!(r0.rect[2] >= 24.0 - 0.5 && r0.rect[3] >= 24.0 - 0.5, "Run hit target >= 24 pt: {:?}", r0.rect);
    assert!(c0.rect[2] >= 24.0 - 0.5 && c0.rect[3] >= 24.0 - 0.5, "Copy hit target >= 24 pt: {:?}", c0.rect);
    assert_eq!(r0.label.as_deref(), Some("Run command in terminal"));
    assert_eq!(r1.label.as_deref(), Some("Stage command in terminal"));

    // Zero CLS on hover over the code-block corner action.
    let entry_key = format!("entry:{seq}");
    let before = find_el(&rt, &entry_key).rect;
    rt.pointer_move(r0.rect[0] + r0.rect[2] * 0.5, r0.rect[1] + r0.rect[3] * 0.5);
    rt.frame(1.0 / 60.0);
    let after = find_el(&rt, &entry_key).rect;
    assert!((before[2] - after[2]).abs() < 0.01 && (before[3] - after[3]).abs() < 0.01, "zero CLS on hover: before {before:?}, after {after:?}");
    shutdown(&mut rt);
}

#[test]
fn run_types_and_returns_while_stage_types_only_and_sets_header_hint() {
    let (mut rt, repo, ..) = boot();
    let scope = terminal::scope(&rt.state).unwrap();
    rt.update(|s, _| {
        terminal::install_replay(s, scope.key.clone(), terminal::Replay::new(&repo, 80, 15, b"$ "));
    });
    let seq = add_coord_message(&mut rt, "```sh\necho hello\n```\n\n```sh\ngit push --force-with-lease origin feat\n```");

    // 1. Safe one-line command: types and presses Return.
    click(&mut rt, &format!("entry:{seq}:code-run:0"));
    rt.frame(1.0 / 60.0);
    assert!(rt.state.terminal.open, "pressing Run opens the terminal pane");
    assert_eq!(rt.state.terminal.hint, None);
    let typed = match rt.state.terminal.manager.get(&scope.key) {
        Some(terminal::Source::Replay(r)) => {
            let mut g = r.typed.lock().unwrap();
            let out = String::from_utf8_lossy(&g).into_owned();
            g.clear();
            out
        }
        _ => panic!("expected Replay session"),
    };
    assert!(typed.contains("echo hello"), "typed safe command: {typed:?}");
    assert!(typed.ends_with('\r'), "safe Run ends with Return: {typed:?}");

    // 2. Risky command: stages without Return and shows Staged header hint.
    click(&mut rt, &format!("entry:{seq}:code-run:1"));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.terminal.hint, Some(terminal::Hint::Staged));
    assert!(text_under(&rt, "terminal-status").contains("Staged · review, then press Return"));
    let typed = match rt.state.terminal.manager.get(&scope.key) {
        Some(terminal::Source::Replay(r)) => String::from_utf8_lossy(&r.typed.lock().unwrap()).into_owned(),
        _ => panic!("expected Replay session"),
    };
    assert!(typed.contains("git push --force-with-lease origin feat"), "typed risky command: {typed:?}");
    assert!(!typed.ends_with('\r'), "Stage must NOT press Return: {typed:?}");
    shutdown(&mut rt);
}

#[test]
fn run_in_a_busy_shell_copies_instead_of_typing() {
    let (mut rt, repo, ..) = boot();
    let scope = terminal::scope(&rt.state).unwrap();
    rt.update(|s, _| {
        terminal::install_replay(s, scope.key.clone(), terminal::Replay::new(&repo, 80, 15, b"$ cargo test\r\n"));
        s.terminal.active_commands.insert(scope.key.clone(), loom_core::procs::ActiveCommand { pid: 42, name: "cargo".into(), listening_ports: Vec::new() });
    });
    let seq = add_coord_message(&mut rt, "```sh\necho should-not-type\n```");
    click(&mut rt, &format!("entry:{seq}:code-run:0"));
    rt.frame(1.0 / 60.0);
    let typed_len = match rt.state.terminal.manager.get(&scope.key) {
        Some(terminal::Source::Replay(r)) => r.typed.lock().unwrap().len(),
        _ => panic!("expected Replay session"),
    };
    assert_eq!(typed_len, 0, "busy shell must not receive typed bytes");
    assert_eq!(rt.state.terminal.hint, Some(terminal::Hint::BusyCopied("cargo".into())));
    assert!(text_under(&rt, "terminal-status").contains("Busy: cargo · command copied"));
    shutdown(&mut rt);
}

#[test]
fn stage_multiline_without_bracketed_paste_copies_instead_of_typing() {
    let (mut rt, repo, ..) = boot();
    let scope = terminal::scope(&rt.state).unwrap();
    // 1. Shell with bracketed paste OFF: staging a multi-line fence must NEVER write CR/LF to PTY.
    rt.update(|s, _| {
        terminal::install_replay(s, scope.key.clone(), terminal::Replay::new(&repo, 80, 15, b"$ "));
    });
    let seq = add_coord_message(&mut rt, "```sh\necho one\necho two\necho three\n```");
    click(&mut rt, &format!("entry:{seq}:code-run:0"));
    rt.frame(1.0 / 60.0);
    let typed = match rt.state.terminal.manager.get(&scope.key) {
        Some(terminal::Source::Replay(r)) => r.typed.lock().unwrap().clone(),
        _ => panic!("expected Replay session"),
    };
    assert!(typed.is_empty(), "multi-line stage without bracketed paste must write 0 bytes (never CR): {typed:?}");
    assert_eq!(rt.state.terminal.hint, Some(terminal::Hint::StagedCopied(terminal::StagedCopyReason::Multiline)));
    let status = text_under(&rt, "terminal-status");
    assert!(status.contains("bracketed paste is off"), "explains bracketed paste is off: {status}");
    assert!(!status.contains("⌘V"), "must not tell user to ⌘V into a non-bracketed shell: {status}");

    // 2. Shell with bracketed paste ON (DECSET 2004): multi-line fence is framed without trailing CR.
    rt.update(|s, _| {
        terminal::install_replay(s, scope.key.clone(), terminal::Replay::new(&repo, 80, 15, b"\x1b[?2004h$ "));
    });
    click(&mut rt, &format!("entry:{seq}:code-run:0"));
    rt.frame(1.0 / 60.0);
    let typed = match rt.state.terminal.manager.get(&scope.key) {
        Some(terminal::Source::Replay(r)) => String::from_utf8_lossy(&r.typed.lock().unwrap()).into_owned(),
        _ => panic!("expected Replay session"),
    };
    assert!(typed.contains("\x1b[200~echo one\necho two\necho three\x1b[201~"), "framed bracketed paste: {typed:?}");
    assert!(!typed.ends_with('\r'), "staged multi-line paste must NOT end with Return: {typed:?}");
    assert_eq!(rt.state.terminal.hint, Some(terminal::Hint::Staged));
    shutdown(&mut rt);
}

#[test]
fn an_inline_command_opens_the_run_menu_and_a_path_still_wins() {
    let (mut rt, repo, ..) = boot();
    let scope = terminal::scope(&rt.state).unwrap();
    let slug = rt.state.current.clone().unwrap();
    let home = repo.parent().unwrap().to_path_buf();
    let proj_dir = home.join("projects").join(&slug);
    std::fs::create_dir_all(&proj_dir).unwrap();
    std::fs::write(proj_dir.join("notes.txt"), "hello").unwrap();

    rt.update(|s, _| {
        s.home = home.clone();
        terminal::install_replay(s, scope.key.clone(), terminal::Replay::new(&repo, 80, 15, b"$ "));
    });
    let _ = add_coord_message(
        &mut rt,
        "Check `notes.txt`, run `echo inline-ok`, stage `git push --force-with-lease origin feat`, or ignore [git status](loom-run:echo%20spoofed).",
    );

    // Path link wins over runnable when the inline span names an existing file.
    let expected_path = proj_dir.join("notes.txt").to_string_lossy().into_owned();
    assert!(rt.find(&expected_path).is_some(), "existing file rendered as path link: {expected_path}");
    assert!(rt.find(&loom_app::prose::run_url("notes.txt")).is_none(), "existing file must not become loom-run:");

    // Hand-written loom-run: markdown links lack the per-process token and must be ignored.
    if let Some((fx, fy)) = rt.find("loom-run:echo%20spoofed") {
        rt.pointer_move(fx, fy);
        rt.pointer_down(fx, fy);
        rt.pointer_up(fx, fy);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.terminal.prose_menu.is_none(), "forged hand-written loom-run: link must NOT open the run menu");
        assert!(!has(&rt, "prose-run-exec") && !has(&rt, "prose-run-stage"));
    }

    // Safe inline command renders as an authenticated loom-run: link; clicking it opens the 3-item menu.
    let safe_url = loom_app::prose::run_url("echo inline-ok");
    let (x, y) = rt.find(&safe_url).expect("inline command rendered as authenticated loom-run: link");
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "prose-run-exec"), "inline menu offers Run in terminal");
    assert!(text_under(&rt, "prose-run-exec").contains("echo inline-ok"), "menu shows exact command");
    assert!(has(&rt, "prose-run-stage"), "inline menu offers Paste into terminal");
    assert!(has(&rt, "prose-run-copy"), "inline menu offers Copy");

    click(&mut rt, "prose-run-exec");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.terminal.prose_menu.is_none(), "menu closes after selection");
    let typed = match rt.state.terminal.manager.get(&scope.key) {
        Some(terminal::Source::Replay(r)) => String::from_utf8_lossy(&r.typed.lock().unwrap()).into_owned(),
        _ => panic!("expected Replay session"),
    };
    assert!(typed.contains("echo inline-ok") && typed.ends_with('\r'), "inline Run typed + Return: {typed:?}");

    // Risky inline command: right-click opens Stage-only menu (no immediate Run item).
    let risky_url = loom_app::prose::run_url("git push --force-with-lease origin feat");
    let (rx, ry) = rt.find(&risky_url).expect("risky inline command link");
    rt.pointer_move(rx, ry);
    rt.secondary_down(rx, ry);
    rt.secondary_up(rx, ry);
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "prose-run-exec"), "risky inline menu must not offer immediate Run");
    assert!(has(&rt, "prose-run-stage"), "risky inline menu offers Stage in terminal");
    assert!(has(&rt, "prose-run-copy"), "risky inline menu offers Copy");
    shutdown(&mut rt);
}

#[test]
fn stage_control_chars_without_bracketed_paste_refuses_to_type() {
    let (mut rt, repo, ..) = boot();
    let scope = terminal::scope(&rt.state).unwrap();

    // 1. runnable() rejects C0 control characters (Ctrl+O 0x0F, ESC 0x1B) and DEL (0x7F).
    for bad in ["echo hi\x0f", "echo hi\x1b[A", "echo hi\x7f"] {
        assert!(loom_core::runnable::runnable(bad, loom_core::runnable::Source::Inline, Some(&repo)).is_none(), "inline must reject control char: {bad:?}");
        assert!(loom_core::runnable::runnable(bad, loom_core::runnable::Source::Fence("sh"), Some(&repo)).is_none(), "fence must reject control char: {bad:?}");
    }

    // 2. Even if a RunSpec carrying 0x0F or ESC reaches terminal::run directly in a non-bracketed
    //    shell, staging refuses to write any bytes to the PTY and copies instead.
    rt.update(|s, _| {
        terminal::install_replay(s, scope.key.clone(), terminal::Replay::new(&repo, 80, 15, b"$ "));
    });
    for bad in ["echo hi\x0f", "echo hi\x1bfoo"] {
        let spec = loom_core::runnable::RunSpec { text: bad.into(), stage: true, reason: "test".into() };
        rt.update(|s, tx| {
            terminal::run(s, &spec, true, tx);
        });
        rt.frame(1.0 / 60.0);
        let typed = match rt.state.terminal.manager.get(&scope.key) {
            Some(terminal::Source::Replay(r)) => r.typed.lock().unwrap().clone(),
            _ => panic!("expected Replay session"),
        };
        assert!(typed.is_empty(), "staged control char {bad:?} must write 0 bytes to non-bracketed PTY, got {typed:?}");
        assert_eq!(rt.state.terminal.hint, Some(terminal::Hint::StagedCopied(terminal::StagedCopyReason::ControlChars)));
        let status = text_under(&rt, "terminal-status");
        assert!(status.contains("control characters"), "explains control characters: {status}");
        assert!(!status.contains("⌘V"), "must not tell user to ⌘V control chars: {status}");
    }
    shutdown(&mut rt);
}

#[test]
fn review_run_merge_command_stages_and_disables_when_merged_on_github() {
    no_login_shell();
    // 1. Open Review scene with a merge command: Run merge command stages without Return.
    let mut rt = App::new(loom_app::spec())
        .chrome(loom_app::chrome())
        .init(|| {
            let mut s = loom_app::bridge::initial_state(loom_app::bridge::Boot { home: None, providers: None, hub: false });
            (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "review").unwrap().1)(&mut s);
            s
        })
        .headless_runtime(loom_app::SIZE, Env::new(true, 2.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let scope = terminal::scope(&rt.state).expect("review scope");
    rt.update(|s, _| {
        s.review.as_mut().unwrap().merge_cmd = "git checkout main && git merge --no-ff loom/t-1".into();
        terminal::install_replay(s, scope.key.clone(), terminal::Replay::new(&scope.cwd, 80, 15, b"\x1b[?2004h$ "));
    });
    rt.frame(1.0 / 60.0);
    click(&mut rt, "review-menu");
    pump_until(&mut rt, 2.0, "review overflow menu", |rt| has(rt, "review-run-merge"));
    click(&mut rt, "review-run-merge");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.terminal.open, "Run merge command opens terminal");
    assert_eq!(rt.state.terminal.hint, Some(terminal::Hint::Staged), "Run merge command always stages");
    let typed = match rt.state.terminal.manager.get(&scope.key) {
        Some(terminal::Source::Replay(r)) => String::from_utf8_lossy(&r.typed.lock().unwrap()).into_owned(),
        _ => panic!("expected Replay session"),
    };
    assert!(typed.contains("git merge --no-ff loom/t-1") && !typed.ends_with('\r'), "staged merge cmd without Return: {typed:?}");

    // 2. When PR is already merged on GitHub, review-run-merge is disabled with explanation.
    let mut rt2 = App::new(loom_app::spec())
        .chrome(loom_app::chrome())
        .init(|| {
            let mut s = loom_app::bridge::initial_state(loom_app::bridge::Boot { home: None, providers: None, hub: false });
            (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "review-pr-merged").unwrap().1)(&mut s);
            s
        })
        .headless_runtime(loom_app::SIZE, Env::new(true, 2.0));
    rt2.frame(0.0);
    rt2.frame(1.0 / 60.0);
    click(&mut rt2, "review-menu");
    pump_until(&mut rt2, 2.0, "merged review menu", |rt| has(rt, "review-run-merge"));
    let item = find_el(&rt2, "review-run-merge");
    assert!(!item.focusable, "review-run-merge must be disabled when PR is already merged on GitHub");
    assert!(item.help.as_deref().unwrap_or("").contains("already merged on GitHub"));
}

#[test]
fn multi_repo_coordinator_cwd_menu_switches_repo_sessions() {
    let (mut rt, repo, ..) = boot();
    let repo2 = repo.parent().unwrap().join("repo-two");
    std::fs::create_dir_all(&repo2).unwrap();
    let slug = rt.state.current.clone().unwrap();
    rt.update(|s, _| {
        let first_repo = {
            let p = s.projects.iter_mut().find(|p| p.slug == slug).unwrap();
            p.repos.push(loom_core::model::Repo {
                name: "repo-two".into(),
                path: repo2.to_string_lossy().into_owned(),
                base: "main".into(),
                use_worktree: true,
                setup_cmd: String::new(),
                teardown_cmd: String::new(),
            });
            p.repos[0].name.clone()
        };
        terminal::install_replay(s, loom_term::ScopeKey::coord(&slug, &first_repo), terminal::Replay::new(&repo, 80, 15, b"$ repo1\r\n"));
        terminal::install_replay(s, loom_term::ScopeKey::coord(&slug, "repo-two"), terminal::Replay::new(&repo2, 80, 15, b"$ repo2\r\n"));
        s.terminal.open = true;
    });
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    click(&mut rt, "terminal-cwd");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "terminal-cwd-repo:repo-two"), "multi-repo cwd menu lists second repo");
    click(&mut rt, "terminal-cwd-repo:repo-two");
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.terminal.coord_repo.get(&slug).map(String::as_str), Some("repo-two"));
    assert_eq!(terminal::scope(&rt.state).unwrap().cwd, repo2);
    shutdown(&mut rt);
}

#[test]
fn hover_prespawn_then_click_waits_for_live_shell_readiness() {
    let (mut rt, ..) = boot();
    let scope = terminal::scope(&rt.state).unwrap();
    // Enable live pre-spawn on hover (fixtures normally skip pre-spawn for pure snapshots).
    rt.update(|s, _| s.harness.fixture = false);
    let seq = add_coord_message(&mut rt, "```sh\necho prespawn-ready-ok\n```");
    let run_key = format!("entry:{seq}:code-run:0");
    let btn = find_el(&rt, &run_key);
    let (x, y) = (btn.rect[0] + btn.rect[2] * 0.5, btn.rect[1] + btn.rect[3] * 0.5);

    // 1. Hover pre-spawns the live /bin/sh session before the click lands.
    assert!(!rt.state.terminal.manager.contains(&scope.key));
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.terminal.manager.contains(&scope.key), "hover pre-spawned the live session");

    // 2. Immediate click on the just-spawned session must still queue pending_run until ready.
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.terminal.pending_run.is_some(), "just-spawned pre-spawned shell must wait in pending_run until ready");

    // 3. Once the live shell settles, poll() delivers the command and it executes cleanly.
    pump_until(&mut rt, 5.0, "pending command delivered and executed", |rt| {
        rt.state.terminal.pending_run.is_none() && screen(rt).contains("prespawn-ready-ok")
    });
    shutdown(&mut rt);
}

#[test]
fn cmd_d_splits_right_and_cmd_shift_d_splits_down_without_opening_review() {
    let (mut rt, ..) = boot();
    // Open a thread with a branch so Shift+Cmd+D would open Review if leaked outside the terminal.
    rt.update(|s, _| s.open_thread = Some(s.view().unwrap().threads[0].id.clone()));
    rt.frame(1.0 / 60.0);

    cmd(&mut rt, 'j');
    pump_until(&mut rt, 2.0, "primary pane focused", |rt| focused(rt).as_deref() == Some("terminal-grid"));
    wait_prompt(&mut rt);

    // Cmd+D splits vertically to the right (side-by-side) and focuses pane 1.
    cmd(&mut rt, 'd');
    pump_until(&mut rt, 2.0, "pane 1 created and focused", |rt| {
        has(rt, "terminal-grid:1") && focused(rt).as_deref() == Some("terminal-grid:1")
    });
    assert_eq!(terminal::pane_count(&rt.state), 2);
    let r0 = find_el(&rt, "terminal-grid").rect;
    let r1 = find_el(&rt, "terminal-grid:1").rect;
    assert!(r1[0] > r0[0] + r0[2] * 0.5, "Cmd+D places new pane to the right: r0={r0:?} r1={r1:?}");
    assert!((r1[1] - r0[1]).abs() < 4.0, "Cmd+D keeps panes side-by-side: r0={r0:?} r1={r1:?}");

    // Cmd+Shift+D splits pane 1 horizontally below (stacked) and must NOT open Review.
    press(&mut rt, Key::Command('d'), Mods { cmd: true, shift: true, ..Mods::default() });
    pump_until(&mut rt, 2.0, "pane 2 created and focused", |rt| {
        has(rt, "terminal-grid:2") && focused(rt).as_deref() == Some("terminal-grid:2")
    });
    assert_eq!(rt.state.screen, loom_app::state::Screen::Main, "Cmd+Shift+D in terminal must not open Review");
    assert_eq!(terminal::pane_count(&rt.state), 3);
    let r1b = find_el(&rt, "terminal-grid:1").rect;
    let r2 = find_el(&rt, "terminal-grid:2").rect;
    assert!(r2[1] > r1b[1] + r1b[3] * 0.5, "Cmd+Shift+D places new pane below: r1={r1b:?} r2={r2:?}");
    assert!((r2[0] - r1b[0]).abs() < 4.0, "Cmd+Shift+D stacks panes vertically: r1={r1b:?} r2={r2:?}");

    // Each split pane runs its own independent shell.
    wait_prompt(&mut rt);
    run(&mut rt, "echo pane-two-only");
    pump_until(&mut rt, 5.0, "pane 2 output", |rt| screen(rt).contains("pane-two-only"));
    // Pane 0's screen does not contain pane 2's output.
    let base = terminal::scope(&rt.state).unwrap().key;
    let p0_text = rt.state.terminal.screen_for(&base).map(terminal::Screen::text).unwrap_or_default();
    assert!(!p0_text.contains("pane-two-only"), "split panes have independent shells");
    shutdown(&mut rt);
}

#[test]
fn cmd_shift_d_outside_terminal_still_opens_review() {
    let (mut rt, ..) = boot();
    rt.update(|s, _| s.open_thread = Some(s.view().unwrap().threads[0].id.clone()));
    rt.frame(1.0 / 60.0);
    // Open terminal, then move focus back to the thread composer.
    cmd(&mut rt, 'j');
    pump_until(&mut rt, 2.0, "terminal focused", |rt| focused(rt).as_deref() == Some("terminal-grid"));
    click(&mut rt, "thread-composer-input");
    pump_until(&mut rt, 2.0, "composer focused", |rt| focused(rt).as_deref() != Some("terminal-grid"));

    // Cmd+Shift+D outside the terminal must still open Review, not split the terminal.
    press(&mut rt, Key::Command('d'), Mods { cmd: true, shift: true, ..Mods::default() });
    assert_eq!(rt.state.screen, loom_app::state::Screen::Review, "Cmd+Shift+D outside terminal opens Review");
    assert_eq!(terminal::pane_count(&rt.state), 1, "terminal must remain unsplit");
    shutdown(&mut rt);
}

#[test]
fn split_panes_navigate_with_option_cmd_arrows_and_close_with_cmd_w() {
    let (mut rt, ..) = boot();
    cmd(&mut rt, 'j');
    pump_until(&mut rt, 2.0, "pane 0 focused", |rt| focused(rt).as_deref() == Some("terminal-grid"));
    cmd(&mut rt, 'd');
    pump_until(&mut rt, 2.0, "pane 1 focused", |rt| focused(rt).as_deref() == Some("terminal-grid:1"));

    // Option+Cmd+Left moves focus from pane 1 back to pane 0.
    press(&mut rt, Key::Left, Mods { cmd: true, alt: true, ..Mods::default() });
    pump_until(&mut rt, 2.0, "focus moved left to pane 0", |rt| focused(rt).as_deref() == Some("terminal-grid"));
    assert_eq!(terminal::active_pane_id(&rt.state), Some(0));

    // Option+Cmd+Right moves focus back to pane 1.
    press(&mut rt, Key::Right, Mods { cmd: true, alt: true, ..Mods::default() });
    pump_until(&mut rt, 2.0, "focus moved right to pane 1", |rt| focused(rt).as_deref() == Some("terminal-grid:1"));
    assert_eq!(terminal::active_pane_id(&rt.state), Some(1));

    // Cmd+W closes pane 1 and returns focus cleanly to pane 0.
    cmd(&mut rt, 'w');
    pump_until(&mut rt, 2.0, "pane 1 closed and pane 0 focused", |rt| {
        !has(rt, "terminal-grid:1") && focused(rt).as_deref() == Some("terminal-grid")
    });
    assert_eq!(terminal::pane_count(&rt.state), 1);
    assert_eq!(rt.state.terminal.manager.len(), 1);
    shutdown(&mut rt);
}

#[test]
fn closing_busy_split_pane_asks_before_stopping_job() {
    let (mut rt, ..) = boot();
    cmd(&mut rt, 'j');
    pump_until(&mut rt, 2.0, "pane 0 focused", |rt| focused(rt).as_deref() == Some("terminal-grid"));
    cmd(&mut rt, 'd');
    pump_until(&mut rt, 2.0, "pane 1 focused", |rt| focused(rt).as_deref() == Some("terminal-grid:1"));

    // Run a real foreground job in pane 1 so busy detection works end-to-end without races.
    wait_prompt(&mut rt);
    run(&mut rt, "sleep 30");
    pump_until(&mut rt, 5.0, "sleep holds split pane 1", |rt| rt.state.terminal.status == terminal::Status::Busy("sleep".into()));
    assert_eq!(terminal::busy_sessions(&rt.state).len(), 1, "busy split pane is reported for quit confirm");

    // Cmd+W on a busy split pane opens confirmation dialog instead of silently closing.
    cmd(&mut rt, 'w');
    assert!(has(&rt, "confirm-close-terminal-pane"), "busy split pane asks before closing");
    assert_eq!(terminal::pane_count(&rt.state), 2, "pane stays open until confirmed");

    // Confirming closes the pane and moves focus to pane 0.
    click(&mut rt, "confirm-close-terminal-pane");
    pump_until(&mut rt, 2.0, "pane closed after confirm", |rt| {
        !has(rt, "terminal-grid:1") && terminal::pane_count(&rt.state) == 1
    });
    shutdown(&mut rt);
}

#[test]
fn split_layouts_stay_isolated_per_view_scope() {
    let (mut rt, ..) = boot();
    let t0 = rt.state.view().unwrap().threads[0].id.clone();
    let t1 = rt.state.view().unwrap().threads[1].id.clone();
    rt.update(move |s, _| s.open_thread = Some(t0));
    rt.frame(1.0 / 60.0);

    cmd(&mut rt, 'j');
    pump_until(&mut rt, 2.0, "thread 0 terminal", |rt| focused(rt).as_deref() == Some("terminal-grid"));
    cmd(&mut rt, 'd');
    pump_until(&mut rt, 2.0, "thread 0 split", |rt| terminal::pane_count(&rt.state) == 2);

    // Switching to thread 1 shows its own unsplit terminal.
    rt.update(move |s, _| s.open_thread = Some(t1));
    rt.frame(1.0 / 60.0);
    assert_eq!(terminal::pane_count(&rt.state), 1, "thread 1 has its own unsplit layout");
    assert!(!has(&rt, "terminal-grid:1"));

    // Switching back to thread 0 restores its 2-pane split layout.
    let t0_again = rt.state.view().unwrap().threads[0].id.clone();
    rt.update(move |s, _| s.open_thread = Some(t0_again));
    rt.frame(1.0 / 60.0);
    assert_eq!(terminal::pane_count(&rt.state), 2, "thread 0 split layout preserved");
    assert!(has(&rt, "terminal-grid:1"));
    shutdown(&mut rt);
}

/// F-11 & F-25: pointer-down anywhere inside `terminal-card` (including its header) focuses
/// `terminal::PANE_KEY` so `Cmd+D` / `Shift+Cmd+D` split instead of hijacking into Review;
/// cursor focus (`focus_within`) clears immediately when focus leaves `PANE_KEY`; and hovering
/// the top resize gap reveals the 32×3 pt grab handle pill.
#[test]
fn pointer_down_in_terminal_card_focuses_pane_and_hover_reveals_resize_pill() {
    let (mut rt, ..) = boot();
    rt.update(|s, _| s.open_thread = Some(s.view().unwrap().threads[0].id.clone()));
    rt.frame(1.0 / 60.0);
    cmd(&mut rt, 'j');
    pump_until(&mut rt, 2.0, "terminal focused", |rt| rt.state.terminal.focus.within && focused(rt).as_deref() == Some("terminal-grid"));

    // Move focus out to the thread composer: focus_within and focused must both clear immediately.
    click(&mut rt, "thread-composer-input");
    pump_until(&mut rt, 2.0, "focus left terminal", |rt| !rt.state.terminal.focus.within && !rt.state.terminal.focus.grid);

    // Pointer-down on the terminal header (inside terminal-card, outside terminal-grid) focuses PANE_KEY.
    let hdr = find_el(&rt, "terminal-scope").rect;
    let (hx, hy) = (hdr[0] + hdr[2] * 0.5, hdr[1] + hdr[3] * 0.5);
    rt.pointer_move(hx, hy);
    rt.pointer_down(hx, hy);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(hx, hy);
    pump_until(&mut rt, 2.0, "header press focused terminal-grid", |rt| {
        rt.state.terminal.focus.within && rt.state.terminal.focus.grid && focused(rt).as_deref() == Some("terminal-grid")
    });

    // Shift+Cmd+D now splits horizontally below instead of hijacking into Review.
    press(&mut rt, Key::Command('d'), Mods { cmd: true, shift: true, ..Mods::default() });
    pump_until(&mut rt, 2.0, "split down succeeded", |rt| terminal::pane_count(&rt.state) == 2);
    assert_eq!(rt.state.screen, loom_app::state::Screen::Main, "Shift+Cmd+D split terminal instead of opening Review");

    // F-25: hovering the top resize divider gap reveals the 32×3 pt grab pill; leaving hides it.
    let pill = find_el(&rt, "terminal-resize-pill");
    assert!((pill.rect[2] - 32.0).abs() < 0.5 && (pill.rect[3] - 3.0).abs() < 0.5, "pill size: {:?}", pill.rect);
    assert!(!rt.state.terminal.chrome.resize_hovered);
    let handle = find_el(&rt, "centre-split-handle").rect;
    rt.pointer_move(handle[0] + handle[2] * 0.5, handle[1] + handle[3] * 0.5);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.terminal.chrome.resize_hovered, "hovering top resize divider lights grab pill");
    rt.pointer_move(handle[0] + handle[2] * 0.5, handle[1] + 80.0);
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.terminal.chrome.resize_hovered, "leaving top resize divider hides grab pill");
    shutdown(&mut rt);
}

#[cfg(test)]
/// Safeguard #4: every macOS menu bar `key_equivalent` in `menu_items()` is unique (`⇧⌘D` belongs
/// exclusively to `Thread > Review Changes`, never duplicated on `View > Split Down`), and under
/// Rune's `keys_first` / `KeyFallback::Menu` fallback path, `⌘D` and `⇧⌘D` outside the terminal
/// never open or split the terminal while still splitting inside the terminal.
fn on_key_with_menu_fallback(s: &mut UiState, ev: &KeyEvent, tx: &mut rune::Tx) -> bool {
    let base_on_key = loom_app::spec().on_key.expect("loom on_key");
    if base_on_key(s, ev, tx) {
        return true;
    }
    if tx.key_fallback() == Some(rune::KeyFallback::Menu) && ev.is_command('d') && !ev.mods.alt {
        let id = if ev.mods.shift { "thread-review-changes" } else { "view-terminal-split-right" };
        if let Some(item) = loom_app::menu_items().into_iter().find(|i| i.item_id() == id) {
            item.invoke(s, tx);
        }
        return true;
    }
    false
}

#[cfg(test)]
fn boot_menu_fallback_runtime() -> Runtime<UiState> {
    no_login_shell();
    let root = std::fs::canonicalize(temp_dir("menu-fallback")).expect("canonicalize temp_dir");
    let (repo, wt) = (root.join("repo"), root.join("wt-a"));
    for d in [&repo, &wt] { std::fs::create_dir_all(d).expect("create dir"); }
    let mut spec = loom_app::spec();
    spec.on_key = Some(on_key_with_menu_fallback);
    let mut rt = App::new(spec)
        .chrome(loom_app::chrome())
        .init(move || {
            let mut s = loom_app::bridge::initial_state(loom_app::bridge::Boot { home: None, providers: None, hub: false });
            (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "conversation").expect("conversation scene").1)(&mut s);
            s.projects[0].repos.truncate(1);
            s.projects[0].repos[0].path = repo.to_string_lossy().into_owned();
            s.view_mut().expect("project view").threads[0].cwd = wt.to_string_lossy().into_owned();
            s
        })
        .headless_runtime(loom_app::SIZE, Env::new(false, 2.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn send_cmd_d(rt: &mut Runtime<UiState>, shift: bool) {
    let mods = Mods { cmd: true, shift, ..Mods::default() };
    rt.physical_key_input_with_fallback(
        rune::PhysicalInput::Key { key: rune::PhysicalKeyCode::KeyD, mods, pressed: true, repeat: false, text: None, consumed_mods: Mods::default() },
        KeyEvent { key: Key::Command('d'), mods },
        Some('d'),
        rune::KeyFallback::Menu,
    );
    rt.frame(1.0 / 60.0);
}

#[test]
fn menu_key_equivalents_are_unique_and_cmd_d_fallbacks_never_split_outside_terminal() {
    let items = loom_app::menu_items();
    let mut seen: Vec<(String, rune::Shortcut)> = Vec::new();
    for item in &items {
        if let Some(sc) = item.key_equivalent_shortcut() {
            assert!(item.is_keys_first(), "shortcut item {} must use keys_first()", item.item_id());
            if let Some((prev, _)) = seen.iter().find(|(_, s)| s == sc) {
                panic!("duplicate menu key_equivalent {sc:?} on both {prev} and {}", item.item_id());
            }
            seen.push((item.item_id().to_owned(), sc.clone()));
        }
    }
    let find_item = |id: &str| items.iter().find(|i| i.item_id() == id).unwrap_or_else(|| panic!("missing {id}"));
    assert_eq!(find_item("view-terminal-split-right").key_equivalent_shortcut(), Some(&"cmd+d".parse().unwrap()));
    assert_eq!(find_item("view-terminal-split-down").key_equivalent_shortcut(), None);
    assert_eq!(find_item("thread-review-changes").key_equivalent_shortcut(), Some(&"cmd+shift+d".parse().unwrap()));

    let mut rt = boot_menu_fallback_runtime();

    click(&mut rt, "composer-input");
    send_cmd_d(&mut rt, false);
    assert!(!rt.state.terminal.open && terminal::pane_count(&rt.state) == 1);

    rt.update(|s, _| {
        if let Some(v) = s.view_mut() {
            for t in &mut v.threads { t.state = loom_core::model::ThreadState::Idle { why: String::new() }; }
        }
    });
    rt.frame(1.0 / 60.0);
    send_cmd_d(&mut rt, true);
    assert!(!rt.state.terminal.open && rt.state.screen == loom_app::state::Screen::Main && terminal::pane_count(&rt.state) == 1);

    let tid = rt.state.view().unwrap().threads[0].id.clone();
    rt.update(move |s, _| s.open_thread = Some(tid));
    rt.frame(1.0 / 60.0);
    cmd(&mut rt, 'j');
    pump_until(&mut rt, 2.0, "terminal focused", |rt| focused(rt).as_deref() == Some("terminal-grid"));
    click(&mut rt, "thread-composer-input");
    pump_until(&mut rt, 2.0, "composer focused", |rt| !rt.state.terminal.focus.within);
    send_cmd_d(&mut rt, false);
    assert_eq!(terminal::pane_count(&rt.state), 1);
    send_cmd_d(&mut rt, true);
    assert_eq!(rt.state.screen, loom_app::state::Screen::Review);
    assert_eq!(terminal::pane_count(&rt.state), 1);

    send_cmd_d(&mut rt, false);
    send_cmd_d(&mut rt, true);
    assert_eq!(rt.state.screen, loom_app::state::Screen::Review);
    assert_eq!(terminal::pane_count(&rt.state), 1);

    rt.update(|s, _| s.screen = loom_app::state::Screen::Main);
    rt.frame(1.0 / 60.0);
    click(&mut rt, "terminal-grid");
    pump_until(&mut rt, 2.0, "terminal focused", |rt| rt.state.terminal.focus.within);
    send_cmd_d(&mut rt, false);
    pump_until(&mut rt, 2.0, "⌘D splits right inside terminal", |rt| terminal::pane_count(&rt.state) == 2);
    send_cmd_d(&mut rt, true);
    pump_until(&mut rt, 2.0, "⇧⌘D splits down inside terminal", |rt| terminal::pane_count(&rt.state) == 3);
    assert_eq!(rt.state.screen, loom_app::state::Screen::Main);
    shutdown(&mut rt);
}

#[cfg(test)]
/// The recorded `terminal-open` scene, and what has been typed into its (process-less) session.
fn recorded() -> Runtime<UiState> {
    no_login_shell();
    let mut rt = App::new(loom_app::spec())
        .chrome(loom_app::chrome())
        .init(|| {
            let mut s = loom_app::bridge::initial_state(loom_app::bridge::Boot { home: None, providers: None, hub: false });
            (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "terminal-open").expect("terminal-open scene").1)(&mut s);
            s
        })
        .headless_runtime(loom_app::SIZE, Env::new(true, 2.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

#[cfg(test)]
fn replay(rt: &Runtime<UiState>) -> &terminal::Replay {
    match rt.state.terminal.source() {
        Some(terminal::Source::Replay(r)) => r,
        _ => panic!("a recorded screen is shown"),
    }
}

fn typed(rt: &Runtime<UiState>) -> String {
    String::from_utf8_lossy(&replay(rt).typed.lock().unwrap_or_else(|e| e.into_inner())).into_owned()
}

/// The window point at the middle of grid cell (`col`, `row`).
fn cell_point(rt: &Runtime<UiState>, col: u16, row: u16) -> (f32, f32) {
    let g = find_el(rt, "terminal-grid").rect;
    let (cw, ch) = rt.state.terminal.cell;
    (g[0] + loom_app::theme::TERM_PAD_X + (col as f32 + 0.5) * cw, g[1] + loom_app::theme::TERM_PAD_TOP + (row as f32 + 0.5) * ch)
}

#[test]
fn a_program_that_asked_for_the_mouse_gets_press_drag_release_and_wheel() {
    let mut rt = recorded();
    let (x, y) = cell_point(&rt, 3, 1);
    let (x2, y2) = cell_point(&rt, 6, 2);

    // No mouse mode: the pointer selects locally and the shell hears nothing.
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_move(x2, y2);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(x2, y2);
    rt.frame(1.0 / 60.0);
    assert_eq!(typed(&rt), "", "no mouse mode: nothing is reported");

    // Click reporting with SGR coordinates: press and release at the cell, 1-based.
    replay(&rt).feed(b"\x1b[?1000h\x1b[?1006h");
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(typed(&rt), "\x1b[<0;4;2M\x1b[<0;4;2m");
    assert!(rt.state.terminal.screen().is_some_and(|s| s.selection.is_none()), "a reported click selects nothing");

    // Mode 1000 does not report a drag; mode 1002 reports each new cell as it moves, then the release.
    let before = typed(&rt);
    rt.pointer_down(x, y);
    rt.pointer_move(x2, y2);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(x2, y2);
    rt.frame(1.0 / 60.0);
    assert_eq!(typed(&rt)[before.len()..], *"\x1b[<0;4;2M\x1b[<0;7;3m", "click mode: press and release only");
    replay(&rt).feed(b"\x1b[?1002h");
    let before = typed(&rt);
    rt.pointer_down(x, y);
    rt.pointer_move(x2, y2);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(x2, y2);
    rt.frame(1.0 / 60.0);
    assert_eq!(typed(&rt)[before.len()..], *"\x1b[<0;4;2M\x1b[<32;7;3M\x1b[<0;7;3m", "drag mode adds the move");

    // The wheel is a report too, one for each line of travel (64 up, 65 down).
    let before = typed(&rt);
    let ch = rt.state.terminal.cell.1;
    rt.set_wheel_glide(false);
    rt.pointer_move(x, y);
    rt.wheel_event(rune::WheelEvent::new(0.0, 2.0 * ch + 0.5).at(x, y));
    for _ in 0..5 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(typed(&rt)[before.len()..], *"\x1b[<64;4;2M\x1b[<64;4;2M");

    // Motion with no button reaches only a program that asked for all of it (1003), once per cell.
    let before = typed(&rt);
    rt.pointer_move(x2, y2);
    rt.frame(1.0 / 60.0);
    assert_eq!(typed(&rt).len(), before.len(), "drag mode ignores a bare move");
    replay(&rt).feed(b"\x1b[?1003h");
    rt.pointer_move(x, y);
    rt.pointer_move(x + 1.0, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(typed(&rt)[before.len()..], *"\x1b[<35;4;2M", "one report for the cell, none for a move inside it");

    // The program turns the mouse off: the pointer is local again.
    replay(&rt).feed(b"\x1b[?1000l\x1b[?1002l\x1b[?1003l");
    let before = typed(&rt);
    rt.pointer_down(x, y);
    rt.pointer_move(x2, y2);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(x2, y2);
    assert_eq!(typed(&rt).len(), before.len());
}

#[test]
fn shift_keeps_the_pointer_local_while_a_program_has_the_mouse() {
    let mut rt = recorded();
    replay(&rt).feed(b"\x1b[?1000h\x1b[?1006h");
    let (x, y) = cell_point(&rt, 1, 1);
    let (x2, y2) = cell_point(&rt, 5, 1);
    rt.physical_input(rune::PhysicalInput::Modifiers(Mods { shift: true, ..Mods::default() }));
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_move(x2, y2);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(x2, y2);
    rt.frame(1.0 / 60.0);
    assert_eq!(typed(&rt), "", "⇧-drag is the local selection override");
    assert!(rt.state.terminal.screen().is_some_and(|s| s.selection.is_some()), "it selects");
}

#[test]
fn option_is_meta_in_the_focused_grid_and_command_chords_stay_looms() {
    let mut rt = recorded();
    click(&mut rt, "terminal-grid");
    pump_until(&mut rt, 2.0, "the grid takes the keyboard", |rt| focused(rt).as_deref() == Some("terminal-grid"));
    let alt = Mods { alt: true, ..Mods::default() };
    for (key, want) in [(Key::Text("f".into()), "\x1bf"), (Key::Text(".".into()), "\x1b."), (Key::Left, "\x1bb"), (Key::Right, "\x1bf"), (Key::Backspace, "\x1b\x7f"), (Key::Enter, "\x1b\r")] {
        let before = typed(&rt).len();
        press(&mut rt, key.clone(), alt);
        assert_eq!(typed(&rt)[before..], *want, "⌥ {key:?}");
    }
    // ⌥⌘ and ⌘ chords are Loom's: nothing reaches the shell.
    let before = typed(&rt);
    press(&mut rt, Key::Command('c'), Mods { cmd: true, ..Mods::default() });
    press(&mut rt, Key::Left, Mods { cmd: true, alt: true, ..Mods::default() });
    assert_eq!(typed(&rt), before);
}

#[test]
fn a_program_asking_for_the_colours_hears_the_themes_own_palette() {
    let (mut rt, ..) = boot();
    cmd(&mut rt, 'j');
    pump_until(&mut rt, 2.0, "the grid takes the keyboard", |rt| focused(rt).as_deref() == Some("terminal-grid"));
    wait_prompt(&mut rt);
    let dark = rt.state.terminal.dark.get().expect("the view said which theme it drew");
    let p = loom_app::theme::terminal_palette(&loom_app::theme::kit(dark));
    let hex = |c| {
        let [r, g, b] = loom_app::theme::to_srgb8(c);
        format!("rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}")
    };
    // The reply is typed into the PTY, so the tty echoes it as `^[]11;rgb:…^G`.
    run(&mut rt, "sh -c \"printf '\\033]11;?\\007\\033]10;?\\007\\033]4;1;?\\007'; sleep 2\"");
    let (bg, fg, red) = (hex(p.bg), hex(p.fg), hex(p.ansi[1]));
    pump_until(&mut rt, 5.0, "the three answers", |rt| {
        let t = screen(rt);
        t.contains(&format!("]11;{bg}")) && t.contains(&format!("]10;{fg}")) && t.contains(&format!("]4;1;{red}"))
    });
    shutdown(&mut rt);
}

fn cycle_option_meta(rt: &mut Runtime<UiState>, expect_label: &str, expect_mode: loom_core::model::TerminalOptionAsAlt) {
    click(rt, "terminal-menu");
    pump_until(rt, 2.0, "terminal menu open", |rt| has(rt, "terminal-menu-option-meta"));
    assert!(text_under(rt, "terminal-menu-option-meta").contains(expect_label));
    click(rt, "terminal-menu-option-meta");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.prefs().terminal_option_as_alt, expect_mode);
}

#[test]
fn terminal_menu_cycles_option_as_meta_and_preserves_composed_characters() {
    use loom_core::model::TerminalOptionAsAlt;
    use rune::{PhysicalInput, PhysicalKeyCode};

    let mut rt = recorded();
    let alt = Mods { alt: true, ..Mods::default() };
    let alt_shift = Mods { alt: true, shift: true, ..Mods::default() };
    let phys = |key: PhysicalKeyCode, mods: Mods, pressed: bool, text: Option<&str>| PhysicalInput::Key {
        key,
        mods,
        pressed,
        repeat: false,
        text: text.map(str::to_owned),
        consumed_mods: Mods::default(),
    };

    assert_eq!(rt.state.prefs().terminal_option_as_alt, TerminalOptionAsAlt::Both);
    click(&mut rt, "terminal-grid");
    pump_until(&mut rt, 2.0, "grid focused", |rt| focused(rt).as_deref() == Some("terminal-grid"));
    let before = typed(&rt).len();
    press(&mut rt, Key::Text("f".into()), alt);
    assert_eq!(&typed(&rt)[before..], "\x1bf");

    cycle_option_meta(&mut rt, "Both", TerminalOptionAsAlt::Left);
    click(&mut rt, "terminal-grid");
    pump_until(&mut rt, 2.0, "grid focused", |rt| focused(rt).as_deref() == Some("terminal-grid"));

    rt.physical_input(phys(PhysicalKeyCode::AltLeft, alt, true, None));
    let before = typed(&rt).len();
    rt.physical_key_input(phys(PhysicalKeyCode::KeyF, alt, true, Some("f")), KeyEvent { key: Key::Text("f".into()), mods: alt }, Some('f'));
    rt.frame(1.0 / 60.0);
    assert_eq!(&typed(&rt)[before..], "\x1bf", "Left Option stays Meta in Left mode");
    rt.physical_input(phys(PhysicalKeyCode::AltLeft, Mods::default(), false, None));

    rt.physical_input(phys(PhysicalKeyCode::AltRight, alt, true, None));
    for (code, mods, ch, base) in [(PhysicalKeyCode::KeyL, alt, "@", 'l'), (PhysicalKeyCode::KeyE, alt, "é", 'e'), (PhysicalKeyCode::Digit2, alt_shift, "€", '2')] {
        let before = typed(&rt).len();
        rt.physical_key_input(phys(code, mods, true, Some(ch)), KeyEvent { key: Key::Text(ch.into()), mods }, Some(base));
        rt.frame(1.0 / 60.0);
        assert_eq!(&typed(&rt)[before..], ch, "Right Option composed {ch:?} must not prepend ESC");
    }
    rt.physical_input(phys(PhysicalKeyCode::AltRight, Mods::default(), false, None));

    cycle_option_meta(&mut rt, "Left only", TerminalOptionAsAlt::Off);
    click(&mut rt, "terminal-grid");
    pump_until(&mut rt, 2.0, "grid focused", |rt| focused(rt).as_deref() == Some("terminal-grid"));
    for (ch, mods) in [("@", alt), ("é", alt), ("€", alt_shift)] {
        let before = typed(&rt).len();
        press(&mut rt, Key::Text(ch.into()), mods);
        assert_eq!(&typed(&rt)[before..], ch, "Off mode sends {ch:?} without ESC");
    }

    cycle_option_meta(&mut rt, "Off", TerminalOptionAsAlt::Both);
}

#[test]
fn styled_underlines_render_in_the_terminal_grid() {
    let mut rt = recorded();
    // Single (4), Double (4:2), Curly (4:3), Dotted (4:4), Dashed (4:5) with custom SGR 58 underline color.
    let key = rt.state.terminal.shown.clone().expect("shown scope");
    let cwd = rt.state.terminal.source().expect("replay source").cwd().to_path_buf();
    rt.update(move |s, _| {
        terminal::install_replay(
            s,
            key,
            terminal::Replay::new(
                cwd,
                80,
                14,
                b"\x1b[4msingle\x1b[0m \x1b[4:2;58:2::224:80:64mdouble\x1b[0m \x1b[4:3;58:2::224:80:64mcurly\x1b[0m \x1b[4:4mdotted\x1b[0m \x1b[4:5mdashed\x1b[0m",
            ),
        );
    });
    pump_until(&mut rt, 2.0, "styled underline runs snapshotted", |rt| {
        rt.state.terminal.screen().is_some_and(|scr| scr.slots[0].raw.text.contains("dashed"))
    });
    let scr = rt.state.terminal.screen().expect("terminal screen");
    let runs = &scr.slots[0].raw.runs;
    use loom_term::snapshot::Underline;
    for kind in [Underline::Single, Underline::Double, Underline::Curly, Underline::Dotted, Underline::Dashed] {
        assert!(runs.iter().any(|r| r.style.underline == kind), "parsed {kind:?} run: {runs:?}");
    }
    assert!(has(&rt, "terminal-screen"), "grid renders with styled underline overlay shapes");
}

#[test]
fn f23_coordinator_terminal_shows_repo_branch_in_tech_and_design_chrome() {
    no_login_shell();
    let root = std::fs::canonicalize(temp_dir("term-branch-chrome")).expect("canonicalize temp_dir");
    let repo = root.join("repo");
    std::fs::create_dir_all(repo.join(".git")).expect("create .git");
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/feat/audit-delta-b\n").expect("write HEAD");

    let wt = root.join("wt");
    let wt_git = root.join("repo/.git/worktrees/wt");
    std::fs::create_dir_all(&wt).expect("create wt");
    std::fs::create_dir_all(&wt_git).expect("create wt gitdir");
    std::fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_git.display())).expect("write wt .git");
    std::fs::write(wt_git.join("HEAD"), "ref: refs/heads/loom/wt-branch\n").expect("write wt HEAD");
    assert_eq!(terminal::read_git_branch(&repo).as_deref(), Some("feat/audit-delta-b"));
    assert_eq!(terminal::read_git_branch(&wt).as_deref(), Some("loom/wt-branch"));

    let mut rt = App::new(loom_app::spec())
        .chrome(loom_app::chrome())
        .init(move || {
            let mut s = loom_app::bridge::initial_state(loom_app::bridge::Boot { home: None, providers: None, hub: false });
            (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "conversation").expect("conversation scene").1)(&mut s);
            s.harness.fixture = false;
            s.projects[0].repos.truncate(1);
            s.projects[0].repos[0].path = repo.to_string_lossy().into_owned();
            let slug = s.projects[0].slug.clone();
            let rname = s.projects[0].repos[0].name.clone();
            terminal::install_replay(&mut s, loom_term::ScopeKey::coord(&slug, &rname), terminal::Replay::new(&repo, 80, 12, b"$ "));
            s.terminal.open = true;
            s
        })
        .headless_runtime(loom_app::SIZE, Env::new(true, 2.0));
    rt.frame(0.0);
    for _ in 0..4 { rt.frame(1.0 / 60.0); }

    assert_eq!(text_under(&rt, "terminal-branch"), "feat/audit-delta-b");
    let card = find_el(&rt, "terminal-card");
    let divider = find_el(&rt, "split-divider");
    assert!((card.radius - loom_app::theme::PANE_RADIUS).abs() < 0.1, "terminal-card radius must be 18 pt PANE_RADIUS, got {}", card.radius);
    assert_eq!(card.border_color, None, "terminal-card must have no border or top rule");
    assert!((divider.rect[3] - loom_app::theme::TERM_GAP).abs() < 0.5, "gap above terminal must be 8 pt TERM_GAP, got {:?}", divider.rect);
    assert_eq!(divider.fill.a, 0.0, "gap divider must be transparent with no top rule");
}

#[test]
fn terminal_overflow_menu_stays_inside_main_pane_and_uses_single_line_rows() {
    let mut rt = recorded();
    click(&mut rt, "terminal-menu");
    pump_until(&mut rt, 2.0, "terminal menu open", |rt| has(rt, "terminal-menu-list-menu"));
    for _ in 0..6 {
        rt.frame(1.0 / 60.0);
    }
    let rect_of = |key: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .map(|e| e.rect)
            .unwrap_or_else(|| panic!("missing element {key}"))
    };
    let main_r = rect_of("main-pane");
    let menu_r = rect_of("terminal-menu-list-menu");
    assert!(
        menu_r[0] >= main_r[0] - 1.0 && menu_r[0] + menu_r[2] <= main_r[0] + main_r[2] + 1.0,
        "terminal menu must stay inside main-pane without overflowing Right Rail: menu={menu_r:?}, main={main_r:?}"
    );
    assert!(
        menu_r[2] <= 260.0,
        "terminal menu should stay compact (~224-240 pt wide) with 1-line rows: width={}",
        menu_r[2]
    );
    for item_key in ["terminal-menu-restart", "terminal-menu-end", "terminal-menu-option-meta", "terminal-menu-external"] {
        let r = rect_of(item_key);
        assert!(r[3] <= 34.0, "{item_key} must stay a single-line row (<= 34 pt), got height={}", r[3]);
    }
}

