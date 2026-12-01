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
    h.wait("the event the UI is sent", 5.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::ThreadNote { tid, text, .. } if tid == "t-0001" && text == "Resumed after the limit reset")));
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
    h.wait("stopped", 10.0, |h| h.state("t-0001") == Some(Stopped));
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

// ---- P4: per-turn checkpoints and revert ------------------------------------------------------

use loom_core::checkpoint::{Checkpoint, RevertWhat, list_refs};

fn cps(h: &H, tid: &str) -> Vec<Checkpoint> {
    loom_core::store::read_jsonl(&h.store.thread_dir("demo", tid).join("checkpoints.jsonl"))
}

fn revert(h: &H, tid: &str, id: u64, what: RevertWhat) {
    h.cmd(Command::Revert { slug: "demo".into(), tid: tid.into(), id, what });
}

/// Revert and wait until the hub says it is done (its last act is the "Reverted …" notice), so
/// what follows reads settled state: files, transcript and thread record alike.
fn revert_done(h: &mut H, tid: &str, id: u64, what: RevertWhat) {
    h.drain();
    h.events.clear();
    revert(h, tid, id, what);
    h.wait("the revert to finish", 15.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::Toast(t) if t.starts_with("Reverted "))) || blocked(h).is_some());
    assert!(blocked(h).is_none(), "the revert was stopped: {:?}", blocked(h));
}

fn wt(h: &H, tid: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(h.thread(tid).unwrap().cwd)
}

fn file(dir: &std::path::Path, rel: &str) -> Option<String> {
    std::fs::read_to_string(dir.join(rel)).ok()
}

/// The files the last stopped revert names as changed outside the thread (R4.13).
fn blocked_files(h: &H) -> Option<Vec<String>> {
    h.events.iter().rev().find_map(|e| if let UiEvent::RevertBlocked { changed, .. } = e { Some(changed.clone()) } else { None })
}

fn blocked(h: &H) -> Option<String> {
    h.events.iter().rev().find_map(|e| if let UiEvent::RevertBlocked { text, .. } = e { Some(text.clone()) } else { None })
}

fn two_turn_rules() -> Value {
    json!([
        coord("build", "Started.", json!([start("Build it", "turn one")])),
        quiet_reports(),
        // Later turns first: a session briefed after a chat revert is sent the earlier
        // conversation too, and the first matching rule wins.
        thread_rule("turn four", json!([{"report": {"status": "done", "summary": "Did turn four"}}])),
        thread_rule("turn three", json!([{"report": {"status": "done", "summary": "Did turn three"}}])),
        thread_rule("turn two", json!([
            {"fs": {"write": "a.txt", "content": "two\n"}}, {"fs": {"write": "sub/b.txt", "content": "b\n"}},
            {"report": {"status": "done", "summary": "Did turn two"}}
        ])),
        thread_rule("turn one", json!([
            {"fs": {"write": "a.txt", "content": "one\n"}}, {"git_commit": "one"},
            {"fs": {"write": "untracked.txt", "content": "never committed\n"}},
            {"report": {"status": "done", "summary": "Did turn one"}}
        ])),
    ])
}

/// A thread that has finished two turns, each with file changes.
fn two_turns(tag: &str) -> H {
    let mut h = H::new(tag, two_turn_rules());
    h.send("build it");
    h.wait("turn one", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state == ReadyForReview) && cps(h, "t-0001").len() == 2);
    h.send_thread("t-0001", "turn two");
    h.wait("turn two", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state == ReadyForReview) && cps(h, "t-0001").len() == 3);
    h
}

