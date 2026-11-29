//! Phase 2 (Tier 1) hub behaviour, against the fake CLI: the activity stream behind the strip,
//! usage-limit park and resume, composer send modes, per-turn checkpoints and diff comments.

mod common;
use common::*;
use loom_core::hub::UiEvent;
use loom_core::model::ThreadState::*;
use serde_json::{Value, json};

fn activity(h: &H) -> Vec<Vec<loom_core::activity::ThreadActivity>> {
    h.events.iter().filter_map(|e| if let UiEvent::Activity { items, .. } = e { Some(items.clone()) } else { None }).collect()
}

#[test]
fn the_activity_stream_names_each_real_tool_event_and_ends_with_the_turn() {
    let rules = json!([
        coord("tests", "Started.", json!([start("Fix the tests", "run them")])),
        quiet_reports(),
        thread_rule("run them", json!([
            {"text": "Looking.", "delay_ms": 5},
            {"tool": "Bash", "input": {"command": "cargo test"}, "result": "ok"},
            {"sleep_ms": 150},
            {"tool": "Edit", "input": {"file_path": "/repo/src/main.rs"}, "result": "ok"},
            {"sleep_ms": 150},
            {"report": {"status": "done", "summary": "Fixed"}}
        ])),
    ]);
    let mut h = H::new("p1-activity", rules);
    h.send("please fix the tests");
    h.wait("the turn to finish", 30.0, |h| h.state("t-0001") == Some(Idle) && activity(h).last().is_some_and(|l| l.is_empty()));
    let seen: Vec<String> = activity(&h).into_iter().flatten().filter(|a| a.tid == "t-0001").map(|a| a.action).collect();
    for want in ["starting", "running cargo test", "editing src/main.rs"] {
        assert!(seen.iter().any(|a| a == want), "never said {want:?}: {seen:?}");
    }
    let first = activity(&h).into_iter().flatten().next().unwrap();
    assert!(first.turn_started > 0 && first.last_event >= first.turn_started);
    // The coordinator's outcome is a sentence.
    let outcomes: Vec<String> = h.events.iter().filter_map(|e| if let UiEvent::CoordOutcome { text, .. } = e { Some(text.clone()) } else { None }).collect();
    assert_eq!(outcomes, ["Coordinator sent 'Fix the tests' to a new thread"]);
}

#[test]
fn a_permission_prompt_is_the_named_action_while_it_waits() {
    let rules = json!([
        coord("touch", "Started.", json!([start("Touch a file", "touch it")])),
        quiet_reports(),
        thread_rule("touch it", json!([
            {"tool": "Bash", "input": {"command": "touch a.txt"}, "ask_permission": true, "result": "ok"},
            {"report": {"status": "done", "summary": "Touched"}}
        ])),
    ]);
    let mut h = H::with_config("p1-perm", rules, |_| {});
    h.send("touch a file");
    h.wait("the prompt", 30.0, |h| h.state("t-0001") == Some(WaitingOnYou));
    h.wait("the named wait", 5.0, |h| activity(h).last().is_some_and(|l| l.iter().any(|a| a.action == "waiting for permission to use Bash")));
}

// ---- P2: usage-limit park and resume ----------------------------------------------------------

fn user_messages_sent(h: &H, tid: &str, needle: &str) -> usize {
    h.thread_calls(tid).iter().flat_map(|c| c["stdin"].as_array().cloned().unwrap_or_default()).filter(|l| l["type"] == "user" && l.to_string().contains(needle)).count()
}

