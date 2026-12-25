//! Thread-to-thread messages, and resuming a failed thread. Runs the real adapter against
//! `fakeagent`.

mod common;
use common::*;
use loom_core::hub::Command;
use loom_core::model::StateKind::*;
use serde_json::json;

/// The text of every turn a thread was sent, across its processes.
fn turns(h: &H, tid: &str) -> Vec<String> {
    h.thread_calls(tid).iter().flat_map(|c| c["turns"].as_array().cloned().unwrap_or_default()).filter_map(|s| s["text"].as_str().map(str::to_owned)).collect()
}

fn report_with(summary: &str, messages: serde_json::Value) -> serde_json::Value {
    json!([{"text": "Done."}, {"report": {"status": "done", "summary": summary, "messages": messages}}])
}

#[test]
fn a_thread_message_reaches_the_other_thread_and_the_coordinator_hears_of_it() {
    let rules = json!([
        coord("two jobs", "Started both.", json!([start("Alpha", "job-alpha"), start("Beta", "job-beta")])),
        quiet_reports(),
        thread_rule("PING-FROM-ALPHA", report_with("Got the ping", json!([]))),
        // By title (any case), plus two that must be refused: itself and a thread that does not exist.
        thread_rule("job-alpha", report_with("Alpha done", json!([{"to": "beta", "text": "PING-FROM-ALPHA: the API is renamed"}, {"to": "t-0001", "text": "note to self"}, {"to": "t-0009", "text": "nobody"}]))),
        thread_rule("job-beta", report_with("Beta done", json!([]))),
    ]);
    let mut h = H::new("peer", rules);
    h.send("two jobs please");
    h.wait("beta got the ping", 30.0, |h| h.thread("t-0002").is_some_and(|t| t.last_report == "Got the ping"));
    // Delivered to beta's process (pi may fold it into a run in flight rather than start a turn).
    let got = h.thread_sent("t-0002");
    let ping = got.iter().find(|p| p.contains("PING-FROM-ALPHA")).expect("the message was delivered");
    assert!(ping.contains("Message from thread t-0001 \"Alpha\""), "{ping}");
    let alpha = h.transcript("t-0001");
    assert!(alpha.iter().any(|i| i.kind() == "system" && i.text().starts_with("Sent to \"Beta\"")));
    assert!(alpha.iter().any(|i| i.kind() == "system" && i.text().contains("t-0001 not delivered: a thread cannot message itself")));
    assert!(alpha.iter().any(|i| i.kind() == "system" && i.text().contains("t-0009 not delivered: no thread")));
    // Neither refusal reached anyone; only the one delivery did.
    assert_eq!(turns(&h, "t-0001").len(), 1);
    h.wait("the coordinator heard about it", 10.0, |h| h.coordinator_prompts().iter().any(|p| p.contains("It messaged t-0002 \"Beta\"")));
}

#[test]
fn threads_cannot_ping_pong_forever() {
    let rules = json!([
        coord("two jobs", "Started both.", json!([start("Alpha", "job-alpha"), start("Beta", "job-beta")])),
        quiet_reports(),
        thread_rule("Message from thread t-0001", report_with("pong", json!([{"to": "t-0001", "text": "pong"}]))),
        thread_rule("Message from thread t-0002", report_with("ping", json!([{"to": "t-0002", "text": "ping"}]))),
        thread_rule("job-alpha", report_with("Alpha done", json!([{"to": "t-0002", "text": "ping"}]))),
        thread_rule("job-beta", report_with("Beta done", json!([]))),
    ]);
    let mut h = H::new("pingpong", rules);
    h.send("two jobs please");
    h.wait("the streak cap stopped it", 60.0, |h| ["t-0001", "t-0002"].iter().any(|t| h.transcript(t).iter().any(|i| i.kind() == "system" && i.text().contains("in a row"))));
    h.wait("both settle", 20.0, |h| ["t-0001", "t-0002"].iter().all(|t| h.state(t).is_some_and(|s| s != Working && s != Queued)));
    std::thread::sleep(std::time::Duration::from_millis(500));
    let n = turns(&h, "t-0001").len() + turns(&h, "t-0002").len();
    // Two first turns, then at most 6 hops before the cap refuses the next.
    assert!(n <= 2 + 6, "{n} turns");
    // A word from the user starts a new chain: messages flow again.
    h.send_thread("t-0002", "Message from thread t-0001 (relayed by hand)");
    h.wait("delivered again", 20.0, |h| turns(h, "t-0001").len() + turns(h, "t-0002").len() > n + 1);
}

