//! Phase 2 (Tier 1) hub behaviour, against the fake CLI: the activity stream behind the strip,
//! usage-limit park and resume, composer send modes, per-turn checkpoints and diff comments.

mod common;
use common::*;
use loom_core::hub::UiEvent;
use loom_core::model::StateKind::*;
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
    h.thread_sent(tid).iter().filter(|t| t.contains(needle)).count()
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
    h.wait("parked on the limit", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.state.kind() == WaitingOnYou && t.state.park().is_some()));
    let t1 = loom_core::now();
    let park = h.thread("t-0001").unwrap().state.park().cloned().unwrap();
    assert!(park.auto, "a reported reset arms auto-resume");
    let resets = park.resets_at.expect("the reported reset time is kept");
    // Both times fall between sending and seeing the park (a loaded machine stretches that span).
    assert!((t0 + 3600 - 1..=t1 + 3600 + 1).contains(&resets) && (t0 - 1..=t1 + 1).contains(&park.since), "resets {resets}, since {}, sent {t0}, seen {t1}", park.since);
    assert!(h.transcript("t-0001").iter().any(|i| i.kind() == "system" && i.text().contains("This thread is parked") && i.text().contains("nothing will be re-sent")));

    // Quit and relaunch: the park is still there, with its reset time, and nothing is replayed.
    h.restart();
    h.wall_clock();
    h.wait("the project after restart", 10.0, |h| h.thread("t-0001").is_some());
    let t = h.thread("t-0001").unwrap();
    assert_eq!((t.state.kind(), t.state.park().cloned()), (WaitingOnYou, Some(park.clone())), "the park survives a restart");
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
    assert!(t.state.park().is_none() && t.state.park().and_then(|p| p.armed()).is_none());
    assert!(h.transcript("t-0001").iter().any(|i| i.kind() == "system" && i.text() == "Resumed after the limit reset."));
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
    h.wait("parked", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.state.kind() == WaitingOnYou && t.state.park().is_some()));
    let t = h.thread("t-0001").unwrap();
    let park = t.state.park().unwrap();
    assert_eq!((park.resets_at, park.auto), (None, false));
    assert!(t.state.park().and_then(|p| p.armed()).is_none());
    assert!(h.transcript("t-0001").iter().any(|i| i.text().contains("did not report a reset time") && i.text().contains("manual resume only")), "it says exactly that");
    // No amount of waiting resumes it.
    h.advance(7 * 86_400);
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!((h.state("t-0001"), h.thread("t-0001").unwrap().turns), (Some(WaitingOnYou), 1));
    // The user resumes it.
    h.cmd(loom_core::hub::Command::ContinueAfterLimit { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("resumed by hand", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    assert!(h.transcript("t-0001").iter().any(|i| i.text() == "Resumed by you."));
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
    h.cmd(loom_core::hub::Command::UpdateProject { slug: "demo".into(), edit: loom_core::hub::ProjectEdit::AutoContinueOnLimit(false) });
    h.send("this will be limited");
    h.wait("parked", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.state.park().is_some()));
    let park = h.thread("t-0001").unwrap().state.park().cloned().unwrap();
    assert!(park.resets_at.is_some() && !park.auto);
    assert!(h.transcript("t-0001").iter().any(|i| i.text().contains("manual resume only (auto-resume is off for this project)")));
    h.advance(3600);
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert_eq!(h.thread("t-0001").unwrap().turns, 1);
}

#[test]
fn a_pi_thread_that_hits_its_limit_parks_for_manual_resume_and_reports_no_meters() {
    use loom_core::hub::{Command, ProjectEdit};
    use loom_core::model::AgentChoice;
    let rules = json!([
        coord("pi job", "Started on pi.", json!([start("Pi job", "do the pi work")])),
        quiet_reports(),
        thread_rule("do the pi work", json!([{"text": "working"}, {"rate_limit": {"status": "rejected"}}])),
        thread_rule("limit has reset", json!([{"report": {"status": "done", "summary": "Pi finished"}}])),
    ]);
    let mut h = H::new("p2-pi", rules);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Threads(AgentChoice { provider: "pi".into(), model: "haiku".into(), effort: "low".into() }) });
    h.wait("pi threads", 5.0, |h| h.eff().threads.provider == "pi");
    h.send("a pi job please");
    h.wait("the pi thread parked", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.provider == "pi" && t.state.park().is_some()));
    // pi's RPC says a limit was hit but never when it resets: manual resume only, and no meters.
    let park = h.thread("t-0001").unwrap().state.park().cloned().unwrap();
    assert_eq!((park.resets_at, park.auto), (None, false));
    h.cmd(Command::ContinueAfterLimit { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("resumed by hand", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state.park().is_none() && t.state.kind() != WaitingOnYou));
}

