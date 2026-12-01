//! Regression tests for the independent review of the hub (2026-11-29). Each test pins one
//! finding: slot accounting across queued turns, fenced worktree preparation, the fan-out guard
//! across hops, durable "sending", prompts that die with their turn, and limit auto-continue.

mod common;
use common::*;
use loom_core::hub::{Command, PermChoice, ProjectPatch};
use loom_core::model::ThreadState::*;
use loom_core::model::*;
use serde_json::json;
use std::time::Duration;

fn slow(ticks: u64, summary: &str) -> serde_json::Value {
    json!([{"text": "tick ", "repeat": ticks, "delay_ms": 10}, {"report": {"status": "done", "summary": summary}}])
}

/// Give the demo repository a setup command (so preparation takes a while and leaves a marker).
fn with_setup(h: &mut H, cmd: &str) {
    let mut repos = h.project().repos;
    repos[0].setup_cmd = cmd.into();
    h.cmd(Command::UpdateProject { slug: "demo".into(), patch: ProjectPatch { repos: Some(repos), ..Default::default() } });
    h.wait("setup command saved", 5.0, |h| !h.project().repos[0].setup_cmd.is_empty());
}

#[test]
fn a_queued_second_turn_keeps_its_worker_slot() {
    // Finding 1: claude runs a mid-turn message as its own turn. The first TurnEnded must not
    // free the slot, or a third worker starts while two are still running.
    let rules = json!([
        coord("three", "Started.", json!([start("A", "job a"), start("B", "job b"), start("C", "job c")])),
        quiet_reports(),
        thread_rule("job a", slow(60, "a1")),
        thread_rule("more a", slow(150, "a2")),
        thread_rule("job b", slow(320, "b")),
        thread_rule("job c", json!([{"report": {"status": "done", "summary": "c"}}])),
    ]);
    let mut h = H::new("slots", rules);
    h.send("three jobs");
    h.wait("A and B running, C queued", 15.0, |h| h.state("t-0001") == Some(Working) && h.state("t-0002") == Some(Working) && h.state("t-0003") == Some(Queued) && h.thread("t-0001").unwrap().started);
    h.send_thread("t-0001", "more a");
    h.wait("A finished its first turn", 15.0, |h| h.thread("t-0001").unwrap().turns == 1);
    // A's queued second turn and B are both still running: C must wait.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(h.thread("t-0001").unwrap().turns, 1, "A's second turn is still running");
    assert!(h.thread_calls("t-0003").is_empty(), "a third worker started while two were running");
    assert_eq!(h.state("t-0003"), Some(Queued));
    assert_eq!(h.state("t-0001"), Some(Working), "A shows as working during its queued turn");
    h.wait("everything finished", 30.0, |h| h.threads().iter().all(|t| !matches!(t.state, Working | Queued)));
    assert_eq!(h.thread("t-0001").unwrap().turns, 2);
    assert_eq!(h.thread_calls("t-0003").len(), 1);
}

