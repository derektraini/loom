//! L2 routing: answered in place, new thread, existing thread, several threads, suggestions,
//! and the safety contracts around dispatch (amendment A1) and failure (amendment A4).

mod common;
use common::*;
use loom_core::hub::{Command, Route};
use loom_core::model::ThreadState::*;
use serde_json::json;

#[test]
fn a_quick_question_is_answered_in_place_with_no_thread() {
    let mut h = H::new("quick", json!([coord("2+2", "4", json!([]))]));
    h.send("What is 2+2?");
    h.wait("the answer", 10.0, |h| h.conv_has("coordinator", "4"));
    let conv = h.conv();
    assert_eq!(conv.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), ["user", "coordinator"]);
    assert!(h.threads().is_empty(), "a quick question starts no thread");
    // The coordinator ran isolated and structured: read-only tools, no user settings, a schema.
    let call = &h.calls()[0];
    let argv: Vec<&str> = call["argv"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
    assert!(argv.contains(&"--json-schema"), "{argv:?}");
    assert!(argv.windows(2).any(|w| w[0] == "--model" && w[1] == "haiku"));
    assert_eq!(call["env"]["LOOM_ROLE"], "coordinator");
    let prompt = call["prompt"].as_str().unwrap();
    assert!(prompt.contains("<event type=\"user_message\">") && prompt.contains("What is 2+2?"));
    // Usage truth: one coordinator row with the turn's own token counts.
    h.wait("usage row", 5.0, |h| h.usage().len() == 1);
    let u = &h.usage()[0];
    assert_eq!((u.scope.as_str(), u.input, u.output, u.cache_read, u.cache_write), ("coordinator", 100, 20, 1000, 50));
    assert_eq!(u.cost_usd, Some(0.0005));
    // The turn journal records the prompt and what was executed.
    let journal = h.home.join("projects/demo/coordinator/turns/00001.json");
    h.wait("turn journal completed", 5.0, |_| std::fs::read_to_string(&journal).is_ok_and(|s| s.contains("\"state\": \"done\"")));
}

#[test]
fn new_work_becomes_a_thread_with_its_own_worktree_and_branch() {
    let mut h = H::new("newwork", json!([coord("flaky login", "Started **Fix flaky login**.", json!([start("Fix flaky login", "do the work: fix the flaky login test")])), quiet_reports(), thread_rule("do the work", work_script("fix.txt", "Fixed the login test"))]));
    h.send("The flaky login test needs fixing");
    h.wait("thread ready for review", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let t = h.thread("t-0001").unwrap();
    assert_eq!(t.title, "Fix flaky login");
    assert_eq!(t.branch.as_deref(), Some("loom/demo/t-0001-fix-flaky-login"));
    assert!(t.base_oid.is_some(), "the base was pinned to a commit");
    assert_eq!((t.git.ahead, t.git.dirty), (1, false));
    assert_eq!(t.last_report, "Fixed the login test");
    // The commit is on the thread's branch in its own worktree, not in the main checkout.
    let wt = std::path::PathBuf::from(&t.cwd);
    assert!(wt.join("fix.txt").exists() && !h.repo.join("fix.txt").exists());
    assert_eq!(git(&wt, &["rev-parse", "--abbrev-ref", "HEAD"]), "loom/demo/t-0001-fix-flaky-login");
    assert_eq!(git(&h.repo, &["rev-parse", "--abbrev-ref", "HEAD"]), "main");
    // The conversation shows the reply and a card for the thread.
    let kinds: Vec<String> = h.conv().iter().map(|e| e.kind.clone()).collect();
    assert_eq!(kinds, ["user", "coordinator", "thread_card"]);
    assert_eq!(h.conv()[2].thread.as_deref(), Some("t-0001"));
    // The worker got the brief, the report contract and its environment.
    let call = &h.thread_calls("t-0001")[0];
    assert_eq!(call["env"]["LOOM_ROLE"], "thread");
    assert!(call["env"]["LOOM_OUTBOX"].as_str().unwrap().ends_with("threads/t-0001/outbox"));
    assert_eq!(std::fs::canonicalize(call["cwd"].as_str().unwrap()).unwrap(), std::fs::canonicalize(&wt).unwrap());
    let brief = std::fs::read_to_string(h.home.join("projects/demo/threads/t-0001/brief.md")).unwrap();
    assert!(brief.contains("loom-report") && brief.contains("Never push") && brief.contains("Test goal"));
    // The report came back to the coordinator as one batched event.
    h.wait("report turn", 10.0, |h| h.coordinator_prompts().iter().any(|p| p.contains("<event type=\"thread_reports\">") && p.contains("Fixed the login test")));
    // The transcript is the thread view's source of truth.
    let tr = h.transcript("t-0001");
    assert_eq!(tr[0].kind, "user");
    assert_eq!(tr[0].status, "sent");
    assert!(tr.iter().any(|i| i.kind == "report" && i.status == "done"));
    assert!(!tr.iter().any(|i| i.text.contains("loom-report")), "the report block is stripped from shown text");
}

#[test]
fn a_follow_up_goes_to_the_existing_thread_and_resumes_the_same_session() {
    let rules = json!([
        // Rules match the whole prompt (history included), so the later message's rule goes first.
        coord("also add", "Sent to **Fix flaky login**.", json!([{"type": "send_to_thread", "thread": "t-0001", "message": "also add a newline test"}])),
        coord("flaky login", "Started.", json!([start("Fix flaky login", "do the work")])),
        quiet_reports(),
        thread_rule("also add", work_script("more.txt", "Added the newline test")),
        thread_rule("do the work", work_script("fix.txt", "Fixed")),
    ]);
    // No idle grace: the process is closed after each turn, so the follow-up must respawn.
    let mut h = H::with_config("followup", rules, |c| c.idle_grace_secs = 0);
    h.send("fix the flaky login test");
    h.wait("first turn", 20.0, |h| h.state("t-0001") == Some(ReadyForReview) && h.thread("t-0001").unwrap().turns == 1);
    h.wait("process closed after the turn", 10.0, |h| h.thread_calls("t-0001").len() == 1);
    std::thread::sleep(std::time::Duration::from_millis(300));
    h.send("also add a trailing newline test");
    h.wait("second turn", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state == ReadyForReview));
    assert_eq!(h.threads().len(), 1, "the follow-up reused the thread");
    let calls = h.thread_calls("t-0001");
    assert_eq!(calls.len(), 2);
    let sid = h.thread("t-0001").unwrap().native_session_id;
    let argv = |i: usize| -> Vec<String> { calls[i]["argv"].as_array().unwrap().iter().filter_map(|v| v.as_str().map(str::to_owned)).collect() };
    assert!(argv(0).windows(2).any(|w| w[0] == "--session-id" && w[1] == sid));
    assert!(argv(1).windows(2).any(|w| w[0] == "--resume" && w[1] == sid), "{:?}", argv(1));
    assert_eq!(h.thread("t-0001").unwrap().git.ahead, 2);
    // Usage truth across the respawn: the CLI reported cumulative 0.001 then 0.002.
    let thread_rows: Vec<_> = h.usage().into_iter().filter(|r| r.scope == "thread").collect();
    assert_eq!(thread_rows.len(), 2);
    for r in &thread_rows {
        assert!((r.cost_usd.unwrap() - 0.001).abs() < 1e-9, "each turn costs its delta, not the running total: {:?}", r.cost_usd);
    }
    assert!((h.thread("t-0001").unwrap().cost_checkpoint_usd - 0.002).abs() < 1e-9);
}

