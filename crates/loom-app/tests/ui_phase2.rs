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

    // The coordinator is named while it thinks, in one place: the strip (R3.9, re-pointed from
    // Phase 2's inline indicator). The conversation adds no second sentence and no second field,
    // so there is still no bare indeterminate visual anywhere.
    send_message(&mut rt, "The tests need fixing");
    pump_until(&mut rt, 10.0, "coordinator thinking in the strip", |rt| strip(rt).contains("Coordinator is thinking…"));
    assert_eq!(rt.state.field.mode(), Mode::Thinking);
    assert!(!has(&rt, "conv-stream"), "nothing streamed yet: no live row in the conversation");
    assert_eq!(screen_text(&rt).matches("Coordinator is thinking").count(), 1, "the sentence is on screen once");

    // Its outcome is a sentence.
    pump_until(&mut rt, 20.0, "the outcome sentence", |rt| strip(rt).contains("Coordinator sent 'Fix tests' to a new thread"));

    // A permission request pins "waiting on you" and freezes the field. Its one live card is in
    // the thread; above the coordinator composer a read-only mirror line says so (R1, which
    // re-points Phase 2's "answerable in place") and opens the thread.
    pump_until(&mut rt, 20.0, "waiting on you", |rt| strip(rt).contains("1 waiting on you: permission in Fix tests"));
    assert!(has(&rt, "strip-waiting"));
    assert_eq!(rt.state.field.mode(), Mode::Waiting);
    assert_eq!(rt.state.badge, 1, "the Dock badge mirrors the count");
    assert!(rt.state.open_thread.is_none(), "the thread is not open");
    let mirror = rt.elements().into_iter().filter_map(|e| e.key).find(|k| k.starts_with("mirror:")).expect("the mirror line above the composer");
    assert!(inside(&rt, "approvals", &mirror));
    assert!(text_under(&rt, "approvals").contains("Bash wants permission in Fix tests: waiting on your answer in the thread"));
    assert!(!rt.elements().iter().any(|e| e.key.as_deref().is_some_and(|k| k.starts_with("cperm:") || k.starts_with("perm:"))), "no decision buttons outside the thread");
    // Nothing answers it but the user: it is still there a moment later.
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(has(&rt, &mirror) && rt.state.thread("t-0001").unwrap().state == ThreadState::WaitingOnYou);
    // The mirror opens the thread; the answer is given there.
    click(&mut rt, &mirror);
    assert_eq!(rt.state.open_thread.as_deref(), Some("t-0001"));
    let req = mirror.trim_start_matches("mirror:").to_owned();
    let allow = format!("perm:{req}:allow");
    pump_until(&mut rt, 5.0, "the live card in the thread", |rt| has(rt, &allow));
    click(&mut rt, &allow);
    pump_until(&mut rt, 5.0, "the mirror closes with the card", |rt| !has(rt, &allow));
    assert!(!has(&rt, &mirror), "the mirror and the card close in the same update");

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

// ---- P3: composer send modes -----------------------------------------------------------------

fn key_enter(rt: &mut rune::Runtime<loom_app::state::UiState>, cmd: bool, alt: bool) {
    rt.key(KeyEvent { key: Key::Enter, mods: Mods { cmd, alt, ..Mods::default() } });
    rt.frame(1.0 / 60.0);
}

fn type_in(rt: &mut rune::Runtime<loom_app::state::UiState>, field: &str, text: &str) {
    click(rt, field);
    type_text(rt, text);
}

fn keys_with(rt: &rune::Runtime<loom_app::state::UiState>, prefix: &str, suffix: &str) -> Vec<String> {
    rt.elements().into_iter().filter_map(|e| e.key).filter(|k| k.starts_with(prefix) && k.ends_with(suffix)).collect()
}