// ---- P3: composer send modes ------------------------------------------------------------------

use loom_core::hub::{Command, SendMode, Target};

fn send_with(h: &H, tid: &str, text: &str, mode: SendMode) {
    h.cmd(Command::Send { slug: "demo".into(), target: Target::Thread(tid.into()), text: text.into(), mode });
}

fn working(h: &H, tid: &str) -> bool {
    h.state(tid) == Some(Working) && activity(h).last().is_some_and(|l| l.iter().any(|a| a.tid == tid))
}

fn steered(h: &H, tid: &str) -> Vec<String> {
    h.thread_calls(tid).iter().flat_map(|c| c["steered"].as_array().cloned().unwrap_or_default()).filter_map(|s| s["text"].as_str().map(user_words)).collect()
}

/// A delivered message without the `<loom_status/>` line Loom puts first.
fn user_words(text: &str) -> String {
    match text.strip_prefix("<loom_status ").and_then(|rest| rest.split_once("/>\n")) {
        Some((_, words)) => words.to_owned(),
        None => text.to_owned(),
    }
}

fn fake_turns(h: &H, tid: &str) -> Vec<String> {
    h.thread_calls(tid).iter().flat_map(|c| c["turns"].as_array().cloned().unwrap_or_default()).filter_map(|s| s["text"].as_str().map(user_words)).collect()
}

#[test]
fn enter_steers_the_running_turn_and_no_second_turn_is_owed() {
    let tool = Gate::new("p3-steer-tool");
    let rules = json!([
        coord("long job", "Started.", json!([start("Long job", "do the long job")])),
        quiet_reports(),
        thread_rule("do the long job", json!([
            {"text": "Starting.", "delay_ms": 5},
            {"tool": "Bash", "input": {"command": "sleep 1"}, "run_until": tool.path(), "result": "ok"},
            {"report": {"status": "done", "summary": "Long job done"}}
        ])),
    ]);
    let mut h = H::new("p3-steer", rules);
    h.send("a long job please");
    h.wait("the tool running", 20.0, |h| working(h, "t-0001") && activity(h).last().unwrap().iter().any(|a| a.action == "running sleep 1"));
    send_with(&h, "t-0001", "also update the changelog", SendMode::Steer);
    h.wait("the message reached the running worker", 20.0, |h| h.thread_sent("t-0001").iter().any(|s| s.contains("also update the changelog")));
    tool.open();
    h.wait("the turn to end", 20.0, |h| h.state("t-0001") == Some(Idle));
    // The fake CLI, like the real one, took the message into the running turn at the tool boundary.
    assert_eq!(steered(&h, "t-0001"), ["also update the changelog"]);
    assert_eq!(fake_turns(&h, "t-0001").len(), 1, "one turn, not two");
    let raw = h.thread_calls("t-0001")[0]["turns"][0]["text"].as_str().unwrap_or_default().to_owned();
    assert!(raw.starts_with("<loom_status now=\"") && raw.contains(" stall_after=\"20 min\"/>\ndo the long job"), "{raw}");
    assert_eq!(h.thread("t-0001").unwrap().turns, 1);
    let tr = h.transcript("t-0001");
    let msg = tr.iter().find(|i| i.kind() == "user" && i.text() == "also update the changelog").unwrap();
    assert_eq!((msg.status().as_str(), msg.detail().as_str()), ("sent", "steered"));
    assert!(tr.iter().any(|i| i.kind() == "assistant" && i.text().starts_with("Noted: ") && i.text().contains("/>\nalso update the changelog")));
    // The worker slot is not held for a turn that will never come.
    h.wait("no activity", 5.0, |h| activity(h).last().is_some_and(|l| l.is_empty()));
    h.cmd(Command::StartThread { slug: "demo".into(), title: "Next".into(), prompt: "anything".into(), repo: None });
    h.cmd(Command::StartThread { slug: "demo".into(), title: "Next 2".into(), prompt: "anything".into(), repo: None });
    h.wait("both later threads ran", 20.0, |h| h.thread("t-0002").is_some_and(|t| t.turns == 1) && h.thread("t-0003").is_some_and(|t| t.turns == 1));
}