#[test]
fn pausing_during_preparation_dispatches_nothing_until_resume() {
    // Findings 2, 3b, 5: preparation is fenced; a message sent during setup does not spawn the
    // worker early; the pinned base survives a save made while the worktree was being created.
    let rules = json!([coord("job", "Started.", json!([start("Job", "do job")])), quiet_reports(), thread_rule("do job", work_script("a.txt", "done")), thread_rule("extra", json!([{"report": {"status": "done", "summary": "extra done"}}]))]);
    let mut h = H::new("prep-pause", rules);
    with_setup(&mut h, "sleep 1.2 && echo ran >> .setup-log");
    h.send("a job please");
    h.wait("thread exists and is preparing", 10.0, |h| h.thread("t-0001").is_some());
    // During setup: a model change (a hub-side save) and an extra message.
    h.cmd(Command::SetThreadModel { slug: "demo".into(), tid: "t-0001".into(), model: "sonnet".into(), effort: "low".into() });
    h.send_thread("t-0001", "extra message");
    std::thread::sleep(Duration::from_millis(300));
    assert!(h.thread_calls("t-0001").is_empty(), "the worker must not start in a half-set-up worktree");
    h.cmd(Command::Pause { slug: "demo".into() });
    h.wait("paused", 5.0, |h| h.project().status == ProjectStatus::Paused);
    // Preparation finishes while paused: still nothing is dispatched.
    std::thread::sleep(Duration::from_millis(1600));
    assert!(h.thread_calls("t-0001").is_empty(), "nothing is dispatched into a paused project");
    let t = h.thread("t-0001").unwrap();
    assert_eq!(t.state, Queued);
    assert!(h.transcript("t-0001").iter().filter(|i| i.kind == "user").all(|i| i.status == "pending"));
    assert!(!h.transcript("t-0001").iter().any(|i| i.text.contains("Nothing will be re-sent")), "nothing was interrupted, so nothing is announced as lost");
    h.cmd(Command::Resume { slug: "demo".into() });
    h.wait("both turns ran after resume", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state == ReadyForReview));
    let t = h.thread("t-0001").unwrap();
    assert!(t.base_oid.is_some(), "the pinned base survived the save made during preparation");
    assert_eq!((t.git.ahead, t.model.as_str()), (1, "sonnet"));
    assert_eq!(h.thread_calls("t-0001").len(), 1);
    let log = std::fs::read_to_string(std::path::Path::new(&t.cwd).join(".setup-log")).unwrap();
    assert_eq!(log.lines().count(), 1, "the setup command ran once");
}