#[test]
fn a_limit_parks_the_thread_across_a_restart_and_resumes_once_after_the_reset_plus_grace() {
    let rules = json!([
        coord("limited", "Started.", json!([start("Limited", "the original request")])),
        quiet_reports(),
        thread_rule("the original request", json!([{"text": "working"}, {"rate_limit": {"status": "rejected", "resets_in_secs": 3600}}])),
        thread_rule("limit has reset", work_script("l.txt", "Finished after the limit")),
    ]);
    let mut h = H::with_config("p2-park", rules, |c| c.limit_grace_secs = 45);
    h.wall_clock();
    let t0 = loom_core::now();
    h.send("this will be limited");
    h.wait("parked on the limit", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.state == WaitingOnYou && t.limit_park.is_some()));
    let park = h.thread("t-0001").unwrap().limit_park.unwrap();
    assert!(park.auto, "a reported reset arms auto-resume");
    let resets = park.resets_at.expect("the reported reset time is kept");
    assert!((resets - (t0 + 3600)).abs() <= 5 && (park.since - t0).abs() <= 5);
    assert!(h.transcript("t-0001").iter().any(|i| i.kind == "system" && i.text.contains("This thread is parked") && i.text.contains("nothing will be re-sent")));

    // Quit and relaunch: the park is still there, with its reset time, and nothing is replayed.
    h.restart();
    h.wall_clock();
    h.wait("the project after restart", 10.0, |h| h.thread("t-0001").is_some());
    let t = h.thread("t-0001").unwrap();
    assert_eq!((t.state, t.limit_park.clone()), (WaitingOnYou, Some(park.clone())), "the park survives a restart");
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(h.thread("t-0001").unwrap().turns, 1);

    // The reset arrives, but not yet the grace period: still parked.
    h.clock.store(resets + 10, std::sync::atomic::Ordering::SeqCst);
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert_eq!(h.state("t-0001"), Some(WaitingOnYou), "it waits out the grace period");
    // Reset plus grace: it resumes by itself, once, and says so.
    h.clock.store(resets + 46, std::sync::atomic::Ordering::SeqCst);
    h.wait("resumed and finished", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let t = h.thread("t-0001").unwrap();
    assert_eq!(t.turns, 2);
    assert!(t.limit_park.is_none() && t.limit_resets_at.is_none());
    assert!(h.transcript("t-0001").iter().any(|i| i.kind == "system" && i.text == "Resumed after the limit reset."));
    assert!(h.events.iter().any(|e| matches!(e, UiEvent::ThreadNote { tid, text, .. } if tid == "t-0001" && text == "Resumed after the limit reset")), "the strip is told too");
    // No re-send: the user's request reached the CLI exactly once, across both processes.
    assert_eq!(user_messages_sent(&h, "t-0001", "the original request"), 1);
    assert_eq!(user_messages_sent(&h, "t-0001", "limit has reset"), 1);
    // The second process resumed the same native session.
    let calls = h.thread_calls("t-0001");
    assert!(calls.len() >= 2 && calls.last().unwrap()["resume"] == true && calls[0]["session_id"] == calls.last().unwrap()["session_id"]);
}

