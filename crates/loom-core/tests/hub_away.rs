//! Hold-while-away and report batching: results wait while the person is away and come back as
//! one catch-up; while they are present, results batch behind threads still working, except a
//! thread that needs them.

mod common;
use common::*;
use loom_core::model::StateKind::*;
use serde_json::json;
use std::time::Duration;

const REPORTS: &str = "<event type=\"thread_reports\">";
const CATCH_UP: &str = "<event type=\"catch_up\">";

fn report_prompts(h: &H) -> Vec<String> {
    h.coordinator_prompts().into_iter().filter(|p| p.contains(REPORTS) || p.contains(CATCH_UP)).collect()
}

#[test]
fn results_wait_while_away_and_come_back_as_one_catch_up() {
    let rules = json!([
        {"when": {"role": "coordinator", "event": "catch_up"}, "envelope": {"say": "Welcome back. Alpha is done; Beta has a question.", "actions": []}},
        coord("kick off", "Started two.", json!([start("Alpha", "do alpha"), start("Beta", "do beta")])),
        quiet_reports(),
        thread_rule("do alpha", json!([{"text": "working", "delay_ms": 800}, {"report": {"status": "done", "summary": "alpha finished"}}])),
        thread_rule("do beta", json!([{"text": "working", "delay_ms": 800}, {"report": {"status": "needs_input", "summary": "beta stuck", "question": "Which port?"}}])),
    ]);
    let mut h = H::with_presence("away-hold", rules, |_| {});
    h.send("kick off");
    h.wait("threads started", 15.0, |h| h.threads().len() == 2);
    // The person walks away while both threads work.
    h.away(31 * 60);
    h.wait("both finished", 20.0, |h| h.state("t-0001") == Some(Idle) && h.state("t-0002") == Some(WaitingOnYou));
    // Thread states still update at once; only the coordinator's messages are held.
    std::thread::sleep(Duration::from_millis(450));
    h.drain();
    assert!(report_prompts(&h).is_empty(), "nothing goes to the coordinator while the person is away");
    assert!(h.home.join("projects/demo/coordinator/pending_reports.json").exists(), "held results are on disk");

    h.back();
    h.wait("catch-up", 15.0, |h| h.conv_has("coordinator", "Welcome back"));
    let prompts = report_prompts(&h);
    assert_eq!(prompts.len(), 1, "one catch-up, not one message per thread: {prompts:?}");
    let p = &prompts[0];
    assert!(p.contains(CATCH_UP) && p.contains("away for 31m"), "{p}");
    assert!(p.contains("alpha finished") && p.contains("Which port?"), "{p}");
    assert!(!h.home.join("projects/demo/coordinator/pending_reports.json").exists());
}

#[test]
fn held_results_survive_a_restart() {
    let rules = json!([
        {"when": {"role": "coordinator", "event": "catch_up"}, "envelope": {"say": "Caught up.", "actions": []}},
        coord("kick off", "Started.", json!([start("Job", "do job")])),
        quiet_reports(),
        thread_rule("do job", json!([{"text": "working", "delay_ms": 500}, {"report": {"status": "done", "summary": "job done"}}])),
    ]);
    let mut h = H::with_presence("away-restart", rules, |_| {});
    h.send("kick off");
    h.wait("thread started", 15.0, |h| h.threads().len() == 1);
    h.away(45 * 60);
    h.wait("thread done", 20.0, |h| h.state("t-0001") == Some(Idle));
    h.wait("held on disk", 5.0, |h| h.home.join("projects/demo/coordinator/pending_reports.json").exists());
    h.restart();
    h.back();
    h.wait("report after restart", 15.0, |h| report_prompts(h).iter().any(|p| p.contains("job done")));
}

#[test]
fn a_finished_thread_waits_for_the_others_still_working() {
    let rules = json!([
        coord("kick off", "Started two.", json!([start("Fast", "do fast"), start("Slow", "do slow")])),
        quiet_reports(),
        thread_rule("do fast", json!([{"report": {"status": "done", "summary": "fast finished"}}])),
        thread_rule("do slow", json!([{"text": "working", "delay_ms": 800}, {"report": {"status": "done", "summary": "slow finished"}}])),
    ]);
    let mut h = H::with_presence("batch", rules, |_| {});
    h.send("kick off");
    h.wait("fast done", 15.0, |h| h.state("t-0001") == Some(Idle));
    h.wait("slow done", 20.0, |h| h.state("t-0002") == Some(Idle));
    h.wait("batched report", 10.0, |h| !report_prompts(h).is_empty());
    let prompts = report_prompts(&h);
    assert_eq!(prompts.len(), 1, "one report turn for both: {prompts:?}");
    assert!(prompts[0].contains("fast finished") && prompts[0].contains("slow finished"));
}