#[test]
fn every_ended_turn_is_checkpointed_in_a_hidden_ref_with_untracked_files() {
    let mut h = two_turns("p4-refs");
    let rows = cps(&h, "t-0001");
    assert_eq!(rows.iter().map(|c| (c.kind.as_str(), c.turn)).collect::<Vec<_>>(), [("start", 0), ("turn", 1), ("turn", 2)]);
    // One hidden ref per checkpoint, named by project, thread and turn.
    assert_eq!(list_refs(&h.repo, "refs/loom/checkpoints/"), ["refs/loom/checkpoints/demo/t-0001/0000", "refs/loom/checkpoints/demo/t-0001/0001", "refs/loom/checkpoints/demo/t-0001/0002"]);
    assert_eq!(rows[1].refname.as_deref(), Some("refs/loom/checkpoints/demo/t-0001/0001"));
    // The snapshot is the worktree's full state: committed, modified and untracked files.
    let tree = |c: &Checkpoint| git(&h.repo, &["ls-tree", "-r", "--name-only", c.oid.as_deref().unwrap()]);
    assert!(tree(&rows[1]).lines().any(|l| l == "untracked.txt") && tree(&rows[1]).lines().any(|l| l == "a.txt"));
    assert!(tree(&rows[2]).lines().any(|l| l == "sub/b.txt"));
    assert_eq!(git(&h.repo, &["show", &format!("{}:a.txt", rows[2].oid.as_deref().unwrap())]), "two");
    assert!(!tree(&rows[0]).contains("a.txt"), "the start is the base");
    // The turn's summary, its file count and its transcript position are recorded alongside.
    assert_eq!((rows[1].summary.as_str(), rows[2].summary.as_str()), ("Did turn one", "Did turn two"));
    assert_eq!((rows[0].files_changed, rows[1].files_changed, rows[2].files_changed), (0, 2, 2));
    assert_eq!(rows[0].transcript_n, 0);
    let last_n = h.transcript("t-0001").last().unwrap().n;
    assert!(rows[1].transcript_n > 0 && rows[1].transcript_n < rows[2].transcript_n && rows[2].transcript_n <= last_n);
    assert!(rows.iter().all(|c| c.native_session_id == h.thread("t-0001").unwrap().native_session_id));
    // Hidden: no branch, nothing on the thread's branch, and the worktree was not disturbed.
    assert!(!git(&h.repo, &["branch", "--all"]).contains("checkpoint"));
    let branch = h.thread("t-0001").unwrap().branch.unwrap();
    assert!(!git(&h.repo, &["log", "--format=%H", &branch]).contains(rows[2].oid.as_deref().unwrap()));
    assert!(git(&wt(&h, "t-0001"), &["status", "--porcelain"]).contains("?? untracked.txt"), "the untracked file is still untracked");
    // The UI is given the list, and files are available for this thread.
    h.wait("the event the UI is sent", 5.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::Checkpoints { tid, items, files_note: None, .. } if tid == "t-0001" && items.len() == 3)));
}

