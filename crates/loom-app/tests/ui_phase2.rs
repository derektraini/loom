//! Phase 2 (Tier 1) driven flows: the real app, headless, with a real hub and the fake CLI.

mod common;
use common::*;
use loom_app::dither::Mode;
use loom_core::model::ThreadState;
use rune::{Key, KeyEvent, Mods};
use serde_json::json;

fn strip(rt: &rune::Runtime<loom_app::state::UiState>) -> String {
    text_under(rt, "strip")
}

#[test]
fn the_strip_always_says_what_loom_is_doing() {
    let rules = json!([
        {"when": {"role": "coordinator", "event_contains": "tests"}, "delay_ms": 900, "envelope": {"say": "Started **Fix tests**.", "actions": [{"type": "start_thread", "title": "Fix tests", "prompt": "do the work", "repo": "demo", "kind": "code"}]}},
        quiet_reports(),
        {"when": {"role": "thread", "contains": "do the work"}, "script": [
            {"text": "Looking at the tests.", "delay_ms": 5},
            {"tool": "Bash", "input": {"command": "touch fix.txt"}, "ask_permission": true, "result": "ok"},
            {"tool": "Bash", "input": {"command": "cargo test"}, "run_ms": 1500, "result": "ok"},
            {"fs": {"write": "fix.txt", "content": "ok\n"}},
            {"git_commit": "fix"},
            {"report": {"status": "done", "summary": "Fixed the tests"}}
        ]},
    ]);
    let f = Fake::new("p1-strip", rules);
    let mut rt = f.boot();
    pump_until(&mut rt, 5.0, "the CLI probe", |rt| rt.state.probed);

    // Idle: one plain sentence, a near-empty still field.
    assert_eq!(strip(&rt), "All quiet.");
    assert!(has(&rt, "strip-field"));
    assert_eq!(rt.state.field.mode(), Mode::Quiet);
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    assert_eq!(strip(&rt), "All quiet.", "a new project is quiet too");

    // The coordinator is named while it thinks; the inline indicator carries the same words.
    send_message(&mut rt, "The tests need fixing");
    pump_until(&mut rt, 10.0, "coordinator thinking in the strip", |rt| strip(rt).contains("Coordinator is thinking…"));
    assert_eq!(rt.state.field.mode(), Mode::Thinking);
    assert!(text_under(&rt, "conv-stream").contains("Coordinator is thinking…"), "no bare indeterminate visual");

    // Its outcome is a sentence.
    pump_until(&mut rt, 20.0, "the outcome sentence", |rt| strip(rt).contains("Coordinator sent 'Fix tests' to a new thread"));

    // A permission request pins "waiting on you", freezes the field, and is answerable above
    // the coordinator composer without opening the thread.
    pump_until(&mut rt, 20.0, "waiting on you", |rt| strip(rt).contains("1 waiting on you: permission in Fix tests"));
    assert!(has(&rt, "strip-waiting"));
    assert_eq!(rt.state.field.mode(), Mode::Waiting);
    assert_eq!(rt.state.badge, 1, "the Dock badge mirrors the count");
    assert!(rt.state.open_thread.is_none(), "the thread is not open");
    let allow = rt.elements().into_iter().filter_map(|e| e.key).find(|k| k.starts_with("cperm:") && k.ends_with(":allow")).expect("the approval above the composer");
    assert!(inside(&rt, "approvals", &allow));
    assert!(text_under(&rt, "approvals").contains("Bash wants permission in Fix tests"));
    // Nothing answers it but the user: it is still there a moment later.
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(has(&rt, &allow) && rt.state.thread("t-0001").unwrap().state == ThreadState::WaitingOnYou);
    click(&mut rt, &allow);

    // The running tool is named from the real event, with elapsed time, and the field is dense.
    pump_until(&mut rt, 20.0, "the tool in the strip", |rt| strip(rt).contains("running cargo test"));
    assert!(has(&rt, "strip-chip:t-0001"));
    assert!(matches!(rt.state.field.mode(), Mode::Tool { active: 1 }), "{:?}", rt.state.field.mode());
    assert_eq!(rt.state.badge, 0);
    assert!(!has(&rt, "approvals"), "answered: the card above the composer is gone");
    let chip = text_under(&rt, "strip-chip:t-0001");
    assert!(chip.lines().any(|l| l.ends_with('s') && l.chars().next().is_some_and(|c| c.is_ascii_digit())), "elapsed time on the chip: {chip:?}");

    // Finishing is a named moment with the solid band; then the strip is quiet again.
    pump_until(&mut rt, 20.0, "finished in the strip", |rt| strip(rt).contains("finished: ready for review"));
    assert_eq!(rt.state.field.mode(), Mode::Finished);
    pump_until(&mut rt, 20.0, "quiet again", |rt| strip(rt) == "All quiet.");
    pump_until(&mut rt, 5.0, "the field at rest", |rt| rt.state.field.mode() == Mode::Quiet && !rt.state.field.moving());
    assert!(rt.state.field.frame().coverage() < 0.08);

    // A chip opens its thread.
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn the_launch_mark_fades_in_under_300ms_and_any_input_skips_it() {
    let f = Fake::new("p1-launch", json!([]));
    let mut rt = f.boot();
    pump_until(&mut rt, 5.0, "the CLI probe", |rt| rt.state.probed);
    assert!(!has(&rt, "launch"), "tests and captures boot without the mark");

    rt.update(|s, _| s.launch = Some(s.clock));
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "launch"));
    // 17 frames at 60 fps is 283 ms: the mark must be gone by then.
    for _ in 0..17 {
        rt.frame(1.0 / 60.0);
    }
    assert!(!has(&rt, "launch") && rt.state.launch.is_none(), "gone within 300 ms");

    // Any key skips it at once.
    rt.update(|s, _| s.launch = Some(s.clock));
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "launch"));
    rt.key(KeyEvent { key: Key::Text("x".into()), mods: Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "launch"), "a key skips the launch mark");

    // So does a press.
    rt.update(|s, _| s.launch = Some(s.clock));
    rt.frame(1.0 / 60.0);
    click(&mut rt, "launch");
    assert!(!has(&rt, "launch"), "a press skips the launch mark");
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn the_first_project_name_materializes_in_dither_once() {
    let f = Fake::new("p1-first", json!([]));
    let mut rt = f.boot();
    pump_until(&mut rt, 5.0, "the CLI probe", |rt| rt.state.probed);
    assert!(has(&rt, "empty-art"), "the empty state has its still halftone illustration");
    create_project(&mut rt, "First");
    assert!(rt.state.welcomed);
    assert!(rt.state.materialize.is_some() && has(&rt, "conv-welcome-veil"), "the name is under its dither veil");
    pump_until(&mut rt, 5.0, "the veil to dissolve", |rt| !has(rt, "conv-welcome-veil"));
    assert!(rt.state.clock < 5.0);
    assert!(text_under(&rt, "conv-welcome").contains("First"));

    // Once: a second project just appears, and so does the first one after a relaunch.
    create_project(&mut rt, "Second");
    assert!(rt.state.materialize.is_none() && !has(&rt, "conv-welcome-veil"));
    pump_until(&mut rt, 5.0, "prefs saved", |rt| rt.state.saved_prefs.as_ref().is_some_and(|p| p.welcomed));
    loom_app::bridge::shutdown(&mut rt.state);
    drop(rt);
    let mut rt = f.boot();
    pump_until(&mut rt, 10.0, "relaunch", |rt| rt.state.current.is_some());
    assert!(rt.state.welcomed && rt.state.materialize.is_none());
    loom_app::bridge::shutdown(&mut rt.state);
}