#[test]
fn a_thread_that_needs_the_person_is_not_held_behind_a_batch() {
    let rules = json!([
        coord("kick off", "Started two.", json!([start("Asker", "do ask"), start("Slow", "do slow")])),
        quiet_reports(),
        thread_rule("do ask", json!([{"report": {"status": "needs_input", "summary": "need a decision", "question": "Postgres or SQLite?"}}])),
        thread_rule("do slow", json!([{"text": "working", "delay_ms": 1500}, {"report": {"status": "done", "summary": "slow finished"}}])),
    ]);
    let mut h = H::with_presence("urgent", rules, |_| {});
    h.send("kick off");
    h.wait("question reported", 15.0, |h| report_prompts(h).iter().any(|p| p.contains("Postgres or SQLite?")));
    // Slow has not finished (it may still be preparing its worktree on a loaded machine): the
    // question did not wait for the batch.
    assert!(matches!(h.state("t-0002"), Some(Working | Queued)), "the question went through while the other thread still worked: {}", h.dump());
}

#[test]
fn without_a_probe_nothing_is_ever_held() {
    let rules = json!([
        coord("kick off", "Started.", json!([start("Job", "do job")])),
        quiet_reports(),
        thread_rule("do job", json!([{"report": {"status": "done", "summary": "job done"}}])),
    ]);
    let mut h = H::new("no-probe", rules);
    h.send("kick off");
    h.wait("thread started", 15.0, |h| h.threads().len() == 1);
    h.advance(3 * 3600);
    h.wait("report", 15.0, |h| report_prompts(h).iter().any(|p| p.contains(REPORTS) && p.contains("job done")));
}