#[test]
fn a_limit_without_a_reset_time_parks_for_manual_resume_only_and_says_so() {
    let rules = json!([
        coord("limited", "Started.", json!([start("No reset", "hit it")])),
        quiet_reports(),
        thread_rule("hit it", json!([{"rate_limit": {"status": "rejected", "no_reset": true}}])),
        thread_rule("limit has reset", work_script("m.txt", "Finished after a manual resume")),
    ]);
    let mut h = H::new("p2-manual", rules);
    h.wall_clock();
    h.send("this will be limited");
    h.wait("parked", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.state == WaitingOnYou && t.limit_park.is_some()));
    let t = h.thread("t-0001").unwrap();
    let park = t.limit_park.unwrap();
    assert_eq!((park.resets_at, park.auto), (None, false));
    assert!(t.limit_resets_at.is_none());
    assert!(h.transcript("t-0001").iter().any(|i| i.text.contains("did not report a reset time") && i.text.contains("manual resume only")), "it says exactly that");
    // No amount of waiting resumes it.
    h.advance(7 * 86_400);
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!((h.state("t-0001"), h.thread("t-0001").unwrap().turns), (Some(WaitingOnYou), 1));
    // The user resumes it.
    h.cmd(loom_core::hub::Command::ContinueAfterLimit { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("resumed by hand", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    assert!(h.transcript("t-0001").iter().any(|i| i.text == "Resumed by you."));
    assert_eq!(user_messages_sent(&h, "t-0001", "hit it"), 1, "the original message was not sent again");
}

#[test]
fn turning_auto_resume_off_parks_with_the_reset_time_but_waits_for_the_user() {
    let rules = json!([
        coord("limited", "Started.", json!([start("Off", "hit it")])),
        quiet_reports(),
        thread_rule("hit it", json!([{"rate_limit": {"status": "rejected", "resets_in_secs": 60}}])),
    ]);
    let mut h = H::new("p2-off", rules);
    h.wall_clock();
    h.cmd(loom_core::hub::Command::UpdateProject { slug: "demo".into(), patch: loom_core::hub::ProjectPatch { auto_continue_on_limit: Some(false), ..Default::default() } });
    h.send("this will be limited");
    h.wait("parked", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.limit_park.is_some()));
    let park = h.thread("t-0001").unwrap().limit_park.unwrap();
    assert!(park.resets_at.is_some() && !park.auto);
    assert!(h.transcript("t-0001").iter().any(|i| i.text.contains("manual resume only (auto-resume is off for this project)")));
    h.advance(3600);
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert_eq!(h.thread("t-0001").unwrap().turns, 1);
}

#[test]
fn plan_limit_meters_are_kept_per_window_for_the_account_and_survive_a_restart() {
    let rules = json!([
        coord("meter", "Started.", json!([start("Meter", "report meters")])),
        quiet_reports(),
        thread_rule("report meters", json!([{"rate_limit": {"status": "allowed", "resets_in_secs": 7200}}, {"report": {"status": "done", "summary": "ok"}}])),
    ]);
    let mut h = H::new("p2-meters", rules);
    h.wall_clock();
    let limits = |h: &H| h.events.iter().rev().find_map(|e| if let UiEvent::Limits(l) = e { Some(l.clone()) } else { None });
    h.wait("the startup limits event", 5.0, |h| limits(h).is_some());
    assert!(limits(&h).unwrap().is_empty(), "nothing is shown before a CLI reports");
    h.send("meter please");
    h.wait("meters", 20.0, |h| limits(h).is_some_and(|l| !l.is_empty()));
    let m = limits(&h).unwrap().remove(0);
    assert_eq!((m.provider.as_str(), m.five_hour, m.seven_day), ("claude", Some(0.25), Some(0.5)));
    let (five, seven) = (m.five_hour_resets_at.unwrap(), m.seven_day_resets_at.unwrap());
    assert!((five - loom_core::now() - 7200).abs() < 10 && seven > five, "each window has its own reset");
    h.wait("the turn", 20.0, |h| h.state("t-0001") == Some(Idle));
    h.restart();
    h.wait("limits after restart", 5.0, |h| limits(h).is_some_and(|l| l.len() == 1 && l[0].five_hour_resets_at == Some(five)));
}

#[test]
fn a_pi_thread_that_hits_its_limit_parks_for_manual_resume_and_reports_no_meters() {
    use loom_core::hub::{Command, ProjectPatch};
    use loom_core::model::AgentChoice;
    let rules = json!([
        coord("pi job", "Started on pi.", json!([start("Pi job", "do the pi work")])),
        quiet_reports(),
        thread_rule("do the pi work", json!([{"text": "working"}, {"rate_limit": {"status": "rejected"}}])),
        thread_rule("limit has reset", json!([{"report": {"status": "done", "summary": "Pi finished"}}])),
    ]);
    let mut h = H::new("p2-pi", rules);
    h.cmd(Command::UpdateProject { slug: "demo".into(), patch: ProjectPatch { threads: Some(AgentChoice { provider: "pi".into(), model: "haiku".into(), effort: "low".into() }), ..Default::default() } });
    h.wait("pi threads", 5.0, |h| h.project().threads.provider == "pi");
    h.send("a pi job please");
    h.wait("the pi thread parked", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.provider == "pi" && t.limit_park.is_some()));
    // pi's RPC says a limit was hit but never when it resets: manual resume only, and no meters.
    let park = h.thread("t-0001").unwrap().limit_park.unwrap();
    assert_eq!((park.resets_at, park.auto), (None, false));
    assert!(!h.events.iter().any(|e| matches!(e, UiEvent::Limits(l) if l.iter().any(|m| m.provider == "pi"))), "no pi meters are invented");
    h.cmd(Command::ContinueAfterLimit { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("resumed by hand", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2 && t.limit_park.is_none() && t.state != WaitingOnYou));
}

// ---- P3: composer send modes ------------------------------------------------------------------

use loom_core::hub::{Command, SendMode};

fn send_with(h: &H, tid: &str, text: &str, mode: SendMode) {
    h.cmd(Command::SendThreadWith { slug: "demo".into(), tid: tid.into(), text: text.into(), mode });
}

fn working(h: &H, tid: &str) -> bool {
    h.state(tid) == Some(Working) && activity(h).last().is_some_and(|l| l.iter().any(|a| a.tid == tid))
}

fn steered(h: &H, tid: &str) -> Vec<String> {
    h.thread_calls(tid).iter().flat_map(|c| c["steered"].as_array().cloned().unwrap_or_default()).filter_map(|s| s["text"].as_str().map(str::to_owned)).collect()
}

fn fake_turns(h: &H, tid: &str) -> Vec<String> {
    h.thread_calls(tid).iter().flat_map(|c| c["turns"].as_array().cloned().unwrap_or_default()).filter_map(|s| s["text"].as_str().map(str::to_owned)).collect()
}

#[test]
fn enter_steers_the_running_turn_and_no_second_turn_is_owed() {
    let rules = json!([
        coord("long job", "Started.", json!([start("Long job", "do the long job")])),
        quiet_reports(),
        thread_rule("do the long job", json!([
            {"text": "Starting.", "delay_ms": 5},
            {"tool": "Bash", "input": {"command": "sleep 1"}, "run_ms": 900, "result": "ok"},
            {"report": {"status": "done", "summary": "Long job done"}}
        ])),
    ]);
    let mut h = H::new("p3-steer", rules);
    h.send("a long job please");
    h.wait("the tool running", 20.0, |h| working(h, "t-0001") && activity(h).last().unwrap().iter().any(|a| a.action == "running sleep 1"));
    send_with(&h, "t-0001", "also update the changelog", SendMode::Steer);
    h.wait("the turn to end", 20.0, |h| h.state("t-0001") == Some(Idle));
    // The fake CLI, like the real one, took the message into the running turn at the tool boundary.
    assert_eq!(steered(&h, "t-0001"), ["also update the changelog"]);
    assert_eq!(fake_turns(&h, "t-0001").len(), 1, "one turn, not two");
    assert_eq!(h.thread("t-0001").unwrap().turns, 1);
    let tr = h.transcript("t-0001");
    let msg = tr.iter().find(|i| i.kind == "user" && i.text == "also update the changelog").unwrap();
    assert_eq!((msg.status.as_str(), msg.detail.as_str()), ("sent", "steered"));
    assert!(tr.iter().any(|i| i.kind == "assistant" && i.text.contains("Noted: also update the changelog")));
    // The worker slot is not held for a turn that will never come.
    h.wait("no activity", 5.0, |h| activity(h).last().is_some_and(|l| l.is_empty()));
    h.cmd(Command::StartThread { slug: "demo".into(), title: "Next".into(), prompt: "anything".into(), repo: None });
    h.cmd(Command::StartThread { slug: "demo".into(), title: "Next 2".into(), prompt: "anything".into(), repo: None });
    h.wait("both later threads ran", 20.0, |h| h.thread("t-0002").is_some_and(|t| t.turns == 1) && h.thread("t-0003").is_some_and(|t| t.turns == 1));
}

#[test]
fn a_steer_with_no_tool_step_left_runs_as_its_own_turn() {
    let rules = json!([
        coord("long job", "Started.", json!([start("Long job", "do the long job")])),
        quiet_reports(),
        thread_rule("do the long job", json!([{"sleep_ms": 700}, {"report": {"status": "done", "summary": "Long job done"}}])),
        thread_rule("one more thing", json!([{"report": {"status": "done", "summary": "Did one more thing"}}])),
    ]);
    let mut h = H::new("p3-steer-late", rules);
    h.send("a long job please");
    h.wait("working", 20.0, |h| working(h, "t-0001"));
    send_with(&h, "t-0001", "one more thing", SendMode::Steer);
    h.wait("both turns", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state == Idle));
    assert!(steered(&h, "t-0001").is_empty());
    assert_eq!(fake_turns(&h, "t-0001"), ["do the long job", "one more thing"]);
    let tr = h.transcript("t-0001");
    let msg = tr.iter().find(|i| i.kind == "user" && i.text == "one more thing").unwrap();
    assert_eq!((msg.status.as_str(), msg.detail.as_str()), ("sent", ""), "it was not folded into the first turn, and does not claim to be");
}