#[test]
fn the_thread_composer_bypasses_the_coordinator() {
    let mut h = H::new("direct", json!([coord("start", "ok", json!([start("Task", "first job")])), quiet_reports(), thread_rule("first job", work_script("a.txt", "A done")), thread_rule("direct message", work_script("b.txt", "B done"))]));
    h.send("start it");
    h.wait("first turn", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1));
    h.settle();
    let before = h.coordinator_prompts().len();
    h.send_thread("t-0001", "direct message to the thread");
    h.wait("second turn", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2));
    // Same live process (within the idle grace), and no coordinator turn carried the user's text.
    assert_eq!(h.thread_calls("t-0001").len(), 1, "an idle process inside its grace period is reused");
    h.settle();
    let prompts = h.coordinator_prompts();
    assert!(!prompts[before..].iter().any(|p| p.contains("<event type=\"user_message\">") && p.contains("direct message to the thread")));
    assert!(!h.conv_has("user", "direct message"), "thread messages are not conversation entries");
}

#[test]
fn several_tasks_become_several_threads_and_the_cap_queues_the_rest() {
    let slow = json!([{"text": "busy", "repeat": 60, "delay_ms": 10}, {"report": {"status": "done", "summary": "done"}}]);
    let rules = json!([coord("three tasks", "Started three.", json!([start("Task A", "job a"), start("Task B", "job b"), start("Task C", "job c")])), quiet_reports(), thread_rule("job", slow)]);
    let mut h = H::new("cap", rules);
    h.send("here are three tasks");
    h.wait("three threads exist", 10.0, |h| h.threads().len() == 3);
    h.wait("two working, one queued", 10.0, |h| {
        let s: Vec<_> = h.threads().iter().map(|t| t.state).collect();
        s.iter().filter(|x| **x == Working).count() == 2 && s.iter().filter(|x| **x == Queued).count() == 1
    });
    assert_eq!(h.state("t-0003"), Some(Queued), "the third thread waits for a slot");
    assert_eq!(h.calls().iter().filter(|c| c["role"] == "thread").count(), 2, "only two worker processes exist");
    assert_eq!(h.transcript("t-0003")[0].status, "pending");
    h.wait("the queued thread ran after a slot freed", 30.0, |h| h.threads().iter().all(|t| t.turns == 1));
    // Distinct worktrees and branches, no cross-talk.
    let cwds: std::collections::HashSet<String> = h.threads().iter().map(|t| t.cwd.clone()).collect();
    let branches: std::collections::HashSet<String> = h.threads().iter().filter_map(|t| t.branch.clone()).collect();
    assert_eq!((cwds.len(), branches.len()), (3, 3));
}