#[test]
fn option_enter_queues_until_the_turn_ends_and_a_queued_message_can_be_removed() {
    let tool = Gate::new("p3-queue-tool");
    let rules = json!([
        coord("long job", "Started.", json!([start("Long job", "do the long job")])),
        quiet_reports(),
        // Runs until the three messages are queued, counted and one removed, however loaded the
        // machine is.
        thread_rule("do the long job", json!([{"tool": "Bash", "input": {"command": "sleep 1"}, "run_until": tool.path(), "result": "ok"}, {"report": {"status": "done", "summary": "Long job done"}}])),
        thread_rule("second request", json!([{"report": {"status": "done", "summary": "Second done"}}])),
        thread_rule("third request", json!([{"report": {"status": "done", "summary": "Third done"}}])),
    ]);
    let mut h = H::new("p3-queue", rules);
    h.send("a long job please");
    h.wait("working", 20.0, |h| working(h, "t-0001"));
    send_with(&h, "t-0001", "second request", SendMode::Queue);
    send_with(&h, "t-0001", "dropped request", SendMode::Queue);
    send_with(&h, "t-0001", "third request", SendMode::Queue);
    let queued = |h: &H| h.transcript("t-0001").iter().filter(|i| i.kind() == "user" && i.status() == "queued").map(|i| (i.n, i.text().to_owned())).collect::<Vec<_>>();
    h.wait("three queued", 5.0, |h| queued(h).len() == 3);
    h.wait("the strip is told", 5.0, |h| activity(h).last().is_some_and(|l| l.iter().any(|a| a.tid == "t-0001" && a.queued == 3)));
    // Held by Loom: nothing was written to the worker.
    let user_lines = |h: &H| sent_records(&h.thread_calls("t-0001").into_iter().take(1).collect::<Vec<_>>()).len();
    // The fake CLI logs its stdin as it reads it: wait for the first prompt to be logged.
    h.wait("the first prompt logged", 5.0, |h| user_lines(h) >= 1);
    let written = user_lines(&h);
    assert_eq!(written, 1, "held by Loom: {}", h.dump());
    let dropped = queued(&h).iter().find(|(_, t)| t == "dropped request").unwrap().0;
    h.cmd(Command::RemoveQueued { slug: "demo".into(), target: loom_core::model::Target::Thread("t-0001".into()), id: dropped });
    h.wait("removed", 5.0, |h| queued(h).len() == 2);
    // The turn ends: the queued messages go, one per turn, in order.
    tool.open();
    h.wait("all three turns", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 3 && t.state.kind() == Idle));
    assert_eq!(fake_turns(&h, "t-0001"), ["do the long job", "second request", "third request"]);
    assert!(steered(&h, "t-0001").is_empty(), "queued is not steered");
    let tr = h.transcript("t-0001");
    assert_eq!(tr.iter().find(|i| i.text() == "dropped request").unwrap().status(), "removed");
    assert!(queued(&h).is_empty());
}