#[test]
fn option_enter_queues_until_the_turn_ends_and_a_queued_message_can_be_removed() {
    let rules = json!([
        coord("long job", "Started.", json!([start("Long job", "do the long job")])),
        quiet_reports(),
        thread_rule("do the long job", json!([{"tool": "Bash", "input": {"command": "sleep 1"}, "run_ms": 900, "result": "ok"}, {"report": {"status": "done", "summary": "Long job done"}}])),
        thread_rule("second request", json!([{"report": {"status": "done", "summary": "Second done"}}])),
        thread_rule("third request", json!([{"report": {"status": "done", "summary": "Third done"}}])),
    ]);
    let mut h = H::new("p3-queue", rules);
    h.send("a long job please");
    h.wait("working", 20.0, |h| working(h, "t-0001"));
    send_with(&h, "t-0001", "second request", SendMode::Queue);
    send_with(&h, "t-0001", "dropped request", SendMode::Queue);
    send_with(&h, "t-0001", "third request", SendMode::Queue);
    let queued = |h: &H| h.transcript("t-0001").iter().filter(|i| i.kind == "user" && i.status == "queued").map(|i| (i.n, i.text.clone())).collect::<Vec<_>>();
    h.wait("three queued", 5.0, |h| queued(h).len() == 3);
    h.wait("the strip is told", 5.0, |h| activity(h).last().is_some_and(|l| l.iter().any(|a| a.tid == "t-0001" && a.queued == 3)));
    // Held by Loom: nothing was written to the worker.
    assert!(h.thread_calls("t-0001")[0]["stdin"].as_array().unwrap().iter().filter(|l| l["type"] == "user").count() == 1);
    let dropped = queued(&h).iter().find(|(_, t)| t == "dropped request").unwrap().0;
    h.cmd(Command::RemoveQueued { slug: "demo".into(), tid: Some("t-0001".into()), id: dropped });
    h.wait("removed", 5.0, |h| queued(h).len() == 2);
    // The turn ends: the queued messages go, one per turn, in order.
    h.wait("all three turns", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 3 && t.state == Idle));
    assert_eq!(fake_turns(&h, "t-0001"), ["do the long job", "second request", "third request"]);
    assert!(steered(&h, "t-0001").is_empty(), "queued is not steered");
    let tr = h.transcript("t-0001");
    assert_eq!(tr.iter().find(|i| i.text == "dropped request").unwrap().status, "removed");
    assert!(queued(&h).is_empty());
}