#[test]
fn require_go_ahead_turns_starts_into_suggestions_and_start_all_runs_them() {
    let rules = json!([coord("two things", "Here is my plan.", json!([start("One", "job one"), start("Two", "job two")])), quiet_reports(), thread_rule("job", work_script("x.txt", "ok"))]);
    let mut h = H::new("goahead", rules);
    h.cmd(Command::UpdateProject { slug: "demo".into(), patch: loom_core::hub::ProjectPatch { require_go_ahead: Some(true), ..Default::default() } });
    h.wait("setting saved", 5.0, |h| h.project().require_go_ahead);
    h.send("do these two things");
    h.wait("two suggestion cards", 10.0, |h| h.conv().iter().filter(|e| e.kind == "suggestions").count() == 2);
    assert!(h.threads().is_empty(), "nothing starts without the go-ahead");
    for e in h.conv().iter().filter(|e| e.kind == "suggestions") {
        h.cmd(Command::StartSuggestion { slug: "demo".into(), entry: e.n, index: None });
    }
    h.wait("both started", 20.0, |h| h.threads().len() == 2 && h.threads().iter().all(|t| t.turns == 1));
    assert!(h.conv().iter().filter(|e| e.kind == "suggestions").all(|e| e.status == "started" && e.items[0].started.is_some()));
    assert!(h.threads().iter().all(|t| t.origin == "suggestion"));
    // Starting again is a no-op: an item starts once.
    let n = h.conv().iter().find(|e| e.kind == "suggestions").unwrap().n;
    h.cmd(Command::StartSuggestion { slug: "demo".into(), entry: n, index: Some(0) });
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(h.threads().len(), 2);
}

#[test]
fn a_thread_report_can_never_start_more_threads_by_itself() {
    // The report-turn guard: a runaway coordinator that answers every report with start_thread.
    let rules = json!([
        coord("kick off", "Started.", json!([start("First", "job first")])),
        {"when": {"role": "coordinator", "event": "thread_reports"}, "envelope": {"say": "More work!", "actions": [start("Follow-up", "job follow-up"), start("Another", "job another")]}},
        thread_rule("job", work_script("x.txt", "ok")),
    ]);
    let mut h = H::new("guard", rules);
    h.send("kick off");
    h.wait("the report turn ran", 20.0, |h| h.conv_has("coordinator", "More work!"));
    h.settle();
    assert_eq!(h.threads().len(), 1, "report turns cannot spawn threads");
    let sug: Vec<_> = h.conv().into_iter().filter(|e| e.kind == "suggestions").collect();
    assert_eq!(sug.len(), 2);
    assert!(sug[0].text.contains("go-ahead"));
}

#[test]
fn the_same_action_is_never_dispatched_twice() {
    let rules = json!([coord("flaky login", "Started.", json!([start("Fix flaky login", "do the work")])), quiet_reports(), thread_rule("do the work", work_script("f.txt", "ok"))]);
    let mut h = H::new("idem", rules);
    // The ledger already holds this message's first action (as if it had been dispatched before).
    std::fs::write(h.home.join("projects/demo/dispatch.jsonl"), "{\"key\":\"m-1/0/0\",\"action\":\"start_thread\",\"state\":\"done\",\"detail\":\"started t-0001\",\"ts\":1}\n").unwrap();
    h.send("fix the flaky login test");
    h.wait("the reply", 10.0, |h| h.conv_has("coordinator", "Started."));
    h.settle();
    assert!(h.threads().is_empty(), "a key already in the ledger is skipped");
    let turn: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(h.home.join("projects/demo/coordinator/turns/00001.json")).unwrap()).unwrap();
    assert!(turn["executed"][0]["result"].as_str().unwrap().contains("already dispatched"));
}

#[test]
fn invalid_actions_become_notes_not_crashes() {
    let rules = json!([coord("bad", "Trying.", json!([
        {"type": "start_thread", "title": "Evil", "prompt": "x", "repo": "/etc"},
        {"type": "send_to_thread", "thread": "t-9999", "message": "hello"},
        {"type": "launch_missiles"},
        {"type": "set_setting", "key": "max_parallel_threads", "value": 50}
    ]))]);
    let mut h = H::new("invalid", rules);
    h.send("do something bad");
    h.wait("notes", 10.0, |h| h.conv().iter().filter(|e| e.kind == "system").count() >= 3);
    assert!(h.threads().is_empty());
    assert!(h.conv_has("system", "not one of this project's repositories"));
    assert!(h.conv_has("system", "t-9999"));
    assert!(h.conv_has("system", "launch_missiles"));
    assert_eq!(h.project().max_parallel_threads, 2, "the cap is clamped to the hard ceiling");
}