#[test]
fn cmd_enter_interrupts_the_running_turn_and_then_sends() {
    let rules = json!([
        coord("long job", "Started.", json!([start("Long job", "do the long job")])),
        quiet_reports(),
        // A 60 s turn: being well under that proves the interrupt, even on a loaded machine.
        thread_rule("do the long job", json!([{"text": "tick ", "delay_ms": 50, "repeat": 1200}, {"report": {"status": "done", "summary": "never"}}])),
        thread_rule("do this instead", json!([{"report": {"status": "done", "summary": "Did the other thing"}}])),
    ]);
    let mut h = H::new("p3-interrupt", rules);
    h.send("a long job please");
    h.wait("working", 20.0, |h| working(h, "t-0001"));
    let sid = h.thread("t-0001").unwrap().native_session_id;
    let t0 = std::time::Instant::now();
    send_with(&h, "t-0001", "do this instead", SendMode::Interrupt);
    h.wait("the new turn finished", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state.kind() == Idle && t.last_report == "Did the other thing"));
    assert!(t0.elapsed().as_secs_f64() < 30.0, "the 60 s turn was cut short ({:?})", t0.elapsed());
    let tr = h.transcript("t-0001");
    let stopped = tr.iter().position(|i| i.kind() == "system" && i.text() == "Stopped.").expect("the interrupted turn is recorded");
    let sent = tr.iter().position(|i| i.kind() == "user" && i.text() == "do this instead").unwrap();
    assert_eq!(tr[sent].status(), "sent");
    assert!(tr.iter().skip(stopped).any(|i| i.kind() == "report" && i.text().contains("Did the other thing")));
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
    h.wait("queued", 5.0, |h| h.transcript("t-0001").iter().any(|i| i.status() == "queued"));
    h.cmd(Command::StopThread { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("stopped", 10.0, |h| h.state("t-0001") == Some(Stopped));
    std::thread::sleep(std::time::Duration::from_millis(400));
    let item = h.transcript("t-0001").into_iter().find(|i| i.text() == "later request").unwrap();
    assert_eq!(item.status(), "queued", "a stop does not send what was queued behind the turn");
    assert_eq!(fake_turns(&h, "t-0001").len(), 1);
    // Quit and relaunch: still queued, still not sent.
    h.restart();
    h.wait("the project after restart", 10.0, |h| h.thread("t-0001").is_some());
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert_eq!(h.transcript("t-0001").into_iter().find(|i| i.text() == "later request").unwrap().status(), "queued");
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
    let user = |text: &str, mode| Command::Send { slug: "demo".into(), target: Target::Coordinator, text: text.into(), mode };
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
    h.cmd(Command::RemoveQueued { slug: "demo".into(), target: loom_core::model::Target::Coordinator, id: dropped });
    h.wait("all answered", 30.0, |h| h.conv_has("coordinator", "Third answer."));
    assert!(h.conv_has("coordinator", "First answer.") && h.conv_has("coordinator", "Second answer."));
    assert!(!h.conv().iter().any(|e| e.text().contains("dropped question")), "the removed message was never sent");
    assert!(held(&h).is_empty());
    let order: Vec<String> = h.conv().iter().filter(|e| e.kind() == "user").map(|e| e.text().to_owned()).collect();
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
fn a_queued_attachment_is_copied_at_once_shown_clean_and_noted_to_the_coordinator_on_release() {
    let held = |h: &H| h.events.iter().rev().find_map(|e| if let UiEvent::CoordQueue { items, .. } = e { Some(items.clone()) } else { None }).unwrap_or_default();
    let rules = json!([
        {"when": {"role": "coordinator", "event_contains": "first question"}, "delay_ms": 900, "envelope": {"say": "First answer.", "actions": []}},
        coord("[Attachments:", "Saw the file.", json!([])),
    ]);
    let mut h = H::new("p3-held-attach", rules);
    let shot = h.home.join("shot.png");
    std::fs::write(&shot, b"png bytes").unwrap();
    let typed = format!("look at {}", shot.display());
    h.cmd(Command::Send { slug: "demo".into(), target: Target::Coordinator, text: "first question".into(), mode: SendMode::Queue });
    h.wait("the first turn running", 10.0, |h| h.conv_has("user", "first question"));
    h.cmd(Command::Send { slug: "demo".into(), target: Target::Coordinator, text: typed.clone(), mode: SendMode::Queue });
    h.wait("held", 5.0, |h| held(h).len() == 1);
    // The row shows what was typed, and the file is already in the project (a pasted image's
    // temp file could be gone by the time the turn is free).
    let row = held(&h).remove(0);
    assert_eq!(row.text, typed);
    assert_eq!(row.attachments.len(), 1);
    let copy = h.home.join("projects/demo/attachments/shot.png");
    assert_eq!(std::fs::read(&copy).unwrap(), b"png bytes");
    std::fs::remove_file(&shot).unwrap();

    h.wait("answered", 30.0, |h| h.conv_has("coordinator", "Saw the file."));
    // The conversation keeps the text clean, with the paths beside it.
    let user = h.conv().into_iter().find(|e| e.kind() == "user" && e.text() == typed).expect("the released message is in the conversation");
    assert_eq!(user.attachments(), vec![format!("{} (copy of {})", copy.display(), shot.display())]);
    assert!(h.conv().iter().all(|e| !e.text().contains("[Attachments:") && !e.text().contains("Read tool")), "no coordinator instructions in the chat");
    // The turn still got the note, once, naming the copy.
    let prompt = h.coordinator_prompts().into_iter().find(|p| p.contains("<event type=\"user_message\">\nlook at")).expect("a turn for the released message");
    assert_eq!(prompt.matches("open each with the Read tool").count(), 1, "the instructions are in the event only, not in the history");
    assert!(prompt.contains(&format!("\n- {} (copy of", copy.display())), "{prompt}");
    assert!(prompt.contains("[attached: "), "the history lists the paths without the instructions");
}

#[test]
fn pi_threads_steer_natively_and_queue_the_same_way() {
    use loom_core::hub::ProjectEdit;
    use loom_core::model::AgentChoice;
    let rules = json!([
        coord("pi job", "Started on pi.", json!([start("Pi job", "do the pi work")])),
        quiet_reports(),
        thread_rule("do the pi work", json!([{"sleep_ms": 800}, {"report": {"status": "done", "summary": "Pi finished"}}])),
        thread_rule("queued for pi", json!([{"report": {"status": "done", "summary": "Pi did the queued one"}}])),
    ]);
    let mut h = H::new("p3-pi", rules);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Threads(AgentChoice { provider: "pi".into(), model: "haiku".into(), effort: "low".into() }) });
    h.wait("pi threads", 5.0, |h| h.eff().threads.provider == "pi");
    h.send("a pi job please");
    h.wait("the pi thread working", 20.0, |h| working(h, "t-0001"));
    send_with(&h, "t-0001", "steer for pi", SendMode::Steer);
    send_with(&h, "t-0001", "queued for pi", SendMode::Queue);
    h.wait("the queued one ran after the turn", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.last_report == "Pi did the queued one"));
    let stdin: Vec<Value> = sent_records(&h.thread_calls("t-0001")).into_iter().filter(|l| l["type"] == "prompt").collect();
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