#[test]
fn resume_picks_a_failed_thread_up_in_the_same_session() {
    let rules = json!([
        coord("crash", "Started.", json!([start("Crashy", "crash now")])),
        quiet_reports(),
        thread_rule("continue where you left off", work_script("r.txt", "Recovered")),
        thread_rule("crash now", json!([{"text": "about to die"}, {"exit": 3}])),
    ]);
    let mut h = H::new("resume", rules);
    h.send("please crash");
    h.wait("failed", 20.0, |h| h.state("t-0001") == Some(Failed));
    // Resume on a thread that is not failed or stopped does nothing; on this one it continues.
    h.cmd(Command::ResumeThread { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("recovered", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    assert!(h.transcript("t-0001").iter().any(|i| i.kind() == "system" && i.text() == "Resumed by you."));
    let calls = h.thread_calls("t-0001");
    assert_eq!(calls.last().unwrap()["resume"], true, "the same session is resumed");
    let sent = turns(&h, "t-0001").len();
    h.cmd(Command::ResumeThread { slug: "demo".into(), tid: "t-0001".into() });
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert_eq!(turns(&h, "t-0001").len(), sent, "Resume on a thread that did not fail sends nothing");
}

#[test]
fn a_wait_holds_the_sender_until_the_peer_answers_and_merge_refuses_meanwhile() {
    let beta = Gate::new("peer-wait-beta");
    use loom_core::readiness::{Slot, holds, slot};
    let ask = json!([
        {"text": "Working on it.", "delay_ms": 5},
        {"fs": {"write": "alpha.txt", "content": "ok\n"}},
        {"git_commit": "add alpha.txt"},
        // Delivered with a wait, plus one refused (no thread): only the delivered one is recorded.
        {"report": {"status": "done", "summary": "Alpha asked", "messages": [{"to": "Beta", "text": "Q-FROM-ALPHA: which column name?", "wait": true}, {"to": "t-0009", "text": "nobody", "wait": true}]}}
    ]);
    let rules = json!([
        coord("build beta", "Started Beta.", json!([start("Beta", "job-beta")])),
        coord("build alpha", "Started Alpha.", json!([start("Alpha", "job-alpha")])),
        quiet_reports(),
        thread_rule("REPLY-FROM-BETA", report_with("Alpha heard back", json!([]))),
        thread_rule("Q-FROM-ALPHA", json!([{"text": "Thinking."}, {"wait_for": beta.path()}, {"report": {"status": "done", "summary": "Beta answered", "messages": [{"to": "t-0002", "text": "REPLY-FROM-BETA: user_name"}]}}])),
        thread_rule("job-beta", report_with("Beta done", json!([]))),
        thread_rule("job-alpha", ask),
    ]);
    let mut h = H::new("peer-wait", rules);
    h.send("build beta");
    h.wait("beta idle", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.last_report == "Beta done" && !matches!(t.state.kind(), Working | Queued)));
    h.send("build alpha");
    h.wait("alpha waits on beta", 30.0, |h| h.thread("t-0002").is_some_and(|t| !t.waits.is_empty()));
    let a = h.thread("t-0002").unwrap();
    assert_eq!(a.waits.len(), 1, "the refused message records no wait");
    assert_eq!((a.waits[0].on.as_str(), a.waits[0].title.as_str()), ("t-0001", "Beta"));
    assert_eq!(slot(&a, &holds(&a, &h.threads())), Slot::InProgressWaiting);

    // Merge refuses, in the user's words; Stop waiting and its Undo put back the exact entry.
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0002".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("refused", 10.0, |h| h.toasts().iter().any(|t| t == "Not merged: waiting on Beta to answer."));
    h.cmd(Command::StopWaiting { slug: "demo".into(), tid: "t-0002".into(), on: "t-0001".into() });
    // thread.json can save before the transcript line lands, so wait for both.
    h.wait("stopped", 5.0, |h| h.thread("t-0002").is_some_and(|t| t.waits.is_empty()) && h.transcript("t-0002").iter().any(|i| i.kind() == "system" && i.text() == "You stopped waiting on Beta."));
    h.cmd(Command::RestoreWait { slug: "demo".into(), tid: "t-0002".into(), wait: a.waits[0].clone() });
    h.wait("restored", 5.0, |h| h.thread("t-0002").is_some_and(|t| t.waits == a.waits));

    // Beta's reply clears the wait; Alpha's next turn ends with no wait, so none comes back.
    beta.open();
    h.wait("alpha heard back", 30.0, |h| h.thread("t-0002").is_some_and(|t| t.last_report == "Alpha heard back" && !matches!(t.state.kind(), Working | Queued)));
    let a = h.thread("t-0002").unwrap();
    assert!(a.waits.is_empty() && a.no_reply.is_empty(), "{:?} {:?}", a.waits, a.no_reply);
    assert_eq!(slot(&a, &holds(&a, &h.threads())), Slot::Ready);
}