#[test]
fn revert_files_chat_or_both_and_every_revert_is_undoable() {
    let mut h = two_turns("p4-revert");
    let dir = wt(&h, "t-0001");
    let session_a = h.thread("t-0001").unwrap().native_session_id;
    let has_report = |h: &H, s: &str| h.transcript("t-0001").iter().any(|i| i.kind == "report" && i.text.contains(s));

    // Files only, to turn 1: the files go back, the chat stays, and the revert was checkpointed first.
    revert_done(&mut h, "t-0001", 2, RevertWhat::Files);
    assert!(file(&dir, "a.txt").as_deref() == Some("one\n") && cps(&h, "t-0001").len() == 4);
    assert!(file(&dir, "sub/b.txt").is_none() && !dir.join("sub").exists(), "a file created since is gone");
    assert_eq!(file(&dir, "untracked.txt").as_deref(), Some("never committed\n"), "an untracked file of that turn is kept");
    assert!(has_report(&h, "Did turn two"), "the chat is untouched");
    let before = cps(&h, "t-0001").pop().unwrap();
    assert_eq!((before.kind.as_str(), before.summary.as_str()), ("before_revert", "Before reverting files to turn 1"));
    assert!(h.transcript("t-0001").iter().any(|i| i.kind == "system" && i.text.starts_with("Reverted files to turn 1.") && i.text.contains("To undo")));
    // Undo it: revert to the checkpoint the revert took.
    // (A revert never trips the outside-change check for the next one: `revert_done` asserts it.)
    revert_done(&mut h, "t-0001", before.id, RevertWhat::Files);
    assert!(file(&dir, "a.txt").as_deref() == Some("two\n") && file(&dir, "sub/b.txt").is_some());

    // Chat only, to turn 1: the transcript goes back, the files stay, the agent starts afresh.
    let n = cps(&h, "t-0001").len();
    revert_done(&mut h, "t-0001", 2, RevertWhat::Chat);
    assert!(!has_report(&h, "Did turn two") && cps(&h, "t-0001").len() == n + 1);
    assert!(has_report(&h, "Did turn one"));
    assert_eq!(file(&dir, "a.txt").as_deref(), Some("two\n"), "files untouched");
    let t = h.thread("t-0001").unwrap();
    assert!(t.native_session_id != session_a && !t.started && t.reseed, "a fresh provider session, to be briefed");
    let chat_undo = cps(&h, "t-0001").pop().unwrap();
    assert_eq!(chat_undo.summary, "Before reverting chat to turn 1");
    // Its next message carries the conversation so far, and only that.
    h.send_thread("t-0001", "turn three");
    h.wait("turn three on the new session", 30.0, |h| has_report(h, "Did turn three"));
    let call = h.thread_calls("t-0001").pop().unwrap();
    assert_eq!(call["resume"], false);
    let sent = call["stdin"].as_array().unwrap().iter().find(|l| l["type"] == "user").unwrap().to_string();
    assert!(sent.contains("<conversation_so_far>") && sent.contains("Did turn one") && !sent.contains("Did turn two"), "{sent}");
    assert!(!h.thread("t-0001").unwrap().reseed);
    // Undo the chat revert: the whole conversation is back, on the original session.
    revert_done(&mut h, "t-0001", chat_undo.id, RevertWhat::Chat);
    assert!(has_report(&h, "Did turn two") && !has_report(&h, "Did turn three"));
    let t = h.thread("t-0001").unwrap();
    assert!(t.native_session_id == session_a && t.started && !t.reseed, "the original session is that point in time");
    h.send_thread("t-0001", "turn four");
    h.wait("turn four", 30.0, |h| has_report(h, "Did turn four"));
    let call = h.thread_calls("t-0001").pop().unwrap();
    assert_eq!((call["resume"].as_bool(), call["session_id"].as_str()), (Some(true), Some(session_a.as_str())));
    assert!(!call["stdin"].to_string().contains("<conversation_so_far>"));

    // Both, to the start: base files, empty conversation.
    revert_done(&mut h, "t-0001", 1, RevertWhat::Both);
    assert!(file(&dir, "a.txt").is_none() && !has_report(&h, "Did turn one"));
    assert!(file(&dir, "untracked.txt").is_none() && file(&dir, "README.md").is_some());
    let tr = h.transcript("t-0001");
    assert!(tr.iter().all(|i| i.kind == "system"), "only the revert's own notes remain: {tr:?}");
    // History was not rewritten: the commit from turn one is still on the branch, and the
    // restored files are an uncommitted difference from it.
    let t = h.thread("t-0001").unwrap();
    assert_eq!((t.state, t.git.ahead, t.git.dirty), (ReadyForReview, 1, true));
    // Nothing outside the thread's worktree and transcript was touched.
    assert_eq!(git(&h.repo, &["status", "--porcelain"]), "");
    assert_eq!(file(&h.repo, "README.md").as_deref(), Some("hello\n"));
}

