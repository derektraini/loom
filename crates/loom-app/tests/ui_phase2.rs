//! Phase 2 (Tier 1) driven flows: the real app, headless, with a real hub and the fake CLI.

mod common;
use common::*;
use loom_app::dither::Mode;
use loom_core::model::StateKind;
use rune::{Key, KeyEvent, Mods};
use serde_json::json;

#[test]
fn the_strip_always_says_what_loom_is_doing() {
    let rules = json!([
        {"when": {"role": "coordinator", "event_contains": "tests"}, "delay_ms": 900, "envelope": {"say": "Started **Fix tests**.", "actions": [{"type": "start_thread", "title": "Fix tests", "prompt": "do the work", "repo": "demo", "kind": "code"}]}},
        quiet_reports(),
        {"when": {"role": "thread", "contains": "do the work"}, "script": [
            {"text": "Looking at the tests.", "delay_ms": 5},
            {"tool": "Bash", "input": {"command": "touch fix.txt"}, "ask_permission": true, "result": "ok"},
            {"tool": "Bash", "input": {"command": "cargo test"}, "run_ms": 500, "result": "ok"},
            {"fs": {"write": "fix.txt", "content": "ok\n"}},
            {"git_commit": "fix"},
            {"report": {"status": "done", "summary": "Fixed the tests"}}
        ]},
    ]);
    let f = Fake::new("p1-strip", rules);
    let mut rt = f.boot();
    pump_until(&mut rt, 5.0, "the CLI probe", |rt| rt.state.startup.probed);

    // Idle: zero global bottom strip, no banners/status lines, quiet field.
    assert!(!has(&rt, "strip"));
    assert_eq!(rt.state.field.mode(), Mode::Quiet);
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    assert!(has(&rt, "composer-scope"));
    assert!(!has(&rt, "coordinator-status") && !has(&rt, "banner-waiting"), "quiet project shows no status chrome");

    // Coordinator thinking appears once inline above the composer, paired with the composer's dot scope.
    send_message(&mut rt, "The tests need fixing");
    pump_until(&mut rt, 10.0, "coordinator thinking above composer", |rt| has(rt, "coordinator-status") && text_under(rt, "coordinator-status").contains("Thinking…"));
    assert!(!text_under(&rt, "coordinator-status").contains("Coordinator"), "status beside Coordinator pill must not repeat Coordinator");
    assert_eq!(rt.state.field.mode(), Mode::Thinking);
    assert!(!has(&rt, "conv-stream"), "nothing streamed yet: no live row in the conversation");
    assert_eq!(screen_text(&rt).matches("Thinking…").count(), 1, "the status is on screen once");

    // Its outcome is a concise verb-first line inline above the composer.
    pump_until(&mut rt, 20.0, "the outcome sentence", |rt| has(rt, "coordinator-status") && text_under(rt, "coordinator-status").contains("Sent 'Fix tests' to a new thread"));

    // A permission request is the first card in the queue; the main screen has no waiting banner.
    pump_until(&mut rt, 20.0, "the permission card in the queue", |rt| has(rt, "needs-ask:t-0001") && text_under(rt, "needs-ask:t-0001").contains("Run command?"));
    assert!(!has(&rt, "banner-waiting") && !has(&rt, "approvals"), "the queue replaces the banner and the mirror lines");
    assert_eq!(rt.state.field.mode(), Mode::Waiting);
    assert_eq!(rt.state.badge, 1, "the Dock badge mirrors the count");
    assert!(rt.state.open_thread.is_none(), "the thread is not open");
    let req = rt.state.view().and_then(|v| v.transcripts.get("t-0001")).and_then(|t| t.iter().find_map(|i| i.permission().filter(|p| p.status == loom_core::model::ReqStatus::Open))).map(|p| p.id.clone()).expect("the open request");
    let allow = format!("needs-perm:{req}:allow");
    assert!(has(&rt, &allow));
    assert!(!rt.elements().iter().any(|e| e.key.as_deref().is_some_and(|k| k.starts_with("cperm:") || k.starts_with("perm:"))), "the thread's cards are not on screen");
    // Nothing answers it but the user: it is still there a moment later.
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(has(&rt, &allow) && rt.state.thread("t-0001").unwrap().state.kind() == StateKind::WaitingOnYou);
    // The answer is given on the card.
    click(&mut rt, &allow);
    pump_until(&mut rt, 5.0, "the card closes with the request", |rt| !has(rt, &allow));

    // The thread's line in the queue says its phase (running `cargo test` is Testing), with elapsed
    // time, and the field is dense. The tool itself is named in the thread, not on the row.
    // D3: the queue's In progress rows show in full in a thread view.
    rt.update(|s, _| s.open_thread("t-0001"));
    pump_until(&mut rt, 20.0, "the phase in the queue", |rt| has(rt, "needs-line:t-0001:sub") && text_under(rt, "needs-line:t-0001:sub").starts_with("Testing · "));
    assert!(matches!(rt.state.field.mode(), Mode::Tool { active: 1 }), "{:?}", rt.state.field.mode());
    assert_eq!(rt.state.badge, 0);
    assert!(!has(&rt, "approvals") && !has(&rt, "banner-waiting"), "answered: waiting UI is gone");
    let sub = text_under(&rt, "needs-line:t-0001:sub");
    assert!(sub.lines().flat_map(|l| l.split(" · ")).any(|part| part.ends_with('s') && part.chars().next().is_some_and(|c| c.is_ascii_digit())), "elapsed time on the thread's line: {sub:?}");

    // Finishing is a named moment with the solid sweep; then the UI settles quietly.
    pump_until(&mut rt, 20.0, "ready for review in the queue", |rt| has(rt, "needs-ready:t-0001"));
    assert_eq!(rt.state.field.mode(), Mode::Finished);
    pump_until(&mut rt, 20.0, "quiet again", |rt| loom_app::strip::model(&rt.state).quiet());
    pump_until(&mut rt, 5.0, "the field at rest", |rt| rt.state.field.mode() == Mode::Quiet && !rt.state.field.moving());
    assert!(!loom_app::scope::animating(&rt.state), "no bar moves at rest");
    assert!(!has(&rt, "coordinator-status") && !has(&rt, "banner-waiting"));

    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn the_launch_mark_fades_in_under_300ms_and_any_input_skips_it() {
    let f = Fake::new("p1-launch", json!([]));
    let mut rt = f.boot();
    pump_until(&mut rt, 5.0, "the CLI probe", |rt| rt.state.startup.probed);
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
    pump_until(&mut rt, 5.0, "the CLI probe", |rt| rt.state.startup.probed);
    assert!(has(&rt, "empty-art"), "the empty state has its still halftone illustration");
    create_project(&mut rt, "First");
    // Set when the hub says the project opened, which can land a frame after the composer shows.
    pump_until(&mut rt, 5.0, "welcomed", |rt| rt.state.startup.welcomed);
    assert!(rt.state.materialize.is_some() && has(&rt, "conv-welcome-veil"), "the name is under its dither veil");
    // Measured in UI time from the welcome: the boot and the hub's reply take longer when loaded.
    let welcomed_at = rt.state.clock;
    pump_until(&mut rt, 5.0, "the veil to dissolve", |rt| !has(rt, "conv-welcome-veil"));
    assert!(rt.state.clock - welcomed_at < 3.0, "the dissolve took {:.2} s", rt.state.clock - welcomed_at);
    assert!(text_under(&rt, "conv-welcome").contains("First"));

    // Once: a second project just appears, and so does the first one after a relaunch.
    create_project(&mut rt, "Second");
    assert!(rt.state.materialize.is_none() && !has(&rt, "conv-welcome-veil"));
    pump_until(&mut rt, 5.0, "prefs saved", |rt| rt.state.saved_prefs.as_ref().is_some_and(|p| p.welcomed));
    loom_app::bridge::shutdown(&mut rt.state);
    drop(rt);
    let mut rt = f.boot();
    pump_until(&mut rt, 10.0, "relaunch", |rt| rt.state.current.is_some());
    assert!(rt.state.startup.welcomed && rt.state.materialize.is_none());
    loom_app::bridge::shutdown(&mut rt.state);
}

// ---- P2: usage-limit park and resume ----------------------------------------------------------

fn limit_rules(limit: serde_json::Value) -> serde_json::Value {
    json!([
        coord("tests", "Started **Fix tests**.", json!([{"type": "start_thread", "title": "Fix tests", "prompt": "hit the limit", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "hit the limit"}, "script": [{"text": "Working on it.", "delay_ms": 5}, {"rate_limit": limit}]},
        {"when": {"role": "thread", "contains": "limit has reset"}, "script": [{"report": {"status": "done", "summary": "Finished after the limit"}}]},
    ])
}

#[cfg(test)]
fn short_grace(f: &Fake) {
    let store = loom_core::store::Store::new(&f.home);
    let mut cfg = store.load_config();
    cfg.limit_grace_secs = 1;
    store.save_config(&cfg).expect("save short-grace test config");
}

#[test]
fn a_limit_park_is_a_countdown_then_a_named_resume() {
    let f = Fake::new("p2-park", limit_rules(json!({"status": "rejected", "resets_in_secs": 3})));
    short_grace(&f);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "The tests need fixing");

    // Parked: named in the queue's In progress section as a countdown, not as something waiting on the user.
    // D3: the queue's In progress rows show in full in a thread view.
    rt.update(|s, _| s.open_thread("t-0001"));
    pump_until(&mut rt, 20.0, "the park in the queue", |rt| has(rt, "needs-line:t-0001:sub") && text_under(rt, "needs-line:t-0001:sub").contains("parked on the usage limit, resum"));
    assert!(!has(&rt, "banner-waiting") && rt.state.badge == 0, "Loom resumes this one itself");
    assert!(matches!(rt.state.field.mode(), Mode::Parked { .. }), "{:?}", rt.state.field.mode());
    let park = rt.state.thread("t-0001").unwrap().state.park().cloned().unwrap();
    assert!(park.auto && park.resets_at.is_some());

    // The Overview has no plan-limits strip; Settings > Usage is where the meters live.
    assert!(!has(&rt, "limits") && !has(&rt, "limits-none"));

    // The queue's line opens the thread, which says when it resumes and offers Resume now.
    click(&mut rt, "needs-line:t-0001");
    pump_until(&mut rt, 5.0, "the thread", |rt| has(rt, "thread-park"));
    assert!(text_under(&rt, "thread-park").contains("Parked on the usage limit"));
    assert!(has(&rt, "thread-continue"));
    assert!(screen_text(&rt).contains("nothing will be re-sent"));

    // Reset plus grace: the thread resumes by itself, and both the activity model and the thread say so.
    pump_until(&mut rt, 30.0, "the resume in the thread", |rt| screen_text(rt).contains("Resumed after the limit reset."));
    pump_until(&mut rt, 20.0, "the thread to finish", |rt| rt.state.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state.park().is_none()));
    assert!(!has(&rt, "thread-park"));
    // The user's message went to the CLI once.
    let thread_calls: Vec<_> = f.calls().into_iter().filter(|c| c["env"]["LOOM_THREAD_ID"] == "t-0001").collect();
    let sent = sent_texts(&thread_calls).iter().filter(|l| l.contains("hit the limit")).count();
    assert_eq!(sent, 1);
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn a_limit_with_no_reset_time_waits_on_you_and_says_manual_resume_only() {
    let f = Fake::new("p2-manual", limit_rules(json!({"status": "rejected", "no_reset": true})));
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "The tests need fixing");
    pump_until(&mut rt, 20.0, "waiting on you for the limit", |rt| has(rt, "needs-ask:t-0001") && has(rt, "needs-continue:t-0001"));
    let card = text_under(&rt, "needs-ask:t-0001");
    assert!(card.contains("Fix tests") && card.contains("Parked on the usage limit") && card.contains("resume it when your limit has reset"), "{card:?}");
    assert!(!has(&rt, "banner-waiting"), "the queue replaces the banner");
    assert_eq!(rt.state.field.mode(), Mode::Waiting);
    click(&mut rt, "needs-open:t-0001");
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
    pump_until(&mut rt, 20.0, "resumed by the user", |rt| screen_text(rt).contains("Resumed by you."));
    pump_until(&mut rt, 20.0, "finished", |rt| rt.state.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state.park().is_none()));
    loom_app::bridge::shutdown(&mut rt.state);
}