#[test]
fn quitting_during_setup_leaves_the_thread_queued_and_it_starts_with_its_prompt() {
    // Finding 6: nothing was dispatched, so this is not "lost work": the thread stays queued,
    // its first prompt stays pending, and the setup command is not skipped on relaunch.
    let rules = json!([coord("job", "Started.", json!([start("Job", "do job")])), quiet_reports(), thread_rule("do job", work_script("a.txt", "done"))]);
    let mut h = H::new("prep-quit", rules);
    with_setup(&mut h, "sleep 1 && touch .setup-done");
    h.send("a job please");
    h.wait("preparing", 10.0, |h| h.thread("t-0001").is_some());
    std::thread::sleep(Duration::from_millis(200));
    h.restart();
    h.wait("it ran after relaunch", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let t = h.thread("t-0001").unwrap();
    assert!(std::path::Path::new(&t.cwd).join(".setup-done").exists(), "setup ran to completion before the worker started");
    let calls = h.thread_calls("t-0001");
    assert_eq!(calls.len(), 1);
    assert!(serde_json::to_string(&calls[0]["stdin"]).unwrap().contains("do job"), "the worker received its first prompt");
    assert_eq!(h.transcript("t-0001")[0].status, "sent");
    assert!(!h.transcript("t-0001").iter().any(|i| i.text.contains("Loom quit while this thread was working")));
}

#[test]
fn only_a_user_rooted_turn_may_start_threads_even_through_a_digest_hop() {
    // Finding 4: a report turn emits read_thread; the digest turn must not be able to start work.
    let rules = json!([
        {"when": {"role": "coordinator", "event": "thread_digest"}, "envelope": {"say": "Following up.", "actions": [start("Runaway", "job runaway")]}},
        {"when": {"role": "coordinator", "event": "thread_reports"}, "envelope": {"say": "", "actions": [{"type": "read_thread", "thread": "t-0001"}]}},
        coord("kick off", "Started.", json!([start("First", "job first")])),
        thread_rule("job", work_script("x.txt", "ok")),
    ]);
    let mut h = H::new("hop-guard", rules);
    h.send("kick off");
    h.wait("the digest turn ran", 20.0, |h| h.conv_has("coordinator", "Following up."));
    h.settle();
    assert_eq!(h.threads().len(), 1, "a report cannot reach start_thread through read_thread");
    let sug = h.conv().into_iter().find(|e| e.kind == "suggestions").expect("it became a suggestion");
    assert_eq!(sug.items[0].title, "Runaway");
    // The user can still start it.
    h.cmd(Command::StartSuggestion { slug: "demo".into(), entry: sug.n, index: Some(0) });
    h.wait("started on the user's click", 20.0, |h| h.threads().len() == 2);
}

#[test]
fn a_message_caught_mid_send_is_uncertain_after_a_crash() {
    // Finding 8: "sending" is durable before the write; recovery must not re-send it.
    let rules = json!([coord("job", "Started.", json!([start("Job", "do job")])), quiet_reports(), thread_rule("do job", slow(3000, "never"))]);
    let mut h = H::new("sending", rules);
    h.send("a job please");
    h.wait("working", 15.0, |h| h.state("t-0001") == Some(Working) && h.thread("t-0001").unwrap().started);
    h.hub.shutdown();
    // Simulate dying between "about to write" and "written", with the thread still marked queued.
    let path = h.store.transcript_path("demo", "t-0001");
    let text = std::fs::read_to_string(&path).unwrap().replacen("\"status\":\"sent\"", "\"status\":\"sending\"", 1);
    std::fs::write(&path, text).unwrap();
    let mut t = h.thread("t-0001").unwrap();
    t.state = Queued;
    t.pending_prompt = true;
    h.store.save_thread("demo", &t).unwrap();
    let before = h.thread_calls("t-0001").len();
    h.restart();
    h.wait("recovered as stopped", 10.0, |h| h.state("t-0001") == Some(Stopped));
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(h.thread_calls("t-0001").len(), before, "the prompt was not sent again");
    assert_eq!(h.transcript("t-0001")[0].status, "uncertain");
}

#[test]
fn a_prompt_dies_with_its_turn_and_memory_candidates_survive_a_failed_report_turn() {
    // Findings 10 and 9a.
    let rules = json!([
        coord("job", "Started.", json!([start("Job", "ask then wait")])),
        {"when": {"role": "coordinator", "event": "thread_reports"}, "fail": "API Error: 500"},
        thread_rule("ask then wait", json!([{"tool": "Bash", "input": {"command": "ls"}, "ask_permission": true, "result": "ok"}, {"report": {"status": "done", "summary": "done"}}])),
        thread_rule("report something", json!([{"report": {"status": "done", "summary": "noted", "remember": [{"title": "Keep me", "kind": "pitfall", "content": "must not be lost"}]}}])),
    ]);
    let mut h = H::new("expire", rules);
    h.send("a job please");
    h.wait("prompt open", 20.0, |h| h.transcript("t-0001").iter().any(|i| i.kind == "permission" && i.status == "open"));
    let req = h.transcript("t-0001").into_iter().find(|i| i.kind == "permission").unwrap().id;
    h.cmd(Command::StopThread { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("stopped", 10.0, |h| h.state("t-0001") == Some(Stopped));
    h.wait("the card is no longer open", 5.0, |h| h.transcript("t-0001").iter().any(|i| i.id == req && i.status == "expired"));
    h.cmd(Command::AnswerPermission { slug: "demo".into(), tid: "t-0001".into(), req, choice: PermChoice::AllowOnce });
    h.wait("answering it is refused", 5.0, |h| h.toasts().iter().any(|t| t.contains("already answered") || t.contains("no longer open")));
    // A report whose coordinator turn fails twice keeps its memory candidate for the next one.
    h.send_thread("t-0001", "report something");
    h.wait("the report turn failed twice", 20.0, |h| h.coordinator_prompts().iter().filter(|p| p.contains("<event type=\"thread_reports\">")).count() >= 2);
    h.settle();
    assert_eq!(h.memory().peek_inbox(9).iter().map(|c| c.title.clone()).collect::<Vec<_>>(), ["Keep me"]);
}

#[test]
fn pause_says_which_message_went_unanswered_and_a_bad_base_is_refused() {
    // Findings 9b and 11.
    let rules = json!([
        {"when": {"role": "coordinator", "event_contains": "hang"}, "hang": true},
        coord("odd base", "Trying.", json!([{"type": "start_thread", "title": "Odd", "prompt": "x", "repo": "demo", "base": "main^{/.*$(touch pwned)*}"}, {"type": "start_thread", "title": "Fine", "prompt": "do fine", "repo": "demo", "base": "main"}])),
        quiet_reports(),
        thread_rule("do fine", work_script("f.txt", "fine")),
    ]);
    let mut h = H::new("pause-note", rules);
    h.send("odd base please");
    h.wait("bad base refused, good one started", 20.0, |h| h.conv_has("system", "is not a local branch") && h.state("t-0001") == Some(ReadyForReview));
    assert_eq!(h.threads().len(), 1);
    assert_eq!(h.thread("t-0001").unwrap().base.as_deref(), Some("main"));
    h.send("please hang forever");
    h.wait("turn running", 10.0, |h| h.coordinator_prompts().iter().any(|p| p.contains("please hang forever")));
    h.cmd(Command::Pause { slug: "demo".into() });
    h.wait("the pause note names the message", 5.0, |h| h.conv_has("system", "Paused before the coordinator answered: \"please hang forever\""));
}

#[test]
fn limit_auto_continue_fires_once_and_never_for_a_reset_in_the_past() {
    // Finding 7.
    let rules = json!([
        coord("past", "Started.", json!([start("Past", "limit in the past")])),
        coord("twice", "Started.", json!([start("Twice", "limit twice")])),
        quiet_reports(),
        thread_rule("limit in the past", json!([{"rate_limit": {"status": "rejected", "resets_in_secs": -30}}])),
        thread_rule("limit twice", json!([{"rate_limit": {"status": "rejected", "resets_in_secs": 60}}])),
        thread_rule("limit has reset", json!([{"rate_limit": {"status": "rejected", "resets_in_secs": 60}}])),
    ]);
    let mut h = H::new("limit-once", rules);
    h.wall_clock();
    h.send("past limit");
    h.wait("parked", 20.0, |h| h.state("t-0001") == Some(WaitingOnYou));
    assert!(h.thread("t-0001").unwrap().limit_resets_at.is_none(), "a reset that already passed does not arm auto-continue");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(h.thread("t-0001").unwrap().turns, 1);

    h.send("twice limit");
    h.wait("second thread parked and armed", 20.0, |h| h.thread("t-0002").is_some_and(|t| t.state == WaitingOnYou && t.limit_resets_at.is_some()));
    h.advance(120);
    h.wait("continued once and was limited again", 20.0, |h| h.thread("t-0002").is_some_and(|t| t.turns == 2 && t.state == WaitingOnYou));
    let t = h.thread("t-0002").unwrap();
    assert!(t.limit_continued && t.limit_resets_at.is_none(), "not re-armed after the continue was rejected");
    h.advance(600);
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(h.thread("t-0002").unwrap().turns, 2, "no unattended loop");
    // Phase 2 reworded the park line; the guarantee is the same and now also carried as data.
    assert!(h.transcript("t-0002").iter().any(|i| i.text.contains("manual resume only (it already resumed once for this limit")));
    assert!(h.thread("t-0002").unwrap().limit_park.is_some_and(|p| !p.auto), "the second park is manual");
}

#[test]
fn new_projects_default_to_accept_edits_and_auto_is_opt_in() {
    // Spike S6: `auto` ran an `rm -rf` outside the working directory without asking. New projects
    // start in `acceptEdits` (commands ask in the thread); `auto` only by an explicit choice.
    let rules = json!([coord("job", "Started.", json!([start("Job", "do job")])), quiet_reports(), thread_rule("do job", json!([{"report": {"status": "done", "summary": "done"}}]))]);
    let mut h = H::new("perm-default", rules);
    assert_eq!(h.project().permission_mode, "acceptEdits");
    h.send("a job please");
    h.wait("the worker ran", 15.0, |h| !h.thread_calls("t-0001").is_empty());
    let argv: Vec<String> = h.thread_calls("t-0001")[0]["argv"].as_array().unwrap().iter().filter_map(|v| v.as_str().map(str::to_owned)).collect();
    assert!(argv.windows(2).any(|w| w[0] == "--permission-mode" && w[1] == "acceptEdits"), "worker spawned with {argv:?}");
    // auto is still available as an explicit opt-in.
    h.cmd(Command::UpdateProject { slug: "demo".into(), patch: ProjectPatch { permission_mode: Some("auto".into()), ..Default::default() } });
    h.wait("auto saved", 5.0, |h| h.project().permission_mode == "auto");
    // Anything unknown (bypass included) falls back to the safe default, never to auto.
    h.cmd(Command::UpdateProject { slug: "demo".into(), patch: ProjectPatch { permission_mode: Some("bypassPermissions".into()), ..Default::default() } });
    h.wait("fell back to acceptEdits", 5.0, |h| h.project().permission_mode == "acceptEdits");
}