#[test]
fn a_files_revert_stops_on_changes_made_outside_the_thread_and_while_it_works() {
    let rules = json!([
        coord("build", "Started.", json!([start("Build it", "turn one")])),
        quiet_reports(),
        thread_rule("turn one", json!([{"fs": {"write": "a.txt", "content": "one\n"}}, {"report": {"status": "done", "summary": "Did turn one"}}])),
        thread_rule("long turn", json!([{"text": "tick ", "delay_ms": 50, "repeat": 200}])),
    ]);
    let mut h = H::new("p4-conflict", rules);
    h.send("build it");
    h.wait("turn one", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state == ReadyForReview) && cps(h, "t-0001").len() == 2);
    let dir = wt(&h, "t-0001");
    // Someone edits the worktree by hand after the thread's turn.
    std::fs::write(dir.join("hand.txt"), "mine\n").unwrap();
    std::fs::write(dir.join("a.txt"), "edited by hand\n").unwrap();
    revert(&h, "t-0001", 1, RevertWhat::Both);
    h.wait("the revert stopped", 10.0, |h| blocked(h).is_some());
    let why = blocked(&h).unwrap();
    assert!(why.starts_with("Nothing was reverted.") && why.contains("a.txt") && why.contains("hand.txt") && why.contains("outside the thread"), "{why}");
    // R4.13: the event carries the files themselves, so the banner can say one sentence and
    // keep the names behind Details.
    let mut changed = blocked_files(&h).unwrap();
    changed.sort();
    assert_eq!(changed, ["a.txt", "hand.txt"]);
    // Never a force: the hand edits are there, the chat too, and no checkpoint was written.
    assert_eq!((file(&dir, "hand.txt").as_deref(), file(&dir, "a.txt").as_deref()), (Some("mine\n"), Some("edited by hand\n")));
    assert_eq!(cps(&h, "t-0001").len(), 2);
    assert!(h.transcript("t-0001").iter().any(|i| i.kind == "report"));
    // The chat alone can still be reverted: that touches no file.
    h.events.clear();
    revert_done(&mut h, "t-0001", 1, RevertWhat::Chat);
    assert!(!h.transcript("t-0001").iter().any(|i| i.kind == "report"));
    assert_eq!(file(&dir, "hand.txt").as_deref(), Some("mine\n"));

    // And nothing is reverted under a running turn.
    h.send_thread("t-0001", "long turn");
    h.wait("working", 20.0, |h| working(h, "t-0001"));
    revert(&h, "t-0001", 1, RevertWhat::Chat);
    h.wait("refused while working", 10.0, |h| blocked(h).is_some_and(|b| b.contains("is working")));
    assert_eq!(blocked_files(&h), Some(Vec::new()), "any other refusal names no files");
    h.cmd(Command::StopThread { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("stopped", 10.0, |h| h.state("t-0001") == Some(Stopped));
    // The interrupted turn is checkpointed too, so its leftovers are the thread's own.
    h.wait("the stop checkpointed", 10.0, |h| cps(h, "t-0001").last().is_some_and(|c| c.summary == "Stopped before it finished"));
}

#[test]
fn a_thread_without_its_own_worktree_says_its_files_are_not_checkpointed() {
    let rules = json!([
        coord("build", "Started.", json!([start("In place", "turn one")])),
        quiet_reports(),
        thread_rule("turn one", json!([{"fs": {"write": "inplace.txt", "content": "x\n"}}, {"report": {"status": "done", "summary": "Did turn one"}}])),
    ]);
    let mut h = H::new("p4-noworktree", rules);
    let mut repos = h.project().repos;
    repos[0].use_worktree = false;
    h.cmd(Command::UpdateProject { slug: "demo".into(), patch: loom_core::hub::ProjectPatch { repos: Some(repos), ..Default::default() } });
    h.wait("worktrees off", 5.0, |h| !h.project().repos[0].use_worktree);
    h.send("build it");
    h.wait("turn one", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1) && !cps(h, "t-0001").is_empty());
    let note = h.events.iter().rev().find_map(|e| if let UiEvent::Checkpoints { files_note, .. } = e { files_note.clone() } else { None }).expect("a note in place of file snapshots");
    assert!(note.contains("works directly in the `demo` repository") && note.contains("not checkpointed"), "{note}");
    let rows = cps(&h, "t-0001");
    assert!(rows.iter().all(|c| c.oid.is_none()) && list_refs(&h.repo, "refs/loom/checkpoints/").is_empty(), "no snapshot of a checkout the thread does not own");
    let id = rows.last().unwrap().id;
    revert(&h, "t-0001", id, RevertWhat::Files);
    h.wait("refused with the reason", 10.0, |h| blocked(h).is_some_and(|b| b.starts_with("Nothing was reverted.") && b.contains("works directly in")));
    assert_eq!(file(&h.repo, "inplace.txt").as_deref(), Some("x\n"));
}