#[test]
fn quiet_reports_and_user_driven_turns_do_not_wake_coordinator_and_identical_failures_merge() {
    use loom_core::hub::Command;
    // 1. Quiet thread: completing a turn does not wake the Coordinator, and its summary arrives
    //    as a quiet note prepended to the Coordinator's next user message.
    let rules = json!([
        coord("start quiet", "Started.", json!([start("Poller", "poll once")])),
        coord("hello coord", "Hello back.", json!([])),
        quiet_reports(),
        thread_rule("poll once", json!([{"report": {"status": "done", "summary": "quiet poll finished"}}])),
        thread_rule("user tweak", json!([{"report": {"status": "done", "summary": "tweaked padding directly"}}])),
    ]);
    let mut h = H::new("checkin-quiet", rules);
    h.send("start quiet");
    h.wait("thread exists", 15.0, |h| h.thread("t-0001").is_some());
    h.cmd(Command::SetThreadQuiet { slug: "demo".into(), tid: "t-0001".into(), quiet: true });
    h.wait("poll finished", 20.0, |h| h.state("t-0001") == Some(Idle) && h.thread("t-0001").unwrap().quiet);
    std::thread::sleep(Duration::from_millis(450));
    h.drain();
    assert!(report_prompts(&h).is_empty(), "quiet thread does not wake coordinator on Done: {:?}", report_prompts(&h));

    // Next user message to Coordinator receives the quiet note prepended to its prompt.
    h.send("hello coord");
    h.wait("coord replied", 15.0, |h| h.conv_has("coordinator", "Hello back."));
    let last_prompt = h.coordinator_prompts().last().cloned().unwrap_or_default();
    assert!(last_prompt.contains("quiet poll finished"), "quiet note carried on next coordinator turn: {last_prompt}");

    // 2. User-driven turn on a non-quiet thread does not wake Coordinator.
    h.cmd(Command::SetThreadQuiet { slug: "demo".into(), tid: "t-0001".into(), quiet: false });
    h.wait("unquieted", 5.0, |h| !h.thread("t-0001").unwrap().quiet);
    let before = report_prompts(&h).len();
    h.send_thread("t-0001", "user tweak");
    h.wait("turn 2 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state.kind() == Idle));
    std::thread::sleep(Duration::from_millis(450));
    h.drain();
    assert_eq!(report_prompts(&h).len(), before, "user-driven turn does not wake coordinator");

    // 3. Two threads failing with the same error while away merge into one catch-up line.
    let fail_rules = json!([
        {"when": {"role": "coordinator", "event": "catch_up"}, "envelope": {"say": "Caught up on failures.", "actions": []}},
        coord("two fail", "Started two.", json!([start("Alpha", "fail a"), start("Beta", "fail b")])),
        quiet_reports(),
        thread_rule("fail a", json!([{"text": "x", "delay_ms": 800}, {"result_error": "sidecar crashed: connection refused"}])),
        thread_rule("fail b", json!([{"text": "x", "delay_ms": 800}, {"result_error": "sidecar crashed: connection refused"}])),
    ]);
    let mut hf = H::with_presence("checkin-merge-fail", fail_rules, |_| {});
    hf.send("two fail");
    hf.wait("two threads", 15.0, |h| h.threads().len() == 2);
    hf.away(31 * 60);
    hf.wait("both failed", 20.0, |h| h.state("t-0001") == Some(Failed) && h.state("t-0002") == Some(Failed));
    hf.wait("pending saved while away", 5.0, |h| h.home.join("projects/demo/coordinator/pending_reports.json").exists());
    hf.back();
    hf.wait("catch-up", 15.0, |h| h.conv_has("coordinator", "Caught up on failures."));
    let catchup = report_prompts(&hf).pop().unwrap();
    assert!(catchup.contains("Threads t-0001 \"Alpha\" and t-0002 \"Beta\" failed: sidecar crashed: connection refused"), "{catchup}");
}

#[test]
fn decision_answers_still_report_flags_clear_on_stop_and_fail_and_quiet_notes_survive_restart() {
    use loom_core::hub::Command;
    // 1. Picking a decision option (and replying in words to a decision card) still reports the finished work.
    let card = json!({"status": "needs_input", "summary": "Need choice", "question": "Which DB?", "options": [{"label": "Postgres"}, {"label": "SQLite"}]});
    let rules = json!([
        coord("pick db", "Started.", json!([start("DB", "ask db")])),
        quiet_reports(),
        thread_rule("ask db", json!([{"report": card}])),
        thread_rule("Picked option 1", json!([{"report": {"status": "done", "summary": "Configured Postgres"}}])),
    ]);
    let mut h = H::new("checkin-decision", rules);
    h.send("pick db");
    h.wait("decision open", 20.0, |h| h.state("t-0001") == Some(WaitingOnYou));
    let n = h.transcript("t-0001").into_iter().rev().find(|i| i.kind() == "report").unwrap().n;
    h.cmd(Command::AnswerDecision { slug: "demo".into(), tid: "t-0001".into(), n, pick: 0 });
    h.wait("finished after decision pick", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state.kind() == Idle));
    h.wait("coordinator received report after decision pick", 15.0, |h| report_prompts(h).iter().any(|p| p.contains("Configured Postgres")));

    // 2. Flags clear after Fail and Stop so a subsequent Resume still reports normally.
    let rules2 = json!([
        coord("start", "Started.", json!([start("Flaky", "first ok")])),
        quiet_reports(),
        thread_rule("first ok", json!([{"report": {"status": "done", "summary": "first done"}}])),
        thread_rule("user break", json!([{"result_error": "boom"}])),
        thread_rule("Your last turn failed", json!([{"report": {"status": "done", "summary": "recovered after fail"}}])),
    ]);
    let mut h2 = H::new("checkin-clear-flags", rules2);
    h2.send("start");
    h2.wait("first done", 20.0, |h| h2_done(h, 1));
    h2.send_thread("t-0001", "user break");
    h2.wait("failed", 20.0, |h| h.state("t-0001") == Some(Failed));
    assert!(!h2.thread("t-0001").unwrap().user_driven, "user_driven cleared on Fail");
    h2.cmd(Command::ResumeThread { slug: "demo".into(), tid: "t-0001".into() });
    h2.wait("recovered", 20.0, |h| h2_done(h, 3));
    h2.wait("coordinator got report after resume", 15.0, |h| report_prompts(h).iter().any(|p| p.contains("recovered after fail")));

    // 3. Quiet notes persist to disk and survive a hub restart (and a failed coordinator turn).
    let rules3 = json!([
        coord("start quiet", "Started.", json!([start("Poller", "poll once")])),
        coord("after restart", "Got your notes.", json!([])),
        quiet_reports(),
        thread_rule("poll once", json!([{"report": {"status": "done", "summary": "persisted quiet update"}}])),
    ]);
    let mut h3 = H::new("checkin-quiet-restart", rules3);
    h3.send("start quiet");
    h3.wait("thread exists", 15.0, |h| h.thread("t-0001").is_some());
    h3.cmd(Command::SetThreadQuiet { slug: "demo".into(), tid: "t-0001".into(), quiet: true });
    h3.wait("quiet poll done", 20.0, |h| h.state("t-0001") == Some(Idle));
    h3.wait("quiet notes saved to disk", 10.0, |h| h.home.join("projects/demo/coordinator/quiet_notes.json").exists());
    h3.restart();
    h3.send("after restart");
    h3.wait("coord replied after restart", 15.0, |h| h.conv_has("coordinator", "Got your notes."));
    let last = h3.coordinator_prompts().last().cloned().unwrap_or_default();
    assert!(last.contains("persisted quiet update"), "quiet notes survived restart: {last}");
    assert!(!h3.home.join("projects/demo/coordinator/quiet_notes.json").exists(), "quiet notes cleared after successful turn");
}