#[cfg(test)]
fn wt(h: &H, tid: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(h.thread(tid).expect("thread for worktree path").cwd)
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
    h.wait("turn one", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state.kind() == ReadyForReview) && cps(h, "t-0001").len() == 2);
    h.send_thread("t-0001", "turn two");
    h.wait("turn two", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state.kind() == ReadyForReview) && cps(h, "t-0001").len() == 3);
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
    let branch = h.thread("t-0001").unwrap().branch().unwrap().to_owned();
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
    let has_report = |h: &H, s: &str| h.transcript("t-0001").iter().any(|i| i.kind() == "report" && i.text().contains(s));

    // Files only, to turn 1: the files go back, the chat stays, and the revert was checkpointed first.
    revert_done(&mut h, "t-0001", 2, RevertWhat::Files);
    assert!(file(&dir, "a.txt").as_deref() == Some("one\n") && cps(&h, "t-0001").len() == 4);
    assert!(file(&dir, "sub/b.txt").is_none() && !dir.join("sub").exists(), "a file created since is gone");
    assert_eq!(file(&dir, "untracked.txt").as_deref(), Some("never committed\n"), "an untracked file of that turn is kept");
    assert!(has_report(&h, "Did turn two"), "the chat is untouched");
    let before = cps(&h, "t-0001").pop().unwrap();
    assert_eq!((before.kind.as_str(), before.summary.as_str()), ("before_revert", "Before reverting files to turn 1"));
    assert!(h.transcript("t-0001").iter().any(|i| i.kind() == "system" && i.text().starts_with("Reverted files to turn 1.") && i.text().contains("To undo")));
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
    let sent = sent_texts(std::slice::from_ref(&call)).into_iter().next().unwrap();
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
    assert!(tr.iter().all(|i| i.kind() == "system"), "only the revert's own notes remain: {tr:?}");
    // History was not rewritten: the commit from turn one is still on the branch, and the
    // restored files are an uncommitted difference from it.
    let t = h.thread("t-0001").unwrap();
    assert_eq!((t.state.kind(), t.git.ahead, t.git.dirty), (ReadyForReview, 1, true));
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
    h.wait("turn one", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state.kind() == ReadyForReview) && cps(h, "t-0001").len() == 2);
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
    assert!(h.transcript("t-0001").iter().any(|i| i.kind() == "report"));
    // The chat alone can still be reverted: that touches no file.
    h.events.clear();
    revert_done(&mut h, "t-0001", 1, RevertWhat::Chat);
    assert!(!h.transcript("t-0001").iter().any(|i| i.kind() == "report"));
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
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: loom_core::hub::ProjectEdit::Repos(repos) });
    h.wait("worktrees off", 5.0, |h| !h.project().repos[0].use_worktree);
    h.send("build it");
    let files_note = |h: &H| h.events.iter().rev().find_map(|e| if let UiEvent::Checkpoints { files_note, .. } = e { files_note.clone() } else { None });
    h.wait("turn one and its checkpoint note", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1) && !cps(h, "t-0001").is_empty() && files_note(h).is_some());
    let note = files_note(&h).expect("a note in place of file snapshots");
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
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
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
    h.cmd(Command::Delete { slug: "demo".into(), remove_worktrees: false, skip_teardown: false });
    h.wait("deleted", 10.0, |h| h.store.load_project("demo").is_err());
    assert!(list_refs(&h.repo, "refs/loom/checkpoints/").is_empty(), "pruned with the project");
    assert!(git(&h.repo, &["branch", "--list", "loom/demo/*"]).contains("t-0001"));
}