#[test]
fn checkpoints_stay_out_of_the_merge_survive_a_pause_and_are_pruned_with_the_project() {
    let rules = json!([
        coord("build", "Started.", json!([start("Build it", "turn one"), {"type": "start_thread", "title": "Notes", "prompt": "write notes", "kind": "research"}])),
        quiet_reports(),
        thread_rule("turn one", work_script("a.txt", "Did turn one")),
        thread_rule("write notes", json!([{"fs": {"write": "notes.md", "content": "v1\n"}}, {"report": {"status": "done", "summary": "Wrote notes"}}])),
        thread_rule("more notes", json!([{"fs": {"write": "notes.md", "content": "v2\n"}}, {"fs": {"write": "extra.md", "content": "x\n"}}, {"report": {"status": "done", "summary": "More notes"}}])),
    ]);
    let mut h = H::new("p4-merge", rules);
    h.send("build it");
    h.wait("both threads", 30.0, |h| h.state("t-0001") == Some(ReadyForReview) && h.thread("t-0002").is_some_and(|t| t.turns == 1));
    // A research thread has no repository: its snapshots live in a private one beside it.
    h.send_thread("t-0002", "more notes");
    h.wait("more notes", 30.0, |h| h.thread("t-0002").is_some_and(|t| t.turns == 2) && cps(h, "t-0002").len() == 3);
    let work = wt(&h, "t-0002");
    assert!(h.store.thread_dir("demo", "t-0002").join("checkpoints.git/HEAD").exists() && !work.join(".git").exists());
    revert_done(&mut h, "t-0002", 2, RevertWhat::Files);
    assert!(file(&work, "notes.md").as_deref() == Some("v1\n") && file(&work, "extra.md").is_none());

    // Merge the code thread: the checkpoints are not part of what lands.
    let oids: Vec<String> = cps(&h, "t-0001").iter().filter_map(|c| c.oid.clone()).collect();
    assert_eq!(oids.len(), 2);
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("merged", 15.0, |h| h.state("t-0001") == Some(Resolved));
    let main_log = git(&h.repo, &["log", "--format=%H", "main"]);
    assert!(oids.iter().all(|o| !main_log.contains(o.as_str())), "no checkpoint commit is on the base branch");
    assert!(!git(&h.repo, &["log", "--format=%s", "main"]).contains("Loom checkpoint"));
    assert_eq!(list_refs(&h.repo, "refs/loom/checkpoints/demo/t-0001/").len(), 2, "they are still there after the merge");
    // Pause keeps them.
    h.cmd(Command::Pause { slug: "demo".into() });
    h.wait("paused", 5.0, |h| h.project().status == loom_core::model::ProjectStatus::Paused);
    assert_eq!(list_refs(&h.repo, "refs/loom/checkpoints/").len(), 2);
    // Delete removes them (and keeps the branch, as before).
    h.cmd(Command::Delete { slug: "demo".into(), remove_worktrees: false });
    h.wait("deleted", 10.0, |h| h.store.load_project("demo").is_err());
    assert!(list_refs(&h.repo, "refs/loom/checkpoints/").is_empty(), "pruned with the project");
    assert!(git(&h.repo, &["branch", "--list", "loom/demo/*"]).contains("t-0001"));
}

// ---- P5: diff line annotation -----------------------------------------------------------------

use loom_core::comments::DiffComment;

fn comments(h: &H) -> Vec<DiffComment> {
    h.events.iter().rev().find_map(|e| if let UiEvent::Comments { tid, items, .. } = e { (tid == "t-0001").then(|| items.clone()) } else { None }).unwrap_or_default()
}

fn add_comment(h: &H, path: &str, side: &str, line: u32, text: &str) {
    h.cmd(Command::AddComment { slug: "demo".into(), tid: "t-0001".into(), path: path.into(), side: side.into(), line, end_line: line, line_text: "the line".into(), text: text.into() });
}

fn feedback_messages(h: &H) -> Vec<String> {
    h.thread_calls("t-0001").iter().flat_map(|c| c["stdin"].as_array().cloned().unwrap_or_default()).filter(|l| l["type"] == "user" || l["type"] == "prompt").map(|l| l.to_string()).filter(|l| l.contains("Review feedback on your changes")).collect()
}

fn comment_rules() -> Value {
    json!([
        coord("build", "Started.", json!([start("Build it", "turn one")])),
        quiet_reports(),
        thread_rule("Review feedback", json!([{"fs": {"write": "a.txt", "content": "addressed\n"}}, {"report": {"status": "done", "summary": "Addressed the feedback"}}])),
        thread_rule("turn one", work_script("a.txt", "Did turn one")),
    ])
}