// ---- P3: composer send modes -----------------------------------------------------------------

fn key_enter(rt: &mut rune::Runtime<loom_app::state::UiState>, mods: Mods) {
    rt.key(KeyEvent { key: Key::Enter, mods });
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
    let long = json!([{"text": "Starting.", "delay_ms": 5}, {"tool": "Bash", "input": {"command": "sleep 3"}, "run_ms": 1500, "result": "ok"}, {"report": {"status": "done", "summary": "Long job done"}}]);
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
    pump_until(&mut rt, 20.0, "the tool running", |rt| has(rt, "thread-working") && text_under(rt, "thread-working").to_ascii_lowercase().contains("running sleep 3"));

    // While a turn runs, the primary button says Queue (Enter queues) and a secondary Steer
    // button sits beside it (Cmd+Shift+Enter steers).
    pump_until(&mut rt, 5.0, "the Queue label", |rt| send_control(rt, "thread-composer-send").0 == "Queue");
    let (_, hint) = send_control(&rt, "thread-composer-send");
    assert!(hint.starts_with("Enter queues for after this turn") && hint.contains("Cmd+Shift+Enter steers now") && hint.contains("Cmd+Enter stops and sends"), "{hint}");
    assert_eq!(send_control(&rt, "thread-composer-steer").0, "Steer");
    assert!(!has(&rt, "thread-composer-hint"), "no hint paragraph");

    // Empty composer: Enter and Cmd+Shift+Enter do not send anything.
    click(&mut rt, "thread-composer-input");
    enter(&mut rt);
    key_enter(&mut rt, Mods { cmd: true, shift: true, ..Mods::default() });
    assert!(!has(&rt, "thread-queue"), "empty Enter does not queue");

    // Cmd+Shift+Enter: steer. The message is sent now and marked as steering, then as steered.
    type_in(&mut rt, "thread-composer-input", "also update the changelog");
    key_enter(&mut rt, Mods { cmd: true, shift: true, ..Mods::default() });
    pump_until(&mut rt, 5.0, "the steer in the transcript", |rt| screen_text(rt).contains("also update the changelog"));
    assert!(!has(&rt, "thread-queue"), "a steer is not queued");

    // Enter (and Option+Enter): queue. Listed by the composer with remove controls; the strip says queued.
    type_in(&mut rt, "thread-composer-input", "queued request");
    enter(&mut rt);
    type_in(&mut rt, "thread-composer-input", "drop me");
    key_enter(&mut rt, Mods { alt: true, ..Mods::default() });
    pump_until(&mut rt, 5.0, "two queued rows", |rt| keys_with(rt, "tqueue:", ":remove").len() == 2);
    assert!(text_under(&rt, "thread-queue").contains("queued request") && text_under(&rt, "thread-queue").contains("drop me"));
    assert!(rt.state.thread_draft.text.is_empty(), "the draft was taken");
    pump_until(&mut rt, 5.0, "queued in activity model", |rt| loom_app::strip::model(&rt.state).sentences().iter().any(|s| s.contains("2 queued")));
    let drop = rt.state.view().unwrap().transcripts["t-0001"].iter().find(|i| i.text() == "drop me").unwrap().n;
    click(&mut rt, &format!("tqueue:{drop}:remove"));
    pump_until(&mut rt, 5.0, "one queued row", |rt| keys_with(rt, "tqueue:", ":remove").len() == 1);
    assert!(!screen_text(&rt).contains("drop me"));

    // The turn ends: the steer was folded into it, and the queued message is sent as the next turn.
    pump_until(&mut rt, 20.0, "the steer acknowledged", |rt| screen_text(rt).contains("steered into the running turn"));
    pump_until(&mut rt, 20.0, "the queued turn", |rt| screen_text(rt).contains("Queued one done"));
    pump_until(&mut rt, 10.0, "idle", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() != StateKind::Working));
    assert!(!has(&rt, "thread-queue"));
    assert_eq!(rt.state.thread("t-0001").unwrap().turns, 2, "the steer did not become a turn of its own");
    pump_until(&mut rt, 5.0, "the Send label", |rt| send_control(rt, "thread-composer-send").0 == "Send");
    assert!(send_control(&rt, "thread-composer-send").1.starts_with("Enter sends to this thread"), "idle: the button changes back");

    // Cmd+Enter: interrupt and send.
    type_in(&mut rt, "thread-composer-input", "run forever");
    enter(&mut rt);
    pump_until(&mut rt, 20.0, "working again", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::Working) && loom_app::strip::model(&rt.state).sentences().iter().any(|s| s.contains("writing a reply")));
    type_in(&mut rt, "thread-composer-input", "do this instead");
    key_enter(&mut rt, Mods { cmd: true, ..Mods::default() });
    pump_until(&mut rt, 20.0, "the interrupting message answered", |rt| screen_text(rt).contains("Did the other thing"));
    assert!(screen_text(&rt).contains("Stopped."));
    let sent: Vec<String> = loom_fakeagent::invocations(&f.log).iter().flat_map(|c| c["turns"].as_array().cloned().unwrap_or_default()).filter_map(|t| t["text"].as_str().map(str::to_owned)).filter(|t| !t.contains("<event")).map(|t| t.split_once("/>\n").filter(|_| t.starts_with("<loom_status ")).map_or(t.clone(), |(_, w)| w.to_owned())).collect();
    assert_eq!(sent, ["do the long job", "queued request", "run forever", "do this instead"], "each message reached the CLI once, in order; the removed one never did");
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn the_coordinator_composer_queues_while_busy_and_cmd_enter_interrupts() {
    let rules = json!([
        {"when": {"role": "coordinator", "event_contains": "first question"}, "delay_ms": 400, "envelope": {"say": "First answer.", "actions": []}},
        coord("second question", "Second answer.", json!([])),
        {"when": {"role": "coordinator", "event_contains": "slow question"}, "delay_ms": 2000, "envelope": {"say": "Slow answer.", "actions": []}},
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
    key_enter(&mut rt, Mods { alt: true, ..Mods::default() });
    pump_until(&mut rt, 5.0, "two queued rows", |rt| keys_with(rt, "cqueue:", ":remove").len() == 2);
    assert!(inside(&rt, "composer-queue", &keys_with(&rt, "cqueue:", ":remove")[0]));
    assert!(!rt.state.view().unwrap().conv.iter().any(|e| e.text() == "second question"), "queued, not yet in the conversation");
    let drop = rt.state.view().unwrap().held.iter().find(|h| h.text == "drop me").unwrap().id;
    click(&mut rt, &format!("cqueue:{drop}:remove"));
    pump_until(&mut rt, 20.0, "both answers", |rt| screen_text(rt).contains("Second answer."));
    assert!(screen_text(&rt).contains("First answer.") && !has(&rt, "composer-queue"));
    assert!(!rt.state.view().unwrap().conv.iter().any(|e| e.text().contains("drop me")));

    // Cmd+Enter stops the coordinator's turn and sends.
    send_message(&mut rt, "slow question");
    pump_until(&mut rt, 10.0, "the slow turn", |rt| rt.state.view().unwrap().busy && screen_text(rt).contains("slow question"));
    type_in(&mut rt, "composer-input", "urgent question");
    key_enter(&mut rt, Mods { cmd: true, ..Mods::default() });
    pump_until(&mut rt, 8.0, "the urgent answer", |rt| screen_text(rt).contains("Urgent answer."));
    assert!(screen_text(&rt).contains("Stopped to send your next message."));
    assert!(!screen_text(&rt).contains("Slow answer."));
    loom_app::bridge::shutdown(&mut rt.state);
}

// ---- P4: per-turn checkpoints and revert -----------------------------------------------------

#[cfg(test)]
fn assert_conflict_and_chat_revert(rt: &mut rune::Runtime<loom_app::state::UiState>, dir: &std::path::Path) {
    let read = |rel: &str| std::fs::read_to_string(dir.join(rel)).ok();
    std::fs::write(dir.join("hand.txt"), "mine\n").expect("write hand.txt");
    reveal(rt, "checkpoint:2:revert");
    revert_via_menu(rt, 2, "both");
    pump_until(rt, 10.0, "the explanation", |rt| has(rt, "checkpoints-blocked"));
    let short = text_under(rt, "checkpoints-blocked");
    assert!(short.contains("Files changed outside this thread since its last turn. Commit or move them, then revert."), "{short}");
    assert!(!short.contains("hand.txt"), "the file names are behind Details");
    click(rt, "checkpoints-blocked-details");
    pump_until(rt, 5.0, "the details", |rt| has(rt, "checkpoints-blocked-more"));
    let why = text_under(rt, "checkpoints-blocked-more");
    assert!(why.contains("Nothing was reverted.") && why.contains("hand.txt") && why.contains("outside the thread"), "{why}");
    assert_eq!((read("hand.txt").as_deref(), read("a.txt").as_deref()), (Some("mine\n"), Some("two\n")));
    assert!(rt.state.view().expect("project view").transcripts["t-0001"].iter().any(|i| i.text().contains("Did turn two")));

    reveal(rt, "checkpoint:2:revert");
    revert_via_menu(rt, 2, "chat");
    pump_until(rt, 10.0, "chat reverted", |rt| !rt.state.view().expect("project view").transcripts["t-0001"].iter().any(|i| i.text().contains("Did turn two")));
    assert!(!has(rt, "checkpoints-blocked"));
    assert_eq!(read("hand.txt").as_deref(), Some("mine\n"));
    rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
    pump_until(rt, 5.0, "the sheet closed", |rt| rt.state.checkpoints.is_none() && !has(rt, "checkpoints-dialog") && has(rt, "thread-list"));
    pump_until(rt, 10.0, "the revert note", |rt| screen_text(rt).contains("Reverted chat to turn 1."));
    let shown = screen_text(rt);
    assert!(shown.contains("Did turn one") && shown.contains("Reverted chat to turn 1.") && shown.contains("fresh session"), "{shown}");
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
    pump_until(&mut rt, 20.0, "turn one", |rt| rt.state.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state.kind() == StateKind::ReadyForReview));
    click(&mut rt, "thread-card:t-0001");
    pump_until(&mut rt, 5.0, "the thread", |rt| has(rt, "thread-composer-input"));
    type_in(&mut rt, "thread-composer-input", "turn two");
    enter(&mut rt);
    pump_until(&mut rt, 20.0, "turn two", |rt| rt.state.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state.kind() == StateKind::ReadyForReview));
    let dir = std::path::PathBuf::from(rt.state.thread("t-0001").unwrap().cwd.clone());
    let read = |rel: &str| std::fs::read_to_string(dir.join(rel)).ok();

    click(&mut rt, "thread-menu");
    pump_until(&mut rt, 5.0, "three checkpoints counted", |rt| {
        let txt = text_under(rt, "thread-menu-checkpoints");
        txt.contains("Checkpoints") && txt.contains('3')
    });
    click(&mut rt, "thread-menu-checkpoints");
    pump_until(&mut rt, 5.0, "the sheet", |rt| has(rt, "checkpoints-dialog") && rt.state.open_menu.is_none());
    assert_eq!(text_under(&rt, "subtitle"), "Build it");
    pump_until(&mut rt, 5.0, "the list", |rt| has(rt, "checkpoint:3") && has(rt, "checkpoint:1"));
    let row = text_under(&rt, "checkpoint:3");
    assert!(row.contains("Turn 2") && row.contains("Did turn two") && row.contains("2 files changed") && (row.contains("ago") || row.contains("just now")), "{row}");
    assert!(text_under(&rt, "checkpoint:1").contains("Start"));
    assert!(has(&rt, "checkpoint:2:revert") && has(&rt, "checkpoint:3:revert") && !has(&rt, "checkpoint:1:revert") && !has(&rt, "checkpoint:2:files"));
    open_revert_menu(&mut rt, 2);
    for action in ["files", "chat", "both"] { assert!(has(&rt, &format!("checkpoint:2:{action}"))); }
    click(&mut rt, "checkpoint:2:revert");
    pump_until(&mut rt, 5.0, "the menu closed", |rt| rt.state.open_menu.is_none());

    revert_via_menu(&mut rt, 2, "files");
    pump_until(&mut rt, 10.0, "files reverted", |_| read("a.txt").as_deref() == Some("one\n") && read("b.txt").is_none());
    assert!(has(&rt, "checkpoints-dialog"));
    pump_until(&mut rt, 5.0, "the revert's own checkpoint", |rt| has(rt, "checkpoint:4") && text_under(rt, "checkpoint:4").contains("Before reverting files to turn 1"));
    assert!(text_under(&rt, "checkpoint:4").contains("Before a revert"));
    assert!(rt.state.view().unwrap().transcripts["t-0001"].iter().any(|i| i.text().contains("Did turn two")));
    revert_via_menu(&mut rt, 4, "files");
    pump_until(&mut rt, 10.0, "the revert undone", |_| read("a.txt").as_deref() == Some("two\n") && read("b.txt").is_some());

    assert_conflict_and_chat_revert(&mut rt, &dir);
    loom_app::bridge::shutdown(&mut rt.state);
}