#[test]
fn a_thread_done_for_thirty_days_keeps_only_its_newest_file_snapshot() {
    let rules = json!([
        coord("build", "Started.", json!([start("Build it", "turn one")])),
        quiet_reports(),
        thread_rule("turn one", work_script("a.txt", "Did turn one")),
    ]);
    let mut h = H::new("p4-gc", rules);
    h.send("build it");
    h.wait("ready", 30.0, |h| h.state("t-0001") == Some(ReadyForReview));
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("merged", 15.0, |h| h.state("t-0001") == Some(Resolved));
    let prefix = loom_core::checkpoint::ref_prefix("demo", "t-0001");
    let before = cps(&h, "t-0001");
    assert_eq!(before.iter().filter(|c| c.oid.is_some()).count(), 2);
    assert_eq!(list_refs(&h.repo, &prefix).len(), 2);

    // 29 days on: the hourly sweep runs and keeps everything.
    h.advance(29 * 86_400);
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert_eq!(list_refs(&h.repo, &prefix).len(), 2, "under 30 days nothing is collected");

    // Past 30 days: only the newest snapshot keeps its ref; the older row says it has none.
    h.advance(2 * 86_400);
    h.wait("collected", 10.0, |h| list_refs(&h.repo, &prefix).len() == 1 && cps(h, "t-0001").iter().filter(|c| c.oid.is_some()).count() == 1);
    let after = cps(&h, "t-0001");
    assert_eq!(after.len(), before.len(), "every row stays, for chat reverts");
    assert_eq!(list_refs(&h.repo, &prefix), [before.last().unwrap().refname.clone().unwrap()]);
    assert_eq!(after.last().unwrap().oid, before.last().unwrap().oid);
    assert!(after[..after.len() - 1].iter().all(|c| c.oid.is_none() && c.refname.is_none()));
    assert_eq!(after.iter().map(|c| (&c.kind, c.transcript_n)).collect::<Vec<_>>(), before.iter().map(|c| (&c.kind, c.transcript_n)).collect::<Vec<_>>());
}

// ---- P5: diff line annotation -----------------------------------------------------------------

use loom_core::comments::DiffComment;

fn comments(h: &H) -> Vec<DiffComment> {
    h.events.iter().rev().find_map(|e| if let UiEvent::Comments { tid, items, .. } = e { (tid == "t-0001").then(|| items.clone()) } else { None }).unwrap_or_default()
}

fn add_comment(h: &H, path: &str, side: loom_core::comments::Side, line: u32, text: &str) {
    h.cmd(Command::Comment { slug: "demo".into(), tid: "t-0001".into(), op: loom_core::comments::CommentOp::Add { path: path.into(), side, line, end_line: line, line_text: "the line".into(), text: text.into() } });
}

fn feedback_messages(h: &H) -> Vec<String> {
    h.thread_sent("t-0001").into_iter().filter(|l| l.contains("Review feedback on your changes")).collect()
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
    add_comment(&h, "a.txt", loom_core::comments::Side::New, 1, "Explain why this file exists.");
    add_comment(&h, "README.md", loom_core::comments::Side::Old, 1, "Keep the greeting.");
    add_comment(&h, "a.txt", loom_core::comments::Side::New, 1, "Already handled, never mind.");
    h.wait("three comments", 5.0, |h| comments(h).len() == 3);
    assert!(comments(&h).iter().all(|c| c.is_open() && c.sent.is_none()));
    assert!(h.store.thread_dir("demo", "t-0001").join("comments.json").exists(), "saved with the thread");
    // Resolving is manual: the reviewer checks one off.
    let never_mind = comments(&h).iter().find(|c| c.text.starts_with("Already")).unwrap().id;
    h.cmd(Command::Comment { slug: "demo".into(), tid: "t-0001".into(), op: loom_core::comments::CommentOp::SetState { id: never_mind, resolved: true } });
    h.wait("one resolved", 5.0, |h| comments(h).iter().filter(|c| !c.is_open()).count() == 1);
    assert_eq!(loom_core::comments::count_text(&comments(&h)), "2 open comments · 1 resolved");

    // Send: one message, a numbered list of file:line references, as review feedback.
    h.cmd(Command::Comment { slug: "demo".into(), tid: "t-0001".into(), op: loom_core::comments::CommentOp::Send });
    h.wait("the thread addressed it", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.last_report == "Addressed the feedback"));
    let sent = feedback_messages(&h);
    assert_eq!(sent.len(), 1, "one batched message: {sent:?}");
    let msg = &sent[0];
    assert!(msg.contains("Review feedback on your changes: 2 comments on the diff."), "{msg}");
    assert!(msg.contains("1. README.md:1 (removed line)") && msg.contains("Keep the greeting."), "{msg}");
    assert!(msg.contains("2. a.txt:1") && msg.contains("Explain why this file exists."), "{msg}");
    assert!(!msg.contains("never mind"), "a resolved comment is not sent");
    // It is in the thread's own transcript, like any message to it.
    assert!(h.transcript("t-0001").iter().any(|i| i.kind() == "user" && i.text().starts_with("Review feedback on your changes")));
    // Sent comments remain, marked as sent; sending did not resolve them.
    let after = comments(&h);
    assert_eq!(after.len(), 3);
    assert_eq!(after.iter().filter(|c| c.sent.is_some()).count(), 2);
    assert!(after.iter().filter(|c| c.sent.is_some()).all(|c| c.is_open()), "the agent addressing a comment does not check it off; the reviewer does");
    // Nothing is sent twice.
    h.cmd(Command::Comment { slug: "demo".into(), tid: "t-0001".into(), op: loom_core::comments::CommentOp::Send });
    h.wait("the nothing-to-send notice", 5.0, |h| h.toasts().iter().any(|t| t.contains("no open comments left to send")));
    assert_eq!(feedback_messages(&h).len(), 1);
    // A new comment after that is its own batch of one.
    add_comment(&h, "a.txt", loom_core::comments::Side::New, 1, "One more thing.");
    h.wait("four comments", 5.0, |h| comments(h).len() == 4);
    h.cmd(Command::Comment { slug: "demo".into(), tid: "t-0001".into(), op: loom_core::comments::CommentOp::Send });
    h.wait("the second batch", 20.0, |h| feedback_messages(h).len() == 2);
    assert!(feedback_messages(&h)[1].contains("1 comment on the diff") && !feedback_messages(&h)[1].contains("Keep the greeting."));
    // Reopen, delete, and a restart keeps what is left.
    h.cmd(Command::Comment { slug: "demo".into(), tid: "t-0001".into(), op: loom_core::comments::CommentOp::SetState { id: never_mind, resolved: false } });
    h.cmd(Command::Comment { slug: "demo".into(), tid: "t-0001".into(), op: loom_core::comments::CommentOp::Delete { id: never_mind } });
    h.wait("deleted", 5.0, |h| comments(h).len() == 3);
    h.restart();
    h.cmd(Command::LoadReview { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("comments after a restart", 10.0, |h| comments(h).len() == 3 && comments(h).iter().filter(|c| c.sent.is_some()).count() == 3);
}

#[test]
fn diff_comments_reach_a_pi_thread_the_same_way() {
    use loom_core::hub::ProjectEdit;
    use loom_core::model::AgentChoice;
    let mut h = H::new("p5-pi", comment_rules());
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Threads(AgentChoice { provider: "pi".into(), model: "haiku".into(), effort: "low".into() }) });
    h.wait("pi threads", 5.0, |h| h.eff().threads.provider == "pi");
    h.send("build it");
    h.wait("turn one on pi", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.provider == "pi" && t.state.kind() == ReadyForReview));
    add_comment(&h, "a.txt", loom_core::comments::Side::New, 1, "Explain why this file exists.");
    h.wait("the comment", 5.0, |h| comments(h).len() == 1);
    h.cmd(Command::Comment { slug: "demo".into(), tid: "t-0001".into(), op: loom_core::comments::CommentOp::Send });
    h.wait("pi addressed it", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.last_report == "Addressed the feedback"));
    let sent = feedback_messages(&h);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("1. a.txt:1") && sent[0].contains("Explain why this file exists."), "{}", sent[0]);
    assert!(comments(&h)[0].sent.is_some());
}