#[test]
fn diff_comments_are_saved_per_thread_resolved_by_hand_and_sent_as_one_batch() {
    let mut h = H::new("p5-comments", comment_rules());
    h.send("build it");
    h.wait("turn one", 30.0, |h| h.state("t-0001") == Some(ReadyForReview));
    add_comment(&h, "a.txt", "new", 1, "Explain why this file exists.");
    add_comment(&h, "README.md", "old", 1, "Keep the greeting.");
    add_comment(&h, "a.txt", "new", 1, "Already handled, never mind.");
    h.wait("three comments", 5.0, |h| comments(h).len() == 3);
    assert!(comments(&h).iter().all(|c| c.is_open() && c.sent.is_none()));
    assert!(h.store.thread_dir("demo", "t-0001").join("comments.json").exists(), "saved with the thread");
    // Resolving is manual: the reviewer checks one off.
    let never_mind = comments(&h).iter().find(|c| c.text.starts_with("Already")).unwrap().id;
    h.cmd(Command::SetCommentState { slug: "demo".into(), tid: "t-0001".into(), id: never_mind, resolved: true });
    h.wait("one resolved", 5.0, |h| comments(h).iter().filter(|c| !c.is_open()).count() == 1);
    assert_eq!(loom_core::comments::count_text(&comments(&h)), "2 open comments · 1 resolved");

    // Send: one message, a numbered list of file:line references, as review feedback.
    h.cmd(Command::SendComments { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("the thread addressed it", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.last_report == "Addressed the feedback"));
    let sent = feedback_messages(&h);
    assert_eq!(sent.len(), 1, "one batched message: {sent:?}");
    let msg = &sent[0];
    assert!(msg.contains("Review feedback on your changes: 2 comments on the diff."), "{msg}");
    assert!(msg.contains("1. README.md:1 (removed line)") && msg.contains("Keep the greeting."), "{msg}");
    assert!(msg.contains("2. a.txt:1") && msg.contains("Explain why this file exists."), "{msg}");
    assert!(!msg.contains("never mind"), "a resolved comment is not sent");
    // It is in the thread's own transcript, like any message to it.
    assert!(h.transcript("t-0001").iter().any(|i| i.kind == "user" && i.text.starts_with("Review feedback on your changes")));
    // Sent comments remain, marked as sent; sending did not resolve them.
    let after = comments(&h);
    assert_eq!(after.len(), 3);
    assert_eq!(after.iter().filter(|c| c.sent.is_some()).count(), 2);
    assert!(after.iter().filter(|c| c.sent.is_some()).all(|c| c.is_open()), "the agent addressing a comment does not check it off; the reviewer does");
    // Nothing is sent twice.
    h.cmd(Command::SendComments { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("the nothing-to-send notice", 5.0, |h| h.toasts().iter().any(|t| t.contains("no open comments left to send")));
    assert_eq!(feedback_messages(&h).len(), 1);
    // A new comment after that is its own batch of one.
    add_comment(&h, "a.txt", "new", 1, "One more thing.");
    h.wait("four comments", 5.0, |h| comments(h).len() == 4);
    h.cmd(Command::SendComments { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("the second batch", 20.0, |h| feedback_messages(h).len() == 2);
    assert!(feedback_messages(&h)[1].contains("1 comment on the diff") && !feedback_messages(&h)[1].contains("Keep the greeting."));
    // Reopen, delete, and a restart keeps what is left.
    h.cmd(Command::SetCommentState { slug: "demo".into(), tid: "t-0001".into(), id: never_mind, resolved: false });
    h.cmd(Command::DeleteComment { slug: "demo".into(), tid: "t-0001".into(), id: never_mind });
    h.wait("deleted", 5.0, |h| comments(h).len() == 3);
    h.restart();
    h.cmd(Command::LoadReview { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("comments after a restart", 10.0, |h| comments(h).len() == 3 && comments(h).iter().filter(|c| c.sent.is_some()).count() == 3);
}

#[test]
fn diff_comments_reach_a_pi_thread_the_same_way() {
    use loom_core::hub::ProjectPatch;
    use loom_core::model::AgentChoice;
    let mut h = H::new("p5-pi", comment_rules());
    h.cmd(Command::UpdateProject { slug: "demo".into(), patch: ProjectPatch { threads: Some(AgentChoice { provider: "pi".into(), model: "haiku".into(), effort: "low".into() }), ..Default::default() } });
    h.wait("pi threads", 5.0, |h| h.project().threads.provider == "pi");
    h.send("build it");
    h.wait("turn one on pi", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.provider == "pi" && t.state == ReadyForReview));
    add_comment(&h, "a.txt", "new", 1, "Explain why this file exists.");
    h.wait("the comment", 5.0, |h| comments(h).len() == 1);
    h.cmd(Command::SendComments { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("pi addressed it", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.last_report == "Addressed the feedback"));
    let sent = feedback_messages(&h);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("1. a.txt:1") && sent[0].contains("Explain why this file exists."), "{}", sent[0]);
    assert!(comments(&h)[0].sent.is_some());
}