#[test]
fn cmd_enter_interrupts_the_running_turn_and_then_sends() {
    let rules = json!([
        coord("long job", "Started.", json!([start("Long job", "do the long job")])),
        quiet_reports(),
        thread_rule("do the long job", json!([{"text": "tick ", "delay_ms": 50, "repeat": 200}, {"report": {"status": "done", "summary": "never"}}])),
        thread_rule("do this instead", json!([{"report": {"status": "done", "summary": "Did the other thing"}}])),
    ]);
    let mut h = H::new("p3-interrupt", rules);
    h.send("a long job please");
    h.wait("working", 20.0, |h| working(h, "t-0001"));
    let sid = h.thread("t-0001").unwrap().native_session_id;
    let t0 = std::time::Instant::now();
    send_with(&h, "t-0001", "do this instead", SendMode::Interrupt);
    h.wait("the new turn finished", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state == Idle && t.last_report == "Did the other thing"));
    assert!(t0.elapsed().as_secs_f64() < 5.0, "the 10 s turn was cut short");
    let tr = h.transcript("t-0001");
    let stopped = tr.iter().position(|i| i.kind == "system" && i.text == "Stopped.").expect("the interrupted turn is recorded");
    let sent = tr.iter().position(|i| i.kind == "user" && i.text == "do this instead").unwrap();
    assert_eq!(tr[sent].status, "sent");
    assert!(tr.iter().skip(stopped).any(|i| i.kind == "report" && i.text.contains("Did the other thing")));
    assert_eq!(h.thread("t-0001").unwrap().native_session_id, sid, "same session");
    assert_eq!(fake_turns(&h, "t-0001"), ["do the long job", "do this instead"], "sent once, after the stop");
}