// ---- P5: diff line annotation ----------------------------------------------------------------

fn assert_send_and_refresh_comments(rt: &mut rune::Runtime<loom_app::state::UiState>, f: &Fake) {
    click(rt, "review-send-comments");
    pump_until(rt, 20.0, "the thread addressed the feedback", |rt| rt.state.thread("t-0001").is_some_and(|t| t.last_report == "Addressed the feedback"));
    let sent: Vec<String> = f.sent_texts().into_iter().filter(|l| l.contains("Review feedback on your changes")).collect();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("1 comment on the diff") && sent[0].contains("1. a.txt:2 (`two`)") && sent[0].contains("Say why two comes after one."), "{}", sent[0]);
    assert!(!sent[0].contains("Three is fine."), "the resolved comment stayed home");
    pump_until(rt, 5.0, "the sent mark", |rt| text_under(rt, "review-comments-count") == "1 open comment · 1 resolved · 1 sent");
    assert!(has(rt, "comment:1") && text_under(rt, "comment:1").contains("sent to the thread") && text_under(rt, "comment:1").contains("Open"));
    assert!(text_under(rt, "review-send-comments").contains("Send comments") && !text_under(rt, "review-send-comments").contains('('));
    click(rt, "review-menu");
    pump_until(rt, 5.0, "overflow menu", |rt| has(rt, "review-refresh"));
    click(rt, "review-refresh");
    pump_until(rt, 10.0, "the refreshed diff", |rt| screen_text(rt).contains("two, explained"));
    assert!(has(rt, "comment:1"), "sent comments remain visible in the diff");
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
    pump_until(&mut rt, 20.0, "turn one", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::ReadyForReview));
    click(&mut rt, "thread-card:t-0001");
    pump_until(&mut rt, 5.0, "the thread", |rt| has(rt, "thread-review"));
    click(&mut rt, "thread-review");
    pump_until(&mut rt, 10.0, "the review page", |rt| has(rt, "review-diff") && has(rt, "review-merge"));
    assert!(!has(&rt, "review-comments") && !has(&rt, "comment-draft"));

    click(&mut rt, "diff-comment:0:2");
    pump_until(&mut rt, 5.0, "the comment composer", |rt| has(rt, "comment-draft-input"));
    assert_eq!(rt.state.comment_draft.as_ref().map(|d| (d.path.as_str(), d.side, d.line, d.line_text.as_str())), Some(("a.txt", loom_core::comments::Side::New, 2, "two")));
    click(&mut rt, "comment-draft-input");
    type_text(&mut rt, "Say why two comes after one.");
    click(&mut rt, "comment-draft-save");
    pump_until(&mut rt, 5.0, "the saved comment inline in the diff", |rt| has(rt, "comment:1") && !has(rt, "comment-draft"));
    assert!(inside(&rt, "review-diff", "comment:1"));
    assert!(text_under(&rt, "comment:1").contains("Say why two comes after one.") && text_under(&rt, "comment:1").contains("Open"));
    assert_eq!(text_under(&rt, "review-comments-count"), "1 open comment");
    let (line, card) = (rt.elements().into_iter().find(|e| e.path.ends_with(".n2/line")).unwrap(), rt.elements().into_iter().find(|e| e.key.as_deref() == Some("comment:1")).unwrap());
    assert!(card.rect[1] >= line.rect[1] + line.rect[3] - 1.0 && card.rect[1] < line.rect[1] + line.rect[3] + 40.0);

    click(&mut rt, "diff-comment:0:3");
    pump_until(&mut rt, 5.0, "the composer again", |rt| has(rt, "comment-draft-input"));
    click(&mut rt, "comment-draft-input");
    type_text(&mut rt, "Three is fine.");
    enter(&mut rt);
    pump_until(&mut rt, 5.0, "two comments", |rt| has(rt, "comment:2"));
    assert_eq!(text_under(&rt, "review-comments-count"), "2 open comments");
    assert!(text_under(&rt, "review-send-comments").contains("Send comments (2)"));
    click(&mut rt, "diff-comment:0:1");
    pump_until(&mut rt, 5.0, "a third composer", |rt| has(rt, "comment-draft-input"));
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "comment-draft") && rt.state.screen == loom_app::state::Screen::Review);

    click(&mut rt, "comment:2:resolve");
    pump_until(&mut rt, 5.0, "one resolved", |rt| text_under(rt, "review-comments-count") == "1 open comment · 1 resolved");
    assert!(text_under(&rt, "comment:2").contains("Resolved") && text_under(&rt, "comment:2").contains("Reopen"));
    assert!(text_under(&rt, "review-send-comments").contains("Send comments (1)"));

    assert_send_and_refresh_comments(&mut rt, &f);
    loom_app::bridge::shutdown(&mut rt.state);
}