#[test]
fn a_stacked_thread_waits_for_its_prerequisite_and_moves_to_main_when_it_lands() {
    let stacked = json!({"type": "start_thread", "title": "Search bar", "prompt": "stacked work", "repo": "demo", "kind": "code", "base": "loom/demo/t-0001-login-form"});
    let ordered = json!({"type": "start_thread", "title": "Footer", "prompt": "footer work", "repo": "demo", "kind": "code", "after": ["Login form"]});
    let rules = json!([
        coord("build it", "Started.", json!([start("Login form", "login work")])),
        coord("stack them", "Started two more.", json!([stacked, ordered])),
        quiet_reports(),
        thread_rule("login work", work_script("login.txt", "Login done")),
        thread_rule("stacked work", work_script("search.txt", "Search done")),
        thread_rule("footer work", work_script("footer.txt", "Footer done")),
    ]);
    let mut h = H::new("land-order", rules);
    h.send("build it");
    h.wait("login ready", 30.0, |h| h.state("t-0001") == Some(ReadyForReview));
    h.send("stack them");
    h.wait("both ready", 30.0, |h| h.state("t-0002") == Some(ReadyForReview) && h.state("t-0003") == Some(ReadyForReview));
    let (b, c) = (h.thread("t-0002").unwrap(), h.thread("t-0003").unwrap());
    assert_eq!((b.after.len(), b.after[0].on.as_str(), b.after[0].source), (1, "t-0001", loom_core::model::LinkSource::Base), "a base on another thread's branch links it by itself");
    assert_eq!((c.after.len(), c.after[0].source), (1, loom_core::model::LinkSource::Coordinator));
    let all = h.threads();
    assert_eq!(loom_core::readiness::slot(&b, &loom_core::readiness::holds(&b, &all)), loom_core::readiness::Slot::Held);

    // Merge refuses a held thread, in the user's words.
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0002".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("refused", 10.0, |h| h.toasts().iter().any(|t| t == "Not merged: land Login form first."));
    assert_eq!(h.state("t-0002"), Some(ReadyForReview));

    // The prerequisite lands: both links go, and the stacked base moves to the prerequisite's base.
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    // Each thread is saved before its receipts are written: wait for the receipts too.
    h.wait("links cleared with receipts", 15.0, |h| {
        h.state("t-0001") == Some(Resolved)
            && h.thread("t-0002").is_some_and(|t| t.after.is_empty())
            && h.thread("t-0003").is_some_and(|t| t.after.is_empty())
            && h.conv_has("system", "Login form landed; Search bar can land now")
            && h.conv_has("system", "Login form landed; Footer can land now")
    });
    let (b, c) = (h.thread("t-0002").unwrap(), h.thread("t-0003").unwrap());
    assert_eq!(b.base(), Some("main"), "Review must not offer to merge into the landed branch");
    assert_eq!(c.base(), Some("main"));
    assert!(b.base_oid().is_some(), "the pinned fork point stays");
    assert!(h.transcript("t-0002").iter().any(|i| i.text().starts_with("Login form landed; Search bar can land now.") && i.text().contains("Its base is now main.")));
    assert!(h.conv_has("system", "Login form landed; Footer can land now"));

    // Now it merges into main.
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0002".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("stacked merged", 15.0, |h| h.state("t-0002") == Some(Resolved));
    assert!(git(&h.repo, &["log", "--format=%s", "main"]).contains("add search.txt"));
    assert!(!git(&h.repo, &["branch", "--list", "loom/demo/t-0001-login-form"]).is_empty(), "the prerequisite's branch is kept as before");
}