#[test]
fn queued_messages_are_held_after_a_stop_survive_a_restart_and_send_by_hand() {
    let rules = json!([
        coord("long job", "Started.", json!([start("Long job", "do the long job")])),
        quiet_reports(),
        thread_rule("do the long job", json!([{"text": "tick ", "delay_ms": 50, "repeat": 200}])),
        thread_rule("later request", json!([{"report": {"status": "done", "summary": "Later done"}}])),
    ]);
    let mut h = H::new("p3-held", rules);
    h.send("a long job please");
    h.wait("working", 20.0, |h| working(h, "t-0001"));
    send_with(&h, "t-0001", "later request", SendMode::Queue);
    h.wait("queued", 5.0, |h| h.transcript("t-0001").iter().any(|i| i.status == "queued"));
    h.cmd(Command::StopThread { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("stopped", 10.0, |h| h.state("t-0001") == Some(Idle));
    std::thread::sleep(std::time::Duration::from_millis(400));
    let item = h.transcript("t-0001").into_iter().find(|i| i.text == "later request").unwrap();
    assert_eq!(item.status, "queued", "a stop does not send what was queued behind the turn");
    assert_eq!(fake_turns(&h, "t-0001").len(), 1);
    // Quit and relaunch: still queued, still not sent.
    h.restart();
    h.wait("the project after restart", 10.0, |h| h.thread("t-0001").is_some());
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert_eq!(h.transcript("t-0001").into_iter().find(|i| i.text == "later request").unwrap().status, "queued");
    assert_eq!(fake_turns(&h, "t-0001").len(), 1, "nothing is sent at launch");
    // The user sends it.
    h.cmd(Command::SendQueuedNow { slug: "demo".into(), tid: "t-0001".into(), id: item.n });
    h.wait("sent by hand", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.last_report == "Later done"));
    assert_eq!(fake_turns(&h, "t-0001").iter().filter(|t| *t == "later request").count(), 1);
}

#[test]
fn the_coordinator_cannot_be_steered_so_enter_queues_and_cmd_enter_interrupts() {
    let held = |h: &H| h.events.iter().rev().find_map(|e| if let UiEvent::CoordQueue { items, .. } = e { Some(items.clone()) } else { None }).unwrap_or_default();
    let rules = json!([
        {"when": {"role": "coordinator", "event_contains": "first question"}, "delay_ms": 900, "envelope": {"say": "First answer.", "actions": []}},
        coord("second question", "Second answer.", json!([])),
        coord("third question", "Third answer.", json!([])),
        {"when": {"role": "coordinator", "event_contains": "slow question"}, "delay_ms": 8000, "envelope": {"say": "Slow answer.", "actions": []}},
        coord("urgent question", "Urgent answer.", json!([])),
    ]);
    let mut h = H::new("p3-coord", rules);
    let user = |text: &str, mode| Command::SendUserWith { slug: "demo".into(), text: text.into(), mode };
    // Idle: every mode simply sends.
    h.cmd(user("first question", SendMode::Queue));
    h.wait("the first turn running", 10.0, |h| h.conv_has("user", "first question"));
    // Busy: Enter (steer) and Option+Enter (queue) both wait in the queue, outside the conversation.
    h.cmd(user("second question", SendMode::Steer));
    h.cmd(user("dropped question", SendMode::Queue));
    h.cmd(user("third question", SendMode::Queue));
    h.wait("three held", 5.0, |h| held(h).len() == 3);
    assert!(!h.conv_has("user", "second question"), "held messages are not in the conversation yet");
    let dropped = held(&h).iter().find(|m| m.text == "dropped question").unwrap().id;
    h.cmd(Command::RemoveQueued { slug: "demo".into(), tid: None, id: dropped });
    h.wait("all answered", 30.0, |h| h.conv_has("coordinator", "Third answer."));
    assert!(h.conv_has("coordinator", "First answer.") && h.conv_has("coordinator", "Second answer."));
    assert!(!h.conv().iter().any(|e| e.text.contains("dropped question")), "the removed message was never sent");
    assert!(held(&h).is_empty());
    let order: Vec<String> = h.conv().iter().filter(|e| e.kind == "user").map(|e| e.text.clone()).collect();
    assert_eq!(order, ["first question", "second question", "third question"]);

    // Cmd+Enter: the turn in flight is stopped and the new message is answered instead.
    h.cmd(user("slow question", SendMode::Steer));
    h.wait("the slow turn running", 10.0, |h| h.conv_has("user", "slow question"));
    std::thread::sleep(std::time::Duration::from_millis(300));
    let t0 = std::time::Instant::now();
    h.cmd(user("urgent question", SendMode::Interrupt));
    h.wait("the urgent answer", 15.0, |h| h.conv_has("coordinator", "Urgent answer."));
    assert!(t0.elapsed().as_secs_f64() < 6.0, "the 8 s turn was stopped");
    assert!(h.conv_has("system", "Stopped to send your next message."));
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(!h.conv_has("coordinator", "Slow answer."));
}

#[test]
fn pi_threads_steer_natively_and_queue_the_same_way() {
    use loom_core::hub::ProjectPatch;
    use loom_core::model::AgentChoice;
    let rules = json!([
        coord("pi job", "Started on pi.", json!([start("Pi job", "do the pi work")])),
        quiet_reports(),
        thread_rule("do the pi work", json!([{"sleep_ms": 800}, {"report": {"status": "done", "summary": "Pi finished"}}])),
        thread_rule("queued for pi", json!([{"report": {"status": "done", "summary": "Pi did the queued one"}}])),
    ]);
    let mut h = H::new("p3-pi", rules);
    h.cmd(Command::UpdateProject { slug: "demo".into(), patch: ProjectPatch { threads: Some(AgentChoice { provider: "pi".into(), model: "haiku".into(), effort: "low".into() }), ..Default::default() } });
    h.wait("pi threads", 5.0, |h| h.project().threads.provider == "pi");
    h.send("a pi job please");
    h.wait("the pi thread working", 20.0, |h| working(h, "t-0001"));
    send_with(&h, "t-0001", "steer for pi", SendMode::Steer);
    send_with(&h, "t-0001", "queued for pi", SendMode::Queue);
    h.wait("the queued one ran after the turn", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.last_report == "Pi did the queued one"));
    let stdin: Vec<Value> = h.thread_calls("t-0001").iter().flat_map(|c| c["stdin"].as_array().cloned().unwrap_or_default()).filter(|l| l["type"] == "prompt").collect();
    // Enter went to pi's own steering channel while the run was in flight.
    let steer = stdin.iter().find(|l| l["message"].as_str().is_some_and(|m| m.contains("steer for pi"))).expect("the steer reached pi");
    assert_eq!(steer["streamingBehavior"], "steer");
    // Option+Enter was held by Loom and sent as a plain prompt once the run had settled.
    let queued = stdin.iter().find(|l| l["message"].as_str().is_some_and(|m| m.contains("queued for pi"))).expect("the queued message reached pi");
    assert!(queued["streamingBehavior"].is_null(), "{queued}");
}
