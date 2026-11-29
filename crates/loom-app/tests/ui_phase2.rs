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

// ---- P2: usage-limit park and resume, the Overview limits strip ----------------------------

fn limit_rules(limit: serde_json::Value) -> serde_json::Value {
    json!([
        coord("tests", "Started **Fix tests**.", json!([{"type": "start_thread", "title": "Fix tests", "prompt": "hit the limit", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "hit the limit"}, "script": [{"text": "Working on it.", "delay_ms": 5}, {"rate_limit": limit}]},
        {"when": {"role": "thread", "contains": "limit has reset"}, "script": [{"report": {"status": "done", "summary": "Finished after the limit"}}]},
    ])
}

fn short_grace(f: &Fake) {
    let store = loom_core::store::Store::new(&f.home);
    let mut cfg = store.load_config();
    cfg.limit_grace_secs = 1;
    store.save_config(&cfg).unwrap();
}

#[test]
fn a_limit_park_is_a_countdown_then_a_named_resume_and_the_overview_shows_the_limits() {
    let f = Fake::new("p2-park", limit_rules(json!({"status": "rejected", "resets_in_secs": 5})));
    short_grace(&f);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    assert!(has(&rt, "limits-none"), "before any turn the limits strip says there is no data yet");
    send_message(&mut rt, "The tests need fixing");

    // Parked: named on the strip as a countdown, not as something waiting on the user.
    pump_until(&mut rt, 20.0, "the park on the strip", |rt| strip(rt).contains("parked on the usage limit, resum"));
    assert!(!has(&rt, "strip-waiting") && rt.state.badge == 0, "Loom resumes this one itself");
    assert!(matches!(rt.state.field.mode(), Mode::Parked { .. }), "{:?}", rt.state.field.mode());
    let park = rt.state.thread("t-0001").unwrap().limit_park.clone().unwrap();
    assert!(park.auto && park.resets_at.is_some());

    // The Overview's limits strip: both windows as bars with their reset countdowns.
    assert!(has(&rt, "limits-5h") && has(&rt, "limits-7d") && !has(&rt, "limits-none"));
    let five = text_under(&rt, "limits-5h");
    assert!(five.contains("100%") && (five.contains("resets in") || five.contains("reset since")), "{five:?}");
    let seven = text_under(&rt, "limits-7d");
    assert!(seven.contains("50%") && seven.contains("resets in 4d"), "{seven:?}");
    assert!(!has(&rt, "limits-pi"), "pi is not mentioned for a project that does not use it");

    // The strip's chip opens the thread, which says when it resumes and offers Resume now.
    click(&mut rt, "strip-chip:t-0001");
    pump_until(&mut rt, 5.0, "the thread", |rt| has(rt, "thread-park"));
    assert!(text_under(&rt, "thread-park").contains("Parked on the usage limit"));
    assert!(has(&rt, "thread-continue"));
    assert!(screen_text(&rt).contains("nothing will be re-sent"));

    // Reset plus grace: the thread resumes by itself, and the strip and the thread both say so.
    pump_until(&mut rt, 30.0, "the resume on the strip", |rt| strip(rt).contains("Resumed after the limit reset"));
    pump_until(&mut rt, 10.0, "the resume in the thread", |rt| screen_text(rt).contains("Resumed after the limit reset."));
    pump_until(&mut rt, 20.0, "the thread to finish", |rt| rt.state.thread("t-0001").is_some_and(|t| t.turns == 2 && t.limit_park.is_none()));
    assert!(!has(&rt, "thread-park"));
    // The user's message went to the CLI once.
    let sent = loom_fakeagent::invocations(&f.log).iter().flat_map(|c| c["stdin"].as_array().cloned().unwrap_or_default()).filter(|l| l["type"] == "user" && l.to_string().contains("hit the limit")).count();
    assert_eq!(sent, 1);
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn a_limit_with_no_reset_time_waits_on_you_and_says_manual_resume_only() {
    let f = Fake::new("p2-manual", limit_rules(json!({"status": "rejected", "no_reset": true})));
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "The tests need fixing");
    pump_until(&mut rt, 20.0, "waiting on you for the limit", |rt| strip(rt).contains("1 waiting on you: usage limit in Fix tests (resume it manually)"));
    assert_eq!(rt.state.field.mode(), Mode::Waiting);
    click(&mut rt, "strip-waiting");
    pump_until(&mut rt, 5.0, "the thread", |rt| has(rt, "thread-park"));
    let words = text_under(&rt, "thread-park");
    assert!(words.contains("No reset time was reported") && words.contains("manual resume only"), "{words:?}");
    // It does not resume by itself.
    for _ in 0..90 {
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(rt.state.thread("t-0001").unwrap().turns, 1);
    click(&mut rt, "thread-continue");
    pump_until(&mut rt, 20.0, "resumed by the user", |rt| strip(rt).contains("Resumed by you") || screen_text(rt).contains("Resumed by you."));
    pump_until(&mut rt, 20.0, "finished", |rt| rt.state.thread("t-0001").is_some_and(|t| t.turns == 2 && t.limit_park.is_none()));
    loom_app::bridge::shutdown(&mut rt.state);
}