fn h2_done(h: &H, turns: u32) -> bool {
    h.thread("t-0001").is_some_and(|t| t.turns == turns && t.state.kind() == Idle)
}

#[test]
fn harness_issues_persist_to_friction_jsonl_and_appear_in_catch_up() {
    let rules = json!([
        {"when": {"role": "coordinator", "event": "catch_up"}, "envelope": {"say": "Welcome back. Alpha finished and logged one harness issue.", "actions": []}},
        coord("kick off", "Started.", json!([start("Alpha", "do alpha")])),
        quiet_reports(),
        thread_rule("do alpha", json!([
            {"text": "working", "delay_ms": 500},
            {"report": {
                "status": "done",
                "summary": "alpha finished",
                "harness_issues": [
                    {"what": "gate lock timed out", "evidence": "slot 0 held 60s"}
                ]
            }}
        ])),
    ]);
    let mut h = H::with_presence("away-friction", rules, |_| {});
    h.send("kick off");
    h.wait("thread started", 15.0, |h| h.threads().len() == 1);
    h.away(31 * 60);
    h.wait("thread done", 20.0, |h| h.state("t-0001") == Some(Idle));

    // Persisted to projects/demo/friction.jsonl and queued for catch_up.
    let store = loom_core::store::Store::new(&h.home);
    let entries = store.friction("demo");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].thread, "t-0001");
    assert_eq!(entries[0].turn, 1);
    assert_eq!(entries[0].what, "gate lock timed out");
    assert_eq!(entries[0].evidence, "slot 0 held 60s");
    assert!(h.home.join("projects/demo/coordinator/pending_friction.json").exists());

    // Returning triggers catch_up mentioning the new friction entry and clears the pending queue.
    h.back();
    h.wait("catch-up", 15.0, |h| h.conv_has("coordinator", "Welcome back"));
    let prompts = report_prompts(&h);
    assert_eq!(prompts.len(), 1);
    let p = &prompts[0];
    assert!(p.contains(CATCH_UP), "{p}");
    assert!(p.contains("New harness issues logged to friction.jsonl (1 new):"), "{p}");
    assert!(p.contains("t-0001: gate lock timed out (evidence: slot 0 held 60s)"), "{p}");
    assert!(!h.home.join("projects/demo/coordinator/pending_friction.json").exists());
}

#[test]
fn pending_friction_survives_failed_catch_up_until_turn_succeeds() {
    let rules = json!([
        {"when": {"role": "coordinator", "event": "catch_up"}, "result_error": "transient outage"},
        coord("kick off", "Started.", json!([start("Alpha", "do alpha")])),
        quiet_reports(),
        thread_rule("do alpha", json!([
            {"text": "working", "delay_ms": 500},
            {"report": {
                "status": "done",
                "summary": "alpha finished",
                "harness_issues": [
                    {"what": "sandbox blocked socket", "evidence": "EPERM"}
                ]
            }}
        ])),
    ]);
    let mut h = H::with_presence("away-friction-fail", rules, |_| {});
    h.send("kick off");
    h.wait("thread started", 15.0, |h| h.threads().len() == 1);
    h.away(31 * 60);
    h.wait("thread done", 20.0, |h| h.state("t-0001") == Some(Idle));
    assert!(h.home.join("projects/demo/coordinator/pending_friction.json").exists());

    // Return triggers catch_up which fails both attempts; pending_friction.json must stay intact.
    h.back();
    h.wait("catch-up failed", 15.0, |h| report_prompts(h).len() >= 2 && h.conv_has("system", "couldn't handle the catch-up summary"));
    assert!(
        h.home.join("projects/demo/coordinator/pending_friction.json").exists(),
        "pending_friction must not be drained when catch_up fails"
    );
}