#[test]
fn the_thread_composer_steers_queues_and_interrupts_and_its_hint_says_which() {
    // R4.12 (re-pointed): the hint line is gone; the send control's label and tooltip say it.
    let long = json!([{"text": "Starting.", "delay_ms": 5}, {"tool": "Bash", "input": {"command": "sleep 3"}, "run_ms": 2500, "result": "ok"}, {"report": {"status": "done", "summary": "Long job done"}}]);
    let rules = json!([
        coord("long job", "Started **Long job**.", json!([{"type": "start_thread", "title": "Long job", "prompt": "do the long job", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "do the long job"}, "script": long},
        {"when": {"role": "thread", "contains": "queued request"}, "script": [{"report": {"status": "done", "summary": "Queued one done"}}]},
        {"when": {"role": "thread", "contains": "run forever"}, "script": [{"text": "tick ", "delay_ms": 50, "repeat": 400}]},
        {"when": {"role": "thread", "contains": "do this instead"}, "script": [{"report": {"status": "done", "summary": "Did the other thing"}}]},
    ]);
    let f = Fake::new("p3-thread", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "A long job please");
    pump_until(&mut rt, 20.0, "the thread card", |rt| has(rt, "thread-card:t-0001"));
    click(&mut rt, "thread-card:t-0001");
    pump_until(&mut rt, 20.0, "the tool running", |rt| strip(rt).contains("running sleep 3"));

    // While a turn runs, the button says Steer and its tooltip names the other two modes.
    pump_until(&mut rt, 5.0, "the Steer label", |rt| send_control(rt, "thread-composer-send").0 == "Steer");
    let (_, hint) = send_control(&rt, "thread-composer-send");
    assert!(hint.starts_with("Enter steers the running turn") && hint.contains("Cmd+Enter stops it and sends") && hint.contains("Option+Enter queues"), "{hint}");
    assert!(!has(&rt, "thread-composer-hint"), "no hint paragraph");

    // Enter: steer. The message is sent now and marked as steering, then as steered.
    type_in(&mut rt, "thread-composer-input", "also update the changelog");
    enter(&mut rt);
    pump_until(&mut rt, 5.0, "the steer in the transcript", |rt| screen_text(rt).contains("also update the changelog"));
    assert!(!has(&rt, "thread-queue"), "a steer is not queued");

    // Option+Enter: queue. Listed by the composer with remove controls; the strip says queued.
    type_in(&mut rt, "thread-composer-input", "queued request");
    key_enter(&mut rt, false, true);
    type_in(&mut rt, "thread-composer-input", "drop me");
    key_enter(&mut rt, false, true);
    pump_until(&mut rt, 5.0, "two queued rows", |rt| keys_with(rt, "tqueue:", ":remove").len() == 2);
    assert!(text_under(&rt, "thread-queue").contains("queued request") && text_under(&rt, "thread-queue").contains("drop me"));
    assert!(rt.state.thread_draft.text.is_empty(), "the draft was taken");
    pump_until(&mut rt, 5.0, "queued on the strip", |rt| strip(rt).contains("2 queued"));
    let drop = rt.state.view().unwrap().transcripts["t-0001"].iter().find(|i| i.text == "drop me").unwrap().n;
    click(&mut rt, &format!("tqueue:{drop}:remove"));
    pump_until(&mut rt, 5.0, "one queued row", |rt| keys_with(rt, "tqueue:", ":remove").len() == 1);
    assert!(!screen_text(&rt).contains("drop me"));

    // The turn ends: the steer was folded into it, and the queued message is sent as the next turn.
    pump_until(&mut rt, 20.0, "the steer acknowledged", |rt| screen_text(rt).contains("steered into the running turn"));
    pump_until(&mut rt, 20.0, "the queued turn", |rt| screen_text(rt).contains("Queued one done"));
    pump_until(&mut rt, 10.0, "idle", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state != ThreadState::Working));
    assert!(!has(&rt, "thread-queue"));
    assert_eq!(rt.state.thread("t-0001").unwrap().turns, 2, "the steer did not become a turn of its own");
    pump_until(&mut rt, 5.0, "the Send label", |rt| send_control(rt, "thread-composer-send").0 == "Send");
    assert!(send_control(&rt, "thread-composer-send").1.starts_with("Enter sends to this thread"), "idle: the button changes back");

    // Cmd+Enter: interrupt and send.
    type_in(&mut rt, "thread-composer-input", "run forever");
    enter(&mut rt);
    pump_until(&mut rt, 20.0, "working again", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state == ThreadState::Working) && strip(rt).contains("writing a reply"));
    type_in(&mut rt, "thread-composer-input", "do this instead");
    key_enter(&mut rt, true, false);
    pump_until(&mut rt, 20.0, "the interrupting message answered", |rt| screen_text(rt).contains("Did the other thing"));
    assert!(screen_text(&rt).contains("Stopped."));
    let sent: Vec<String> = loom_fakeagent::invocations(&f.log).iter().flat_map(|c| c["turns"].as_array().cloned().unwrap_or_default()).filter_map(|t| t["text"].as_str().map(str::to_owned)).filter(|t| !t.contains("<event")).collect();
    assert_eq!(sent, ["do the long job", "queued request", "run forever", "do this instead"], "each message reached the CLI once, in order; the removed one never did");
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn the_coordinator_composer_queues_while_busy_and_cmd_enter_interrupts() {
    let rules = json!([
        {"when": {"role": "coordinator", "event_contains": "first question"}, "delay_ms": 1500, "envelope": {"say": "First answer.", "actions": []}},
        coord("second question", "Second answer.", json!([])),
        {"when": {"role": "coordinator", "event_contains": "slow question"}, "delay_ms": 9000, "envelope": {"say": "Slow answer.", "actions": []}},
        coord("urgent question", "Urgent answer.", json!([])),
    ]);
    let f = Fake::new("p3-coord", rules);
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    // R4.12 (re-pointed): the send control's label and tooltip say what Enter does.
    assert_eq!(send_control(&rt, "composer-send").0, "Send");
    assert!(send_control(&rt, "composer-send").1.starts_with("Enter sends") && !has(&rt, "composer-hint"));
    send_message(&mut rt, "first question");
    pump_until(&mut rt, 10.0, "the coordinator busy", |rt| rt.state.view().unwrap().busy);
    // Busy: the button says Queue, its tooltip that Enter queues behind the turn, and Stop
    // sits beside it.
    pump_until(&mut rt, 5.0, "the Queue label", |rt| send_control(rt, "composer-send").0 == "Queue");
    assert!(send_control(&rt, "composer-send").1.starts_with("Enter queues this behind the coordinator's turn"));
    assert!(has(&rt, "composer-stop"), "Stop and Queue are both shown");
    send_message(&mut rt, "second question");
    type_in(&mut rt, "composer-input", "drop me");
    key_enter(&mut rt, false, true);
    pump_until(&mut rt, 5.0, "two queued rows", |rt| keys_with(rt, "cqueue:", ":remove").len() == 2);
    assert!(inside(&rt, "composer-queue", &keys_with(&rt, "cqueue:", ":remove")[0]));
    assert!(!rt.state.view().unwrap().conv.iter().any(|e| e.text == "second question"), "queued, not yet in the conversation");
    let drop = rt.state.view().unwrap().held.iter().find(|h| h.text == "drop me").unwrap().id;
    click(&mut rt, &format!("cqueue:{drop}:remove"));
    pump_until(&mut rt, 20.0, "both answers", |rt| screen_text(rt).contains("Second answer."));
    assert!(screen_text(&rt).contains("First answer.") && !has(&rt, "composer-queue"));
    assert!(!rt.state.view().unwrap().conv.iter().any(|e| e.text.contains("drop me")));

    // Cmd+Enter stops the coordinator's turn and sends.
    send_message(&mut rt, "slow question");
    pump_until(&mut rt, 10.0, "the slow turn", |rt| rt.state.view().unwrap().busy && screen_text(rt).contains("slow question"));
    type_in(&mut rt, "composer-input", "urgent question");
    key_enter(&mut rt, true, false);
    pump_until(&mut rt, 8.0, "the urgent answer", |rt| screen_text(rt).contains("Urgent answer."));
    assert!(screen_text(&rt).contains("Stopped to send your next message."));
    assert!(!screen_text(&rt).contains("Slow answer."));
    loom_app::bridge::shutdown(&mut rt.state);
}

// ---- P4: per-turn checkpoints and revert -----------------------------------------------------

fn click_text(rt: &mut rune::Runtime<loom_app::state::UiState>, label: &str) {
    let e = rt.elements().into_iter().find(|e| e.text.as_deref() == Some(label)).unwrap_or_else(|| panic!("no element with text {label:?}"));
    let (x, y) = (e.rect[0] + e.rect[2] / 2.0, e.rect[1] + e.rect[3] / 2.0);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

#[test]
fn the_checkpoint_list_reverts_files_and_chat_and_explains_a_conflict() {
    let rules = json!([
        coord("build", "Started **Build it**.", json!([{"type": "start_thread", "title": "Build it", "prompt": "turn one", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "turn two"}, "script": [{"fs": {"write": "a.txt", "content": "two\n"}}, {"fs": {"write": "b.txt", "content": "b\n"}}, {"report": {"status": "done", "summary": "Did turn two"}}]},
        {"when": {"role": "thread", "contains": "turn one"}, "script": [{"fs": {"write": "a.txt", "content": "one\n"}}, {"git_commit": "one"}, {"report": {"status": "done", "summary": "Did turn one"}}]},
    ]);
    let f = Fake::new("p4-ui", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "Please build it");
    pump_until(&mut rt, 20.0, "turn one", |rt| rt.state.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state == ThreadState::ReadyForReview));
    click(&mut rt, "thread-card:t-0001");
    pump_until(&mut rt, 5.0, "the thread", |rt| has(rt, "thread-composer-input") && has(rt, "thread-tabs"));
    type_in(&mut rt, "thread-composer-input", "turn two");
    enter(&mut rt);
    pump_until(&mut rt, 20.0, "turn two", |rt| rt.state.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state == ThreadState::ReadyForReview));
    let dir = std::path::PathBuf::from(rt.state.thread("t-0001").unwrap().cwd.clone());
    let read = |rel: &str| std::fs::read_to_string(dir.join(rel)).ok();

    // The checkpoint list: one row per turn with its time, summary and files-changed count.
    pump_until(&mut rt, 5.0, "three checkpoints listed", |rt| screen_text(rt).contains("Checkpoints 3"));
    click_text(&mut rt, "Checkpoints 3");
    pump_until(&mut rt, 5.0, "the list", |rt| has(rt, "checkpoint:3") && has(rt, "checkpoint:1"));
    let row = text_under(&rt, "checkpoint:3");
    assert!(row.contains("Turn 2") && row.contains("Did turn two") && row.contains("2 files changed") && (row.contains("ago") || row.contains("just now")), "{row}");
    assert!(text_under(&rt, "checkpoint:1").contains("Start"));
    // R4.13 (re-pointed): one Revert control per checkpoint, none on Start; it opens the three
    // reverts as a menu anchored to it.
    assert!(has(&rt, "checkpoint:2:revert") && has(&rt, "checkpoint:3:revert") && !has(&rt, "checkpoint:1:revert"));
    assert!(!has(&rt, "checkpoint:2:files"), "the reverts are behind the one control");
    open_revert_menu(&mut rt, 2);
    for action in ["files", "chat", "both"] {
        assert!(has(&rt, &format!("checkpoint:2:{action}")));
    }
    click(&mut rt, "checkpoint:2:revert");
    pump_until(&mut rt, 5.0, "the menu closed", |rt| rt.state.open_menu.is_none());

    // Revert files only, to turn 1.
    revert_via_menu(&mut rt, 2, "files");
    pump_until(&mut rt, 10.0, "files reverted", |_| read("a.txt").as_deref() == Some("one\n") && read("b.txt").is_none());
    pump_until(&mut rt, 5.0, "the revert's own checkpoint", |rt| has(rt, "checkpoint:4") && text_under(rt, "checkpoint:4").contains("Before reverting files to turn 1"));
    assert!(text_under(&rt, "checkpoint:4").contains("Before a revert"));
    assert!(rt.state.view().unwrap().transcripts["t-0001"].iter().any(|i| i.text.contains("Did turn two")), "the chat was not touched");
    // Undo it from the list.
    revert_via_menu(&mut rt, 4, "files");
    pump_until(&mut rt, 10.0, "the revert undone", |_| read("a.txt").as_deref() == Some("two\n") && read("b.txt").is_some());

    // A change made outside the thread stops a files revert, with a plain explanation.
    std::fs::write(dir.join("hand.txt"), "mine\n").unwrap();
    // (R4.13: Start has no revert, so the conflict is met reverting both to turn 1.)
    reveal(&mut rt, "checkpoint:2:revert");
    revert_via_menu(&mut rt, 2, "both");
    pump_until(&mut rt, 10.0, "the explanation", |rt| has(rt, "checkpoints-blocked"));
    // R4.13 (re-pointed): one sentence and what to do; the hub's explanation behind Details.
    let short = text_under(&rt, "checkpoints-blocked");
    assert!(short.contains("Files changed outside this thread since its last turn. Commit or move them, then revert."), "{short}");
    assert!(!short.contains("hand.txt"), "the file names are behind Details");
    click(&mut rt, "checkpoints-blocked-details");
    pump_until(&mut rt, 5.0, "the details", |rt| has(rt, "checkpoints-blocked-more"));
    let why = text_under(&rt, "checkpoints-blocked-more");
    assert!(why.contains("Nothing was reverted.") && why.contains("hand.txt") && why.contains("outside the thread"), "{why}");
    assert_eq!((read("hand.txt").as_deref(), read("a.txt").as_deref()), (Some("mine\n"), Some("two\n")), "never a force");
    assert!(rt.state.view().unwrap().transcripts["t-0001"].iter().any(|i| i.text.contains("Did turn two")));

    // Chat only still works: it touches no file.
    reveal(&mut rt, "checkpoint:2:revert");
    revert_via_menu(&mut rt, 2, "chat");
    pump_until(&mut rt, 10.0, "chat reverted", |rt| !rt.state.view().unwrap().transcripts["t-0001"].iter().any(|i| i.text.contains("Did turn two")));
    assert!(!has(&rt, "checkpoints-blocked"), "the explanation goes with the next revert");
    assert_eq!(read("hand.txt").as_deref(), Some("mine\n"));
    click_text(&mut rt, "Conversation");
    pump_until(&mut rt, 5.0, "the conversation", |rt| has(rt, "thread-list"));
    let shown = screen_text(&rt);
    assert!(shown.contains("Did turn one") && shown.contains("Reverted chat to turn 1.") && shown.contains("fresh session"), "{shown}");
    loom_app::bridge::shutdown(&mut rt.state);
}

// ---- P5: diff line annotation ----------------------------------------------------------------

/// Press the element whose path ends with `suffix` (the diff view's own keys are path-shaped).
fn press_path(rt: &mut rune::Runtime<loom_app::state::UiState>, suffix: &str) {
    let e = rt.elements().into_iter().find(|e| e.path.ends_with(suffix) && !e.exiting).unwrap_or_else(|| panic!("no element whose path ends with {suffix}"));
    let (x, y) = (e.rect[0] + e.rect[2] / 2.0, e.rect[1] + e.rect[3] / 2.0);
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

#[test]
fn any_diff_line_takes_a_comment_and_send_comments_posts_one_batch() {
    let rules = json!([
        coord("build", "Started **Build it**.", json!([{"type": "start_thread", "title": "Build it", "prompt": "turn one", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "Review feedback"}, "script": [{"fs": {"write": "a.txt", "content": "one\ntwo, explained\nthree\n"}}, {"git_commit": "address"}, {"report": {"status": "done", "summary": "Addressed the feedback"}}]},
        {"when": {"role": "thread", "contains": "turn one"}, "script": [{"fs": {"write": "a.txt", "content": "one\ntwo\nthree\n"}}, {"git_commit": "one"}, {"report": {"status": "done", "summary": "Did turn one"}}]},
    ]);
    let f = Fake::new("p5-ui", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "Please build it");
    pump_until(&mut rt, 20.0, "turn one", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state == ThreadState::ReadyForReview));
    click(&mut rt, "thread-card:t-0001");
    pump_until(&mut rt, 5.0, "the thread", |rt| has(rt, "thread-review"));
    click(&mut rt, "thread-review");
    pump_until(&mut rt, 10.0, "the review page", |rt| has(rt, "review-diff") && has(rt, "review-comments-count"));
    assert_eq!(text_under(&rt, "review-comments-count"), "No comments");
    assert!(!has(&rt, "comment-draft"));

    // Any line can take a comment: the "+" by line 2 opens a composer under that line.
    press_path(&mut rt, ".n2/gutter/plus");
    pump_until(&mut rt, 5.0, "the comment composer", |rt| has(rt, "comment-draft-input"));
    assert_eq!(rt.state.comment_draft.as_ref().map(|d| (d.path.as_str(), d.side.as_str(), d.line, d.line_text.as_str())), Some(("a.txt", "new", 2, "two")));
    click(&mut rt, "comment-draft-input");
    type_text(&mut rt, "Say why two comes after one.");
    click(&mut rt, "comment-draft-save");
    pump_until(&mut rt, 5.0, "the saved comment inline in the diff", |rt| has(rt, "comment:1") && !has(rt, "comment-draft"));
    assert!(inside(&rt, "review-diff", "comment:1"), "shown inline, in the diff");
    assert!(text_under(&rt, "comment:1").contains("Say why two comes after one.") && text_under(&rt, "comment:1").contains("Open"));
    assert_eq!(text_under(&rt, "review-comments-count"), "1 open comment");
    // The comment sits directly under its line.
    let (line, card) = (rt.elements().into_iter().find(|e| e.path.ends_with(".n2/line")).unwrap(), rt.elements().into_iter().find(|e| e.key.as_deref() == Some("comment:1")).unwrap());
    assert!(card.rect[1] >= line.rect[1] + line.rect[3] - 1.0 && card.rect[1] < line.rect[1] + line.rect[3] + 40.0, "line {:?} card {:?}", line.rect, card.rect);

    // A second comment, written with Enter; Escape cancels a third without leaving the page.
    press_path(&mut rt, ".n3/gutter/plus");
    pump_until(&mut rt, 5.0, "the composer again", |rt| has(rt, "comment-draft-input"));
    click(&mut rt, "comment-draft-input");
    type_text(&mut rt, "Three is fine.");
    enter(&mut rt);
    pump_until(&mut rt, 5.0, "two comments", |rt| has(rt, "comment:2"));
    assert_eq!(text_under(&rt, "review-comments-count"), "2 open comments");
    assert!(text_under(&rt, "review-send-comments").contains("Send comments (2)"));
    press_path(&mut rt, ".n1/gutter/plus");
    pump_until(&mut rt, 5.0, "a third composer", |rt| has(rt, "comment-draft-input"));
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "comment-draft") && rt.state.screen == loom_app::state::Screen::Review, "Escape cancels the comment, not the page");

    // Resolving is manual: check one off; the counts follow.
    click(&mut rt, "comment:2:resolve");
    pump_until(&mut rt, 5.0, "one resolved", |rt| text_under(rt, "review-comments-count") == "1 open comment · 1 resolved");
    assert!(text_under(&rt, "comment:2").contains("Resolved") && text_under(&rt, "comment:2").contains("Reopen"));
    assert!(text_under(&rt, "review-send-comments").contains("Send comments (1)"));

    // Send comments: one batched message to the owning thread.
    click(&mut rt, "review-send-comments");
    pump_until(&mut rt, 20.0, "the thread addressed the feedback", |rt| rt.state.thread("t-0001").is_some_and(|t| t.last_report == "Addressed the feedback"));
    let sent: Vec<String> = loom_fakeagent::invocations(&f.log).iter().flat_map(|c| c["stdin"].as_array().cloned().unwrap_or_default()).filter(|l| l["type"] == "user").map(|l| l.to_string()).filter(|l| l.contains("Review feedback on your changes")).collect();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("1 comment on the diff") && sent[0].contains("1. a.txt:2 (`two`)") && sent[0].contains("Say why two comes after one."), "{}", sent[0]);
    assert!(!sent[0].contains("Three is fine."), "the resolved comment stayed home");
    // The sent comment is still in the diff, marked as sent, and still open until checked off.
    pump_until(&mut rt, 5.0, "the sent mark", |rt| text_under(rt, "review-comments-count") == "1 open comment · 1 resolved · 1 sent");
    assert!(has(&rt, "comment:1") && text_under(&rt, "comment:1").contains("sent to the thread") && text_under(&rt, "comment:1").contains("Open"));
    assert!(text_under(&rt, "review-send-comments").contains("Send comments") && !text_under(&rt, "review-send-comments").contains('('), "nothing left to send");
    // After the thread's fix the diff is refreshed and the comment is still there.
    click(&mut rt, "review-refresh");
    pump_until(&mut rt, 10.0, "the refreshed diff", |rt| screen_text(rt).contains("two, explained"));
    assert!(has(&rt, "comment:1"), "sent comments remain visible in the diff");
    loom_app::bridge::shutdown(&mut rt.state);
}