#[test]
fn an_unusable_reply_is_repaired_once_then_degrades_to_the_manual_chooser() {
    let rules = json!([{"when": {"role": "coordinator", "contains": "gibberish"}, "text": "I refuse to speak JSON."}, quiet_reports(), thread_rule("gibberish", work_script("g.txt", "handled"))]);
    let mut h = H::new("chooser", rules);
    h.send("please handle gibberish");
    h.wait("the chooser", 15.0, |h| h.conv().iter().any(|e| e.kind == "route_choice"));
    let prompts = h.coordinator_prompts();
    assert_eq!(prompts.len(), 2, "exactly one repair attempt");
    assert!(prompts[1].contains("<event type=\"repair\">") && prompts[1].contains("please handle gibberish"));
    let rc = h.conv().into_iter().find(|e| e.kind == "route_choice").unwrap();
    assert_eq!((rc.text.as_str(), rc.status.as_str()), ("please handle gibberish", "open"), "the user's text is intact");
    h.drain();
    assert!(h.events.iter().any(|e| matches!(e, loom_core::hub::UiEvent::CoordState { stuck: Some(_), .. })), "the UI is told replies are not getting through");
    // The user routes it by hand: a new thread with the original text as its prompt.
    h.cmd(Command::RouteChoice { slug: "demo".into(), entry: rc.n, choice: Route::NewThread });
    h.wait("the thread ran", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1));
    assert_eq!(h.transcript("t-0001")[0].text, "please handle gibberish");
    assert_eq!(h.conv().iter().find(|e| e.kind == "route_choice").unwrap().status, "new_thread");
}

#[test]
fn is_error_beats_success_and_a_fenced_reply_still_works() {
    let rules = json!([
        {"when": {"role": "coordinator", "event_contains": "plain text"}, "text": "Here:\n```json\n{\"say\": \"fenced\", \"actions\": []}\n```"},
        {"when": {"role": "coordinator", "event_contains": "flaky coordinator", "attempt": 1}, "fail": "API Error: 529 overloaded"},
        {"when": {"role": "coordinator", "event_contains": "flaky coordinator"}, "envelope": {"say": "Second attempt worked.", "actions": []}},
    ]);
    let mut h = H::new("iserror", rules);
    // `subtype: success` with `is_error: true` is a failure, retried once.
    h.send("flaky coordinator please");
    h.wait("the retry", 15.0, |h| h.conv_has("coordinator", "Second attempt worked."));
    assert!(!h.conv().iter().any(|e| e.kind == "route_choice"));
    h.send("plain text please");
    h.wait("the fenced reply", 15.0, |h| h.conv_has("coordinator", "fenced"));
}

#[test]
fn restart_claude_fences_out_the_stuck_turn() {
    let rules = json!([coord("hello", "hi there", json!([])), {"when": {"role": "coordinator", "event_contains": "hang"}, "hang": true}]);
    let mut h = H::with_config("restart", rules, |c| c.coordinator_timeout_secs = 2);
    h.send("please hang");
    h.wait("the turn is running", 10.0, |h| h.calls().len() == 1);
    h.cmd(Command::RestartCoordinator { slug: "demo".into() });
    h.wait("restart note", 5.0, |h| h.conv_has("system", "Coordinator restarted"));
    // The coordinator is usable again immediately; nothing from the stuck turn leaks in later.
    h.send("hello");
    h.wait("a normal reply", 10.0, |h| h.conv_has("coordinator", "hi there"));
    std::thread::sleep(std::time::Duration::from_millis(2500));
    assert!(!h.conv().iter().any(|e| e.kind == "route_choice"), "the restarted turn's late result was fenced out");
    assert_eq!(h.conv().iter().filter(|e| e.kind == "coordinator").count(), 1);
}

#[test]
fn a_hanging_coordinator_times_out_is_retried_once_then_degrades() {
    let rules = json!([{"when": {"role": "coordinator", "event_contains": "hang"}, "hang": true}]);
    let mut h = H::with_config("timeout", rules, |c| c.coordinator_timeout_secs = 1);
    h.send("please hang");
    h.wait("timeout then chooser", 20.0, |h| h.conv().iter().any(|e| e.kind == "route_choice" && e.text == "please hang"));
    assert_eq!(h.coordinator_prompts().len(), 2, "one retry, then the chooser");
    assert!(h.threads().is_empty());
}