#[test]
fn declared_write_ledger_records_only_succeeded_write_and_edit_calls_separately_from_revert() {
    let script = json!([
        {"tool": "Read", "input": {"file_path": "README.md"}},
        {"tool": "Write", "input": {"file_path": "src/a.rs"}},
        {"tool": "Edit", "input": {"path": "./src/b.rs"}},
        {"tool": "Write", "input": {"file_path": "src/failed.rs"}, "is_error": true},
        {"tool": "Bash", "input": {"command": "echo ext > external.txt"}},
        {"fs": {"write": "src/a.rs", "content": "pub fn a() {}\n"}},
        {"fs": {"write": "src/b.rs", "content": "pub fn b() {}\n"}},
        {"fs": {"write": "external.txt", "content": "from bash\n"}},
        {"fs": {"commit": "turn one changes"}},
        {"report": {"status": "done", "summary": "Wrote a and b"}}
    ]);
    let rules = json!([
        coord("build", "Started.", json!([start("Ledger test", "run ledger turn")])),
        quiet_reports(),
        thread_rule("run ledger turn", script),
    ]);
    let mut h = H::new("p5b-ledger", rules);
    h.send("build it");
    h.wait("turn 1 done with checkpoint", 30.0, |h| h.state("t-0001") == Some(ReadyForReview) && cps(h, "t-0001").len() == 2);

    // turn_changes.jsonl records ONLY succeeded Write/Edit paths (never Read, never errored Write, never Bash/git-only).
    let ledger = h.store.read_turn_changes("demo", "t-0001");
    assert_eq!(ledger.len(), 1, "expected 1 turn record: {ledger:?}");
    assert_eq!(ledger[0].turn, 1);
    assert_eq!(ledger[0].declared_writes, vec!["src/a.rs", "src/b.rs"]);
    assert_eq!(ledger[0].omitted, 0);

    // UiEvent::Checkpoints carries turn_changes alongside untouched whole-worktree checkpoints.
    let ev_changes = h.events.iter().rev().find_map(|e| {
        if let UiEvent::Checkpoints { tid, turn_changes, .. } = e && tid == "t-0001" {
            Some(turn_changes.clone())
        } else {
            None
        }
    }).expect("UiEvent::Checkpoints emitted");
    assert_eq!(ev_changes, ledger);

    // LoadReview emits declared_writes (without external.txt even though external.txt is in the git diff).
    let mark = h.events.len();
    h.cmd(Command::LoadReview { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("review loaded", 10.0, |h| {
        h.events[mark..].iter().any(|e| matches!(e, UiEvent::Review { tid, .. } if tid == "t-0001"))
    });
    let (diff, declared) = h.events[mark..].iter().rev().find_map(|e| {
        if let UiEvent::Review { tid, diff, declared_writes, .. } = e && tid == "t-0001" {
            Some((diff.clone(), declared_writes.clone()))
        } else {
            None
        }
    }).expect("UiEvent::Review emitted");
    assert!(diff.contains("src/a.rs") && diff.contains("external.txt"), "diff has both: {diff}");
    assert_eq!(declared, vec!["src/a.rs", "src/b.rs"], "git-only file must not be claimed as declared write");
}
