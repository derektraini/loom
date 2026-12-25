//! Phase 3 (Tier 2) hub behaviour, against the fake CLI.
//!
//! Q1: same-thread provider handoff. A thread continues on the other provider in place; the
//! receiving provider starts a fresh session seeded with a handoff packet whose summary comes from
//! one stripped one-shot on that provider.
//!
//! The worker cap: each project's own cap, the Loom default it inherits, and the app-wide ceiling.

mod common;
use common::*;
use loom_core::checkpoint::{Checkpoint, RevertWhat};
use loom_core::hub::{Command, ConfigEdit, ProjectEdit, UiEvent};
use loom_core::model::StateKind::*;
use loom_core::model::{DEFAULT_MAX_PARALLEL, HARD_MAX_PARALLEL, HandoffStatus, Item, Overridable, PermissionMode, ReqStatus, TranscriptItem};
use serde_json::{Value, json};

// ---- Q1: same-thread handoff, now Start fresh (pi -> a new pi session) --------------------------
//
// Loom runs only pi. A pi thread's handoff is "Start fresh": the same thread, worktree and
// checkpoints, and a new pi session seeded with a handoff packet whose summary comes from one
// stripped pi one-shot.

const GOAL: &str = "Make the checkout tests pass reliably";
const DECISION: &str = "Pin the clock because the test depends on midnight";
const STATE: &str = "Two commits on the branch; the rounding fix is done";
const QUESTION: &str = "Should the 5% rollout wait for QA?";

fn summary() -> Value {
    json!({"goal": GOAL, "decisions": [DECISION], "state": STATE, "open_questions": [QUESTION]})
}

/// The summary one-shot on pi: schema output through Loom's `loom_respond` extension tool.
fn pi_summary() -> Value {
    json!({"when": {"role": "handoff"}, "envelope": summary()})
}

/// The summary one-shot on a pi model that ignores `loom_respond` and answers with a fenced block.
fn pi_summary_fenced() -> Value {
    json!({"when": {"role": "handoff"}, "text": format!("```json\n{}\n```", summary())})
}

fn start(h: &H, prompt: &str) {
    h.cmd(Command::StartThread { slug: "demo".into(), title: "Fix tests".into(), prompt: prompt.into(), repo: Some("demo".into()) });
}

/// Wait for turn `n` to end and its checkpoint to be written (the checkpoint follows the state).
fn turn_done(h: &mut H, tid: &str, n: u32) {
    let tid2 = tid.to_owned();
    h.wait(&format!("turn {n}"), 30.0, move |h| h.thread(&tid2).is_some_and(|t| t.turns == n && !matches!(t.state.kind(), Working | Queued)) && loom_core::store::read_jsonl::<Checkpoint>(&h.store.thread_dir("demo", &tid2).join("checkpoints.jsonl")).iter().any(|c| c.kind == loom_core::checkpoint::CheckpointKind::Turn && c.turn == n));
}

fn turn(h: &mut H, tid: &str, text: &str, n: u32) {
    h.send_thread(tid, text);
    turn_done(h, tid, n);
}

fn handoff(h: &H, tid: &str) {
    h.cmd(Command::Handoff { slug: "demo".into(), tid: tid.into(), to: None });
}

fn handoff_item(h: &H, tid: &str) -> Option<TranscriptItem> {
    h.transcript(tid).into_iter().rev().find(|i| i.kind() == "handoff")
}

#[cfg(test)]
/// Start fresh and wait until the thread is on its new session.
fn started_fresh(h: &mut H, tid: &str) {
    let before = h.thread(tid).expect("thread before handoff").native_session_id;
    let done = h.transcript(tid).iter().filter(|i| i.kind() == "handoff" && i.status() == "done").count();
    handoff(h, tid);
    h.wait("the fresh start", 30.0, move |h| h.thread(tid).is_some_and(|t| t.native_session_id != before) && h.transcript(tid).iter().filter(|i| i.kind() == "handoff" && i.status() == "done").count() == done + 1);
}

/// Invocations of the summary one-shot.
fn summary_calls(h: &H) -> Vec<Value> {
    h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "handoff").collect()
}

/// The thread's session processes on one native session.
fn session(h: &H, tid: &str, sid: &str) -> Vec<Value> {
    h.thread_calls(tid).into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "thread" && c["session_id"] == sid).collect()
}

/// Every message written to one native session of the thread.
fn writes(h: &H, tid: &str, sid: &str) -> Vec<String> {
    session(h, tid, sid).iter().flat_map(|c| c["stdin"].as_array().cloned().unwrap_or_default()).filter(|l| l["type"] == "prompt" || l["type"] == "steer" || l["type"] == "follow_up").map(|l| l.to_string()).collect()
}

fn mark(i: usize) -> String {
    format!("MARK{i:02}")
}

#[test]
fn a_pi_thread_starts_fresh_with_the_packet_and_keeps_its_place() {
    let mut rules = vec![pi_summary(), quiet_reports()];
    rules.push(thread_rule("after the fresh start", json!([{"report": {"status": "done", "summary": "The new session carried on"}}])));
    let mut h = H::new("q1-fresh", json!(rules));
    h.cmd(Command::SaveInstructions { slug: "demo".into(), text: "Always run the linter before reporting.".into() });
    start(&h, &format!("{} start the work", mark(1)));
    turn_done(&mut h, "t-0001", 1);
    for i in 2..=11 {
        turn(&mut h, "t-0001", &format!("{} carry on", mark(i)), i as u32);
    }
    let before = h.thread("t-0001").unwrap();
    let cps_before: Vec<Checkpoint> = loom_core::store::read_jsonl(&h.store.thread_dir("demo", "t-0001").join("checkpoints.jsonl"));
    assert_eq!(before.provider, "pi");

    started_fresh(&mut h, "t-0001");
    let t = h.thread("t-0001").unwrap();
    // Same thread, worktree, branch and checkpoints; a new pi session.
    assert_eq!((t.id.as_str(), t.cwd.as_str(), t.branch(), t.base_oid()), (before.id.as_str(), before.cwd.as_str(), before.branch(), before.base_oid()));
    assert!(t.native_session_id != before.native_session_id && !t.started && t.provider == "pi");
    assert_eq!(t.segments.len(), 2);
    assert_eq!((t.segments[0].provider.as_str(), t.segments[0].native_session_id.as_str()), ("pi", before.native_session_id.as_str()));
    assert_eq!((t.segments[1].provider.as_str(), t.segments[1].since_turn), ("pi", 11));
    assert_eq!(t.cost_checkpoint_usd, 0.0, "the cost checkpoint restarts with the new session");
    assert_eq!(t.seed_packet.as_deref(), Some("001.md"));
    let cps_after: Vec<Checkpoint> = loom_core::store::read_jsonl(&h.store.thread_dir("demo", "t-0001").join("checkpoints.jsonl"));
    assert_eq!(cps_after.len(), cps_before.len(), "the checkpoints are the thread's, untouched");

    let calls = summary_calls(&h);
    assert_eq!((calls.len(), &calls[0]["structured"]), (1, &json!(true)));
    let argv: Vec<String> = calls[0]["argv"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_owned()).collect();
    assert!(argv.contains(&"--no-builtin-tools".into()) && !argv.contains(&"--no-tools".into()) && argv.contains(&"--no-session".into()) && argv.windows(2).any(|w| w == ["--mode", "json"]) && !argv.iter().any(|a| a == "rpc"), "{argv:?}");
    let prompt = calls[0]["prompt"].as_str().unwrap_or_default();
    assert!(prompt.contains("<event type=\"handoff_summary\">") && prompt.contains(&mark(1)) && prompt.contains(&mark(11)));

    let item = handoff_item(&h, "t-0001").unwrap();
    assert_eq!((item.id().as_str(), item.tool().as_str()), ("pi", "pi"));
    assert!(item.detail().starts_with("Summary written by pi") && item.text().starts_with("This thread, \"Fix tests\", starts fresh with you here"));
    assert_eq!(loom_core::handoff::card_lines(&item.id(), &item.tool(), &item.detail()).0, "Started fresh");
    h.wait("the strip note", 5.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::ThreadNote { tid, text, .. } if tid == "t-0001" && text == "started fresh on pi")));
    assert_eq!(std::fs::read_to_string(h.store.thread_dir("demo", "t-0001").join("handoffs/001.md")).unwrap(), item.text());
    assert!(session(&h, "t-0001", &t.native_session_id).is_empty());

    turn(&mut h, "t-0001", "after the fresh start, carry on", 12);
    assert_eq!(session(&h, "t-0001", &t.native_session_id).len(), 1);
    let first = writes(&h, "t-0001", &t.native_session_id);
    assert_eq!(first.len(), 1);
    let sent = &first[0];
    for want in ["<handoff_packet>", "Always run the linter before reporting.", GOAL, DECISION, STATE, QUESTION, "The last 10 of 11 turns, verbatim", "after the fresh start, carry on"] {
        assert!(sent.contains(want), "missing {want:?} in {sent}");
    }
    for i in 2..=11 {
        assert!(sent.contains(&mark(i)), "turn {i} is one of the last ten");
    }
    let original = sent.find("## The original request, verbatim").expect("the first request is carried");
    assert_eq!(sent.matches(&mark(1)).count(), 1, "{sent}");
    assert!(original < sent.find(&mark(1)).unwrap() && sent.find(&mark(1)).unwrap() < sent.find("The last 10 of 11 turns").unwrap());
    let t2 = h.thread("t-0001").unwrap();
    assert!(t2.seed_packet.is_none() && t2.started && t2.last_report == "The new session carried on");
    assert!(!writes(&h, "t-0001", &before.native_session_id).iter().any(|w| w.contains("after the fresh start")));
    let rows: Vec<_> = h.usage().into_iter().filter(|r| r.thread.as_deref() == Some("t-0001")).collect();
    assert_eq!(rows.len(), 13, "{rows:?}");
    assert_eq!(rows.last().unwrap().cost_usd.map(|c| (c * 1e6).round() as i64), Some((t2.cost_checkpoint_usd * 1e6).round() as i64));
}

#[test]
fn a_summary_that_fails_or_says_nothing_usable_falls_back_to_the_record() {
    let rules = json!([
        {"when": {"role": "handoff", "contains": "SECOND"}, "text": "I would rather not."},
        {"when": {"role": "handoff"}, "fail": "model overloaded"},
        quiet_reports(),
    ]);
    let mut h = H::new("q1-fallback", rules);
    start(&h, "FIRST request: fix the build");
    turn_done(&mut h, "t-0001", 1);
    started_fresh(&mut h, "t-0001");
    let item = handoff_item(&h, "t-0001").unwrap();
    assert!(item.detail().contains("No summary could be written") && item.detail().contains("model overloaded"), "{}", item.detail());
    assert!(item.text().contains("assembled from the thread record") && item.text().contains("**Goal.** FIRST request"), "{}", item.text());
    // The fresh start happened anyway, and the next message carries the fallback packet.
    let sid = h.thread("t-0001").unwrap().native_session_id;
    turn(&mut h, "t-0001", "SECOND request", 2);
    assert!(writes(&h, "t-0001", &sid)[0].contains("assembled from the thread record"));
    // Again: a reply with no summary in it is the same fallback.
    started_fresh(&mut h, "t-0001");
    let item = handoff_item(&h, "t-0001").unwrap();
    assert!(item.detail().contains("its answer held no usable summary"), "{}", item.detail());
    assert_eq!(h.thread("t-0001").unwrap().segments.len(), 3);
    assert_eq!(summary_calls(&h).len(), 2, "one summary call per fresh start");
}

#[test]
fn a_parked_thread_starts_fresh_with_its_pending_turn_and_never_writes_to_the_parked_session_again() {
    let rules = json!([
        // A pi model that answers in a fenced block instead of `loom_respond` still starts fresh.
        pi_summary_fenced(),
        quiet_reports(),
        thread_rule("Continue the turn the usage limit interrupted on pi", json!([{"fs": {"write": "done.txt", "content": "ok\n"}}, {"git_commit": "finish fresh"}, {"report": {"status": "done", "summary": "Finished on the new session"}}])),
        thread_rule("the original request", json!([{"text": "working"}, {"rate_limit": {"status": "rejected", "no_reset": true}}])),
    ]);
    let mut h = H::new("q1-parked", rules);
    h.wall_clock();
    start(&h, "the original request: add done.txt");
    h.wait("parked", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.state.kind() == WaitingOnYou && t.state.park().is_some()));
    let parked_sid = h.thread("t-0001").unwrap().native_session_id;
    let parked_writes = writes(&h, "t-0001", &parked_sid);
    assert_eq!(parked_writes.len(), 1, "the parked session took the request once");
    let parked_procs = session(&h, "t-0001", &parked_sid).len();

    handoff(&h, "t-0001");
    h.wait("the pending turn ran on the new session", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.last_report == "Finished on the new session" && t.state.kind() == ReadyForReview));
    let t = h.thread("t-0001").unwrap();
    assert!(t.state.park().is_none() && t.state.park().and_then(|p| p.armed()).is_none() && t.native_session_id != parked_sid, "the park is cleared");
    // Zero further writes to the parked session: no new process, no new message, no resume nudge.
    assert_eq!(session(&h, "t-0001", &parked_sid).len(), parked_procs);
    assert_eq!(writes(&h, "t-0001", &parked_sid), parked_writes);
    assert!(!h.transcript("t-0001").iter().any(|i| i.kind() == "user" && i.text().contains("limit has reset")));
    // The new session got the packet and the pending request in one app-written message.
    let fresh = writes(&h, "t-0001", &t.native_session_id);
    assert_eq!(fresh.len(), 1, "{fresh:?}");
    assert!(fresh[0].contains("<handoff_packet>") && fresh[0].contains("Continue the turn the usage limit interrupted on pi. The request was:") && fresh[0].contains("the original request: add done.txt"));
    assert!(h.transcript("t-0001").iter().any(|i| i.kind() == "user" && i.text().starts_with("Continue the turn the usage limit interrupted on pi") && i.status() == "sent"));
    assert!(std::path::Path::new(&t.cwd).join("done.txt").exists());
}

#[test]
fn a_fresh_start_is_refused_while_a_turn_runs_while_one_is_being_prepared_and_for_another_provider() {
    let rules = json!([
        {"when": {"role": "handoff"}, "delay_ms": 400, "envelope": summary()},
        quiet_reports(),
        thread_rule("written while preparing", json!([{"report": {"status": "done", "summary": "The new session took it"}}])),
        thread_rule("long turn", json!([{"text": "tick ", "delay_ms": 50, "repeat": 400}])),
    ]);
    let mut h = H::new("q1-refuse", rules);
    start(&h, "long turn please");
    h.wait("working", 30.0, |h| h.state("t-0001") == Some(Working));
    handoff(&h, "t-0001");
    h.wait("the refusal", 5.0, |h| h.toasts().iter().any(|t| t.contains("Not handed off") && t.contains("is working") && t.contains("Stop it or wait")));
    assert!(handoff_item(&h, "t-0001").is_none() && summary_calls(&h).is_empty());
    h.cmd(Command::StopThread { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("stopped", 20.0, |h| h.state("t-0001") == Some(Stopped));
    let old_sid = h.thread("t-0001").unwrap().native_session_id;
    // Loom hands off only to pi.
    h.cmd(Command::Handoff { slug: "demo".into(), tid: "t-0001".into(), to: Some("claude".into()) });
    h.wait("only pi", 5.0, |h| h.toasts().iter().any(|t| t.contains("Loom cannot hand off a thread to claude")));
    // A second request while the first is being prepared.
    handoff(&h, "t-0001");
    h.wait("preparing", 10.0, |h| handoff_item(h, "t-0001").is_some_and(|i| i.status() == "preparing"));
    handoff(&h, "t-0001");
    h.wait("the second refusal", 5.0, |h| h.toasts().iter().any(|t| t.contains("already being prepared")));
    // A message written meanwhile waits and goes to the new session.
    h.send_thread("t-0001", "written while preparing");
    h.wait("done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.native_session_id != old_sid && t.last_report == "The new session took it" && t.state.kind() != Working));
    assert_eq!(summary_calls(&h).len(), 1);
    let sid = h.thread("t-0001").unwrap().native_session_id;
    assert!(writes(&h, "t-0001", &sid)[0].contains("written while preparing") && writes(&h, "t-0001", &sid)[0].contains("<handoff_packet>"));
    assert!(!writes(&h, "t-0001", &old_sid).iter().any(|w| w.contains("written while preparing")));
}

#[test]
fn a_fresh_start_cut_off_by_a_quit_leaves_the_thread_on_its_old_session() {
    let rules = json!([
        {"when": {"role": "handoff"}, "hang": true},
        quiet_reports(),
    ]);
    let mut h = H::new("q1-quit", rules);
    start(&h, "first request");
    turn_done(&mut h, "t-0001", 1);
    let before = h.thread("t-0001").unwrap();
    handoff(&h, "t-0001");
    h.wait("the summary call running", 10.0, |h| summary_calls(h).len() == 1);
    h.send_thread("t-0001", "written while preparing");
    h.wait("held", 5.0, |h| h.transcript("t-0001").iter().any(|i| i.text() == "written while preparing" && i.status() == "pending"));
    h.restart();
    h.wait("the project after restart", 10.0, |h| h.thread("t-0001").is_some());
    let t = h.thread("t-0001").unwrap();
    assert_eq!((t.native_session_id.as_str(), t.started), (before.native_session_id.as_str(), true), "nothing was switched");
    assert!(t.segments.is_empty() && t.seed_packet.is_none());
    let item = handoff_item(&h, "t-0001").unwrap();
    assert_eq!(item.status(), "interrupted");
    let held = h.transcript("t-0001").into_iter().find(|i| i.text() == "written while preparing").unwrap();
    assert_eq!(held.status(), "failed", "never sent, and never sent later");
    assert!(!h.store.thread_dir("demo", "t-0001").join("handoffs/001.md").exists());
    // The thread carries on where it was: the next message goes to the same pi session.
    std::thread::sleep(std::time::Duration::from_millis(150));
    turn(&mut h, "t-0001", "after the restart", 2);
    let last = session(&h, "t-0001", &before.native_session_id).pop().unwrap();
    assert!(!last["stdin"].to_string().contains("written while preparing") && !last["stdin"].to_string().contains("handoff_packet"));

    // A crash leaves the item `preparing` on disk: the next launch says it was interrupted.
    h.hub.shutdown();
    let path = h.store.transcript_path("demo", "t-0001");
    let mut items = h.store.transcript("demo", "t-0001");
    let n = items.last().unwrap().n + 1;
    items.push(TranscriptItem { n, ts: 0, body: Item::Handoff { text: String::new(), from: "pi".into(), to: "pi".into(), status: HandoffStatus::Preparing, detail: String::new() } });
    loom_core::store::write_rows(&path, &items).unwrap();
    h.restart();
    h.wait("recovered", 10.0, |h| handoff_item(h, "t-0001").is_some_and(|i| i.n == n && i.status() == "interrupted"));
    assert!(handoff_item(&h, "t-0001").unwrap().detail().contains("Loom quit before the handoff to pi finished"));
    assert_eq!(h.thread("t-0001").unwrap().native_session_id, before.native_session_id);
}

fn cps(h: &H) -> Vec<Checkpoint> {
    loom_core::store::read_jsonl(&h.store.thread_dir("demo", "t-0001").join("checkpoints.jsonl"))
}

#[test]
fn checkpoints_diff_comments_and_files_work_across_a_fresh_start() {
    let rules = json!([
        pi_summary(),
        quiet_reports(),
        thread_rule("Review feedback", json!([{"fs": {"write": "a.txt", "content": "addressed\n"}}, {"report": {"status": "done", "summary": "Addressed the feedback"}}])),
        thread_rule("turn two", json!([{"fs": {"write": "a.txt", "content": "two\n"}}, {"report": {"status": "done", "summary": "Did turn two"}}])),
        thread_rule("turn one", json!([{"fs": {"write": "a.txt", "content": "one\n"}}, {"git_commit": "one"}, {"report": {"status": "done", "summary": "Did turn one"}}])),
    ]);
    let mut h = H::new("q1-cps", rules);
    start(&h, "turn one");
    h.wait("turn 1", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state.kind() == ReadyForReview) && cps(h).len() == 2);
    let turn1 = cps(&h)[1].clone();
    let old_sid = h.thread("t-0001").unwrap().native_session_id;
    started_fresh(&mut h, "t-0001");
    turn(&mut h, "t-0001", "turn two", 2);
    let dir = std::path::PathBuf::from(h.thread("t-0001").unwrap().cwd);
    assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "two\n");
    // A checkpoint from before the fresh start still reverts the files after it.
    h.drain();
    h.events.clear();
    h.cmd(Command::Revert { slug: "demo".into(), tid: "t-0001".into(), id: turn1.id, what: RevertWhat::Files });
    h.wait("reverted", 15.0, |h| h.toasts().iter().any(|t| t.starts_with("Reverted files")));
    assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "one\n");
    let sid = h.thread("t-0001").unwrap().native_session_id;
    assert_ne!(sid, old_sid, "a files revert does not touch the session");
    // The diff and its comments are git-level: the review loads and a comment reaches the new session.
    h.cmd(Command::LoadReview { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("the review", 10.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::Review { diff, .. } if diff.contains("a.txt"))));
    h.cmd(Command::Comment { slug: "demo".into(), tid: "t-0001".into(), op: loom_core::comments::CommentOp::Add { path: "a.txt".into(), side: loom_core::comments::Side::New, line: 1, end_line: 1, line_text: "one".into(), text: "Say who wrote this.".into() } });
    h.wait("the comment", 5.0, |h| h.store.thread_dir("demo", "t-0001").join("comments.json").exists());
    h.cmd(Command::Comment { slug: "demo".into(), tid: "t-0001".into(), op: loom_core::comments::CommentOp::Send });
    h.wait("addressed", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.last_report == "Addressed the feedback"));
    assert!(writes(&h, "t-0001", &sid).iter().any(|w| w.contains("Review feedback on your changes") && w.contains("1. a.txt:1") && w.contains("Say who wrote this.")));
    assert!(!writes(&h, "t-0001", &old_sid).iter().any(|w| w.contains("Review feedback")));
}

#[test]
fn a_chat_revert_across_a_fresh_start_goes_back_to_the_earlier_session() {
    let rules = json!([
        pi_summary(),
        quiet_reports(),
        thread_rule("turn four", json!([{"report": {"status": "done", "summary": "Did turn four"}}])),
        thread_rule("turn three", json!([{"report": {"status": "done", "summary": "Did turn three"}}])),
        thread_rule("turn two", json!([{"report": {"status": "done", "summary": "Did turn two"}}])),
        thread_rule("turn one", json!([{"report": {"status": "done", "summary": "Did turn one"}}])),
    ]);
    let mut h = H::new("q1-revert", rules);
    start(&h, "turn one");
    turn_done(&mut h, "t-0001", 1);
    turn(&mut h, "t-0001", "turn two", 2);
    let first_session = h.thread("t-0001").unwrap().native_session_id;
    started_fresh(&mut h, "t-0001");
    turn(&mut h, "t-0001", "turn three", 3);
    let second_session = h.thread("t-0001").unwrap().native_session_id;
    let rows = cps(&h);
    let at = |turn: u32| rows.iter().find(|c| c.kind == loom_core::checkpoint::CheckpointKind::Turn && c.turn == turn).unwrap().clone();

    // To turn one: not where the first session ended, so a new session briefed with the
    // conversation; no packet.
    h.cmd(Command::Revert { slug: "demo".into(), tid: "t-0001".into(), id: at(1).id, what: RevertWhat::Chat });
    h.wait("the chat revert", 15.0, |h| h.thread("t-0001").is_some_and(|t| t.native_session_id != second_session));
    let t = h.thread("t-0001").unwrap();
    assert!(!t.started && t.reseed && t.seed_packet.is_none() && t.native_session_id != first_session);
    assert!(handoff_item(&h, "t-0001").is_none(), "the fresh start is after that point");

    // To turn two: exactly where the first session ended. That session is that point in time, so
    // the thread resumes it.
    h.cmd(Command::Revert { slug: "demo".into(), tid: "t-0001".into(), id: at(2).id, what: RevertWhat::Chat });
    h.wait("back on the first session", 15.0, |h| h.thread("t-0001").is_some_and(|t| t.native_session_id == first_session));
    let t = h.thread("t-0001").unwrap();
    assert!(t.started && !t.reseed && t.seed_packet.is_none());
    turn(&mut h, "t-0001", "turn four", 4);
    let last = session(&h, "t-0001", &first_session).pop().unwrap();
    assert!(!last["stdin"].to_string().contains("handoff_packet") && !last["stdin"].to_string().contains("conversation_so_far"));
}

// ---- the worker cap ---------------------------------------------------------------------------

/// A turn that keeps its worker slot until it is stopped.
fn hold() -> Value {
    json!([{"text": "holding"}, {"sleep_ms": 600000}])
}

/// Workers running right now, counted from every project's threads on disk.
fn running(h: &H) -> usize {
    h.store.list_projects().iter().map(|p| h.store.list_threads(&p.slug).iter().filter(|t| matches!(t.state.kind(), Working | Landing)).count()).sum()
}

fn stop(h: &mut H, tid: &str) {
    h.cmd(Command::StopThread { slug: "demo".into(), tid: tid.into() });
    let t = tid.to_owned();
    h.wait(&format!("{tid} stopped"), 20.0, move |h| h.state(&t).is_some_and(|s| !matches!(s, Working | Queued)));
}

#[cfg(test)]
fn hold_thread(h: &mut H, title: &str) -> String {
    let n = h.threads().len();
    h.cmd(Command::StartThread { slug: "demo".into(), title: title.into(), prompt: format!("hold {title}"), repo: Some("demo".into()) });
    h.wait("the hold thread", 10.0, move |h| h.threads().len() > n);
    h.threads().last().expect("newly started hold thread").id.clone()
}

/// Stop every working thread of these projects and wait until none runs.
fn stop_all(h: &mut H, projects: &[&str]) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while running(h) > 0 && std::time::Instant::now() < deadline {
        for p in projects {
            for t in h.store.list_threads(p).into_iter().filter(|t| matches!(t.state.kind(), Working | Queued)) {
                h.cmd(Command::StopThread { slug: (*p).into(), tid: t.id.clone() });
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(running(h), 0);
}

fn set_cap(h: &mut H, slug: &str, n: usize) {
    h.cmd(Command::UpdateProject { slug: slug.into(), edit: ProjectEdit::MaxParallelThreads(n) });
    let (s, want) = (slug.to_owned(), n.clamp(1, HARD_MAX_PARALLEL));
    h.wait("the cap saved", 5.0, move |h| h.store.load_project(&s).is_ok_and(|p| p.max_parallel_threads == Some(want)));
}

fn queued(h: &H, slug: &str) -> usize {
    h.store.list_threads(slug).iter().filter(|t| t.state.kind() == Queued).count()
}

#[test]
fn an_inheriting_project_follows_the_loom_default_and_an_override_holds_until_reset() {
    let rules = json!([quiet_reports(), thread_rule("hold", hold())]);
    let mut h = H::new("cap-inherit", rules);
    let p = h.project();
    for f in Overridable::ALL {
        assert!(!p.overrides(f), "a new project overrides nothing ({f:?})");
    }
    for i in 0..4 {
        hold_thread(&mut h, &format!("H{i}"));
    }
    h.wait("two running, two queued", 20.0, |h| running(h) == 2 && queued(h, "demo") == 2);
    // Raising the Loom default reaches the inheriting project at once: its queued threads start.
    h.cmd(Command::UpdateConfig(ConfigEdit::DefaultPermissionMode(loom_core::model::PermissionMode::Plan)));
    h.cmd(Command::UpdateConfig(ConfigEdit::DefaultMaxParallel(4)));
    h.wait("all four running", 20.0, |h| running(h) == 4);
    assert_eq!(h.store.load_config().default_max_parallel, 4, "the default is saved in config.json");
    assert_eq!(h.project().max_parallel_threads, None, "the project still inherits");
    assert_eq!((h.eff().max_parallel_threads, h.eff().permission_mode.as_str()), (4, "plan"));
    // An override holds whatever the default does.
    set_cap(&mut h, "demo", 3);
    h.cmd(Command::UpdateConfig(ConfigEdit::DefaultMaxParallel(6)));
    h.wait("default saved", 5.0, |h| h.store.load_config().default_max_parallel == 6);
    assert_eq!(h.eff().max_parallel_threads, 3, "the project override wins");
    assert_eq!(h.eff().permission_mode, loom_core::model::PermissionMode::Plan, "fields without an override keep inheriting");
    // Reset drops the override and the project follows the default again.
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Reset(vec![Overridable::MaxParallel]) });
    h.wait("override cleared", 5.0, |h| h.project().max_parallel_threads.is_none());
    assert_eq!(h.eff().max_parallel_threads, 6);
    let raw = std::fs::read_to_string(h.store.project_dir("demo").join("project.json")).unwrap();
    assert!(!raw.contains("max_parallel_threads"), "an inherited field is left out of project.json");
}

#[test]
fn a_legacy_project_file_keeps_its_values_as_overrides_in_the_hub() {
    // Written before overrides: every setting is a concrete value. A different Loom default
    // changes none of them.
    let rules = json!([quiet_reports()]);
    let mut h = H::with_config("legacy-overrides", rules, |c| {
        c.default_require_go_ahead = true;
        c.default_memory_enabled = false;
        c.default_max_parallel = 7;
    });
    let path = h.store.project_dir("demo").join("project.json");
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    for (k, val) in [("require_go_ahead", json!(false)), ("memory_enabled", json!(true)), ("max_parallel_threads", json!(2)), ("permission_mode", json!("acceptEdits")), ("threads", json!({"provider":"claude","model":"opus","effort":"medium"}))] {
        v[k] = val;
    }
    std::fs::write(&path, serde_json::to_string_pretty(&v).unwrap()).unwrap();
    // The hub loads it, and an unrelated save writes every stored value back.
    h.restart();
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Name("Renamed".into()) });
    h.wait("renamed", 5.0, |h| h.project().name == "Renamed");
    let p = h.store.load_project("demo").unwrap();
    assert_eq!((p.require_go_ahead, p.memory_enabled, p.max_parallel_threads), (Some(false), Some(true), Some(2)));
    let e = h.eff();
    assert_eq!((e.require_go_ahead, e.memory_enabled, e.max_parallel_threads), (false, true, 2), "the stored values win over the defaults");
    assert!(!p.overrides(Overridable::PullRequests), "a field the old file did not hold inherits");
}

#[test]
fn raising_the_cap_starts_queued_threads_at_once_and_more_than_two_run() {
    let rules = json!([quiet_reports(), thread_rule("hold", hold())]);
    let mut h = H::new("cap-raise", rules);
    assert_eq!(h.project().max_parallel_threads, None, "a new project inherits the default");
    assert_eq!(h.eff().max_parallel_threads, DEFAULT_MAX_PARALLEL, "a new project starts at the default");
    for i in 0..5 {
        hold_thread(&mut h, &format!("H{i}"));
    }
    h.wait("two running, three queued", 20.0, |h| running(h) == 2 && queued(h, "demo") == 3);
    // Raising the cap hands the free slots to the queued threads without any other event.
    set_cap(&mut h, "demo", 5);
    h.wait("all five running", 20.0, |h| running(h) == 5);
    assert_eq!(queued(&h, "demo"), 0);
    let sixth = hold_thread(&mut h, "H5");
    for _ in 0..25 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        h.drain();
        assert_eq!(running(&h), 5, "the cap of 5 holds");
    }
    assert_eq!(h.state(&sixth), Some(Queued));
    // A value above the ceiling is clamped to it, and the queued thread starts.
    set_cap(&mut h, "demo", 50);
    assert_eq!(h.project().max_parallel_threads, Some(HARD_MAX_PARALLEL));
    h.wait("the sixth running", 20.0, |h| h.state(&sixth) == Some(Working));
    // Lowering the cap stops nothing; new threads wait until fewer than the cap run.
    set_cap(&mut h, "demo", 1);
    let seventh = hold_thread(&mut h, "H6");
    for _ in 0..25 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        h.drain();
        assert_eq!(running(&h), 6, "lowering the cap stops no running thread");
    }
    assert_eq!(h.state(&seventh), Some(Queued));
    stop_all(&mut h, &["demo"]);
}

#[test]
fn the_app_wide_ceiling_counts_every_project() {
    let rules = json!([quiet_reports(), thread_rule("hold", hold())]);
    let mut h = H::new("cap-app", rules);
    let other = h.repo.parent().unwrap().join("other");
    init_repo(&other);
    h.cmd(Command::CreateProject { name: "Other".into(), goal: String::new(), repos: vec![other], files: vec![], explore: false });
    h.wait("the second project", 10.0, |h| h.store.load_project("other").is_ok());
    set_cap(&mut h, "demo", HARD_MAX_PARALLEL);
    set_cap(&mut h, "other", HARD_MAX_PARALLEL);
    for i in 0..5 {
        hold_thread(&mut h, &format!("D{i}"));
    }
    h.wait("five running", 20.0, |h| running(h) == 5);
    for i in 0..4 {
        h.cmd(Command::StartThread { slug: "other".into(), title: format!("O{i}"), prompt: format!("hold O{i}"), repo: Some("other".into()) });
    }
    h.wait("the ceiling reached, one waiting", 20.0, |h| running(h) == HARD_MAX_PARALLEL && queued(h, "other") == 1);
    for _ in 0..25 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        h.drain();
        assert_eq!(running(&h), HARD_MAX_PARALLEL, "no project passes the app ceiling");
    }
    stop(&mut h, "t-0001");
    h.wait("the waiting thread starts in the freed slot", 20.0, |h| queued(h, "other") == 0 && running(h) == HARD_MAX_PARALLEL);
    stop_all(&mut h, &["demo", "other"]);
}

#[test]
fn pi_live_set_model_mid_turn_pending_and_effort_clamping() {
    use loom_core::model::AgentChoice;

    let rules = json!([
        coord("start pi", "Started.", json!([common::start("Live switch", "first turn")])),
        quiet_reports(),
        thread_rule("first turn", json!([{"report": {"status": "done", "summary": "turn 1"}}])),
        // The switch command must land while these turns still run. A loaded parallel gate can
        // delay it by more than half a second.
        thread_rule("slow turn", json!([{"sleep_ms": 1500}, {"report": {"status": "done", "summary": "slow done"}}])),
        thread_rule("fail turn", json!([{"sleep_ms": 1500}, {"result_error": "boom"}])),
        thread_rule("after fail", json!([{"report": {"status": "done", "summary": "recovered"}}])),
    ]);
    let mut h = H::new("pi-live-model", rules);
    let pi = AgentChoice { provider: "pi".into(), model: "anthropic/claude-haiku-5-5".into(), effort: "low".into() };
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Threads(pi) });
    h.wait("pi threads", 5.0, |h| h.project().threads.as_ref().is_some_and(|t| t.provider == "pi"));

    h.send("start pi");
    h.wait("turn 1 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state.kind() == Idle));
    assert_eq!(h.thread_calls("t-0001").len(), 1);

    // 1. Live switch while idle: stays on the SAME RPC process (still 1 invocation!), updates
    //    model_trail, thinking_levels, clamps `minimal` -> `low` on neon, and records model_notice.
    h.cmd(Command::SetThreadModel { slug: "demo".into(), tid: "t-0001".into(), model: "google/gemini-4-argon".into(), effort: "minimal".into() });
    h.wait("clamped live switch", 10.0, |h| {
        h.thread("t-0001").is_some_and(|t| {
            t.model == "google/gemini-4-argon"
                && t.effort == "low"
                && t.thinking_levels == ["low", "medium", "high", "xhigh"]
                && t.model_notice.as_deref().is_some_and(|n| n.contains("Effort set to low") && n.contains("minimal"))
        })
    });
    assert_eq!(h.thread_calls("t-0001").len(), 1, "live switch must not respawn the pi process");
    let trail = h.thread("t-0001").unwrap().model_trail();
    assert_eq!(trail, ["anthropic/claude-haiku-5-5", "google/gemini-4-argon"]);

    // 2. Switch requested mid-turn: queued in PendingModel, applied live when the turn completes.
    h.send_thread("t-0001", "slow turn");
    h.wait("working", 10.0, |h| h.state("t-0001") == Some(Working));
    h.cmd(Command::SetThreadModel { slug: "demo".into(), tid: "t-0001".into(), model: "google/gemini-no-think".into(), effort: "off".into() });
    h.wait("pending recorded", 5.0, |h| h.thread("t-0001").is_some_and(|t| t.pending_model.as_ref().is_some_and(|pm| pm.model == "google/gemini-no-think")));
    h.wait("applied after turn completes", 20.0, |h| {
        h.thread("t-0001").is_some_and(|t| t.turns == 2 && t.pending_model.is_none() && t.model == "google/gemini-no-think" && t.thinking_levels == ["off"])
    });
    assert_eq!(h.thread_calls("t-0001").len(), 1, "still the same live pi process");

    // 3. Switch requested mid-turn when the turn ends Failed: pending_model is KEPT (not dropped)
    //    and applies at the next start!
    h.send_thread("t-0001", "fail turn");
    h.wait("working on fail turn", 10.0, |h| h.state("t-0001") == Some(Working));
    h.cmd(Command::SetThreadModel { slug: "demo".into(), tid: "t-0001".into(), model: "anthropic/claude-opus-5-5".into(), effort: "medium".into() });
    h.wait("failed keeps pending", 20.0, |h| h.state("t-0001") == Some(Failed) && h.thread("t-0001").unwrap().pending_model.is_some());
    // Close the failed idle session and send next message: pending_model applies on spawn.
    h.advance(300);
    h.send_thread("t-0001", "after fail");
    h.wait("recovered on pending model", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 4 && t.model == "anthropic/claude-opus-5-5" && t.pending_model.is_none()));
}

#[test]
fn pi_switch_parked_model_alive_and_closed_and_retry_after_auto_continue() {
    use loom_core::model::AgentChoice;

    // 1. Live parked process + closed parked process both work via SwitchParkedModel.
    let rules = json!([
        coord("park one", "Started.", json!([common::start("Park alive", "hit limit alive")])),
        coord("park two", "Started.", json!([common::start("Park closed", "hit limit closed")])),
        coord("park auto", "Started.", json!([common::start("Park auto", "hit limit retry_after")])),
        quiet_reports(),
        thread_rule("hit limit alive", json!([{"rate_limit": {}}])),
        thread_rule("hit limit closed", json!([{"rate_limit": {}}])),
        thread_rule("hit limit retry_after", json!([{"rate_limit": {"resets_at": T0 + 120}}])),
        thread_rule("Switched to", json!([{"report": {"status": "done", "summary": "finished on new model"}}])),
        thread_rule("The usage limit has reset", json!([{"report": {"status": "done", "summary": "auto resumed"}}])),
    ]);
    // The first parked process must still be alive at its switch, however long the test stalls.
    let mut h = H::with_config("pi-park-switch", rules, |c| c.idle_grace_secs = 600);
    let pi = AgentChoice { provider: "pi".into(), model: "anthropic/claude-haiku-5-5".into(), effort: "low".into() };
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Threads(pi) });
    h.wait("pi threads", 5.0, |h| h.project().threads.as_ref().is_some_and(|t| t.provider == "pi"));

    // Alive parked process: switches live via RPC set_model and finishes on the same process.
    h.send("park one");
    h.wait("t-0001 parked", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.state.kind() == WaitingOnYou && t.state.park().is_some()));
    h.cmd(Command::SwitchParkedModel { slug: "demo".into(), tid: "t-0001".into(), model: "google/gemini-4-argon".into(), effort: "low".into() });
    h.wait("t-0001 finished on neon", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state.kind() == Idle && t.model == "google/gemini-4-argon" && t.state.park().is_none()));
    assert_eq!(h.thread_calls("t-0001").len(), 1, "alive parked process switched in place");

    // Closed parked process (the hub restarted): switches via spawn args on resume.
    h.send("park two");
    h.wait("t-0002 parked", 20.0, |h| h.thread("t-0002").is_some_and(|t| t.state.kind() == WaitingOnYou && t.state.park().is_some()));
    h.restart();
    h.cmd(Command::SwitchParkedModel { slug: "demo".into(), tid: "t-0002".into(), model: "google/gemini-4-argon".into(), effort: "medium".into() });
    h.wait("t-0002 finished after respawn", 20.0, |h| h.thread("t-0002").is_some_and(|t| t.turns == 2 && t.state.kind() == Idle && t.model == "google/gemini-4-argon"));
    assert_eq!(h.thread_calls("t-0002").len(), 2, "closed parked process respawned with new model");

    // 429 retry-after populates resets_at on LimitPark and auto-resumes after reset + grace.
    h.send("park auto");
    h.wait("t-0003 parked with resets_at", 20.0, |h| h.thread("t-0003").is_some_and(|t| t.state.park().is_some_and(|p| p.resets_at == Some(T0 + 120) && p.auto)));
    h.advance(160);
    h.wait("t-0003 auto resumed", 20.0, |h| h.thread("t-0003").is_some_and(|t| t.turns == 2 && t.state.kind() == Idle && t.state.park().is_none()));
}

#[test]
fn a_parked_pi_thread_switches_model_in_place_and_a_claude_thread_stays_read_only() {
    let rules = json!([
        coord("start both", "Started.", json!([
            {"type": "start_thread", "title": "Pi job", "prompt": "pi job", "repo": "demo", "provider": "pi"},
            {"type": "start_thread", "title": "Claude job", "prompt": "claude job", "repo": "demo", "provider": "claude"}
        ])),
        quiet_reports(),
        thread_rule("pi job", json!([{"rate_limit": {}}])),
        thread_rule("claude job", json!([{"report": {"status": "done", "summary": "ok"}}])),
        thread_rule("Switched to", json!([{"report": {"status": "done", "summary": "done on neon"}}])),
    ]);
    let mut h = H::new("switch-parked-model", rules);
    h.send("start both");
    h.wait("both settled", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.state.park().is_some()) && h.thread("t-0002").is_some_and(|t| t.turns == 1));
    // Every new thread runs on pi: make t-0002 one that ran on claude before pi-only.
    assert_eq!(h.thread("t-0002").unwrap().provider, "pi");
    h.hub.shutdown();
    let mut legacy = h.thread("t-0002").unwrap();
    legacy.provider = "claude".into();
    // It was waiting to start when Loom quit: on reload it is stopped, never begun.
    legacy.state = Queued.into();
    legacy.pending_prompt = true;
    h.store.save_thread("demo", &legacy).unwrap();
    h.restart();
    h.wait("reloaded", 10.0, |h| h.thread("t-0002").is_some_and(|t| t.provider == "claude"));
    h.wait("the waiting claude thread stopped", 5.0, |h| h.thread("t-0002").is_some_and(|t| t.state.kind() == Stopped && t.reason().contains("Continue it on pi")));

    // The old thread loads read-only: a message to it is refused in words and nothing starts.
    let turns = h.thread("t-0002").unwrap().turns;
    h.send_thread("t-0002", "hello again");
    h.wait("the refusal", 5.0, |h| h.toasts().iter().any(|t| t.contains("ran on the claude CLI") && t.contains("Continue as new thread")));
    assert_eq!(h.thread("t-0002").unwrap().turns, turns);

    // A claude thread cannot switch model; the parked pi thread switches in place and resumes.
    h.cmd(Command::SwitchParkedModel { slug: "demo".into(), tid: "t-0002".into(), model: "google/gemini-4-argon".into(), effort: String::new() });
    h.wait("claude refusal", 5.0, |h| h.toasts().iter().any(|t| t.contains("is read-only")));
    h.cmd(Command::SwitchParkedModel { slug: "demo".into(), tid: "t-0001".into(), model: "google/gemini-4-argon".into(), effort: "medium".into() });
    h.wait("thread resumed on the new model", 20.0, |h| {
        h.thread("t-0001").is_some_and(|t| t.turns == 2 && t.model == "google/gemini-4-argon" && t.effort == "medium" && t.state.park().is_none())
    });
}

// ---- Threads an earlier Loom imported from a pi session still load, resume and refuse -----------
//
// Loom no longer imports sessions; these are the behaviors stored imported threads keep.

const IMPORTED_ID: &str = "01a22a48-0000-7000-8000-00000000000a";
const GONE_ID: &str = "01a22a48-0000-7000-8000-000000000004";
const WORD: &str = "TULIP-42";

fn argv(c: &Value) -> Vec<String> {
    c["argv"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

fn has_pair(a: &[String], k: &str, v: &str) -> bool {
    a.windows(2).any(|w| w[0] == k && w[1] == v)
}

/// Stop the hub, put the stored imported thread on disk, start the hub again.
fn load_imported(h: &mut H, session_id: &str, cwd: &std::path::Path, file: Option<&std::path::Path>, read_only: Option<&str>) {
    h.hub.shutdown();
    seed_imported_thread(&h.store, "demo", "pi", session_id, cwd, file, read_only);
    h.restart();
    h.wait("the imported thread loads", 10.0, |h| h.thread("t-0001").is_some_and(|t| t.imported.is_some()));
}

#[test]
fn a_stored_imported_pi_thread_resumes_by_file_with_chat_only_checkpoints() {
    let mut h = H::new("imported-resume", json!([quiet_reports()]));
    let repo = h.repo.clone();
    let file = h.home.parent().unwrap().join(format!("2027-01-15T08-00-00-000Z_{IMPORTED_ID}.jsonl"));
    std::fs::write(&file, format!("{}\n", json!({"type": "session", "version": 3, "id": IMPORTED_ID, "timestamp": "2027-01-15T08:00:00.000Z", "cwd": repo}))).unwrap();
    load_imported(&mut h, IMPORTED_ID, &repo, Some(&file), None);
    let t = h.thread("t-0001").unwrap();
    assert_eq!((t.provider.as_str(), t.native_session_id.as_str(), t.state.kind()), ("pi", IMPORTED_ID, Idle));
    assert!(!t.read_only(), "a resumable import takes messages");
    assert_eq!(h.transcript("t-0001").len(), 3, "the stored transcript is shown as it was");
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(h.calls().is_empty(), "loading sends nothing");
    // The files note: chat checkpoints only, nothing created in a folder Loom does not own.
    h.cmd(Command::LoadCheckpoints { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("the files note", 5.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::Checkpoints { tid, files_note: Some(n), .. } if tid == "t-0001" && n.contains("Loom did not create") && n.contains("never creates, removes or cleans"))));
    // The next message continues the CLI's own record by file, under no name of Loom's.
    h.send_thread("t-0001", "And now?");
    turn_done(&mut h, "t-0001", 1);
    let a = argv(&h.thread_calls("t-0001")[0]);
    assert!(has_pair(&a, "--session", file.to_str().unwrap()), "pi continues the record by file: {a:?}");
    assert!(!a.iter().any(|x| x == "--session-dir" || x == "--session-id" || x == "--name"), "{a:?}");
}

#[test]
fn a_stored_read_only_import_cannot_be_sent_to_and_continues_as_a_new_thread() {
    let summary = json!({"goal": "Write the migration tool", "decisions": ["Use SQL files"], "state": format!("Started; the code word is {WORD}"), "open_questions": []});
    let mut h = H::new("imported-readonly", json!([quiet_reports(), {"when": {"role": "handoff"}, "envelope": summary}]));
    let cwd = h.repo.join("old-tool");
    load_imported(&mut h, GONE_ID, &cwd, None, Some("its folder no longer exists"));
    assert!(h.thread("t-0001").unwrap().read_only());
    // It cannot be sent to, in words, and nothing is spawned.
    h.send_thread("t-0001", "Hello?");
    h.wait("the refusal", 5.0, |h| h.toasts().iter().any(|t| t.contains("read-only import")));
    std::thread::sleep(std::time::Duration::from_millis(150));
    assert!(h.calls().is_empty());
    assert!(!h.transcript("t-0001").iter().any(|i| i.text() == "Hello?"), "the refused message was not kept as pending");
    // Nor can it be handed off in place.
    h.cmd(Command::Handoff { slug: "demo".into(), tid: "t-0001".into(), to: None });
    h.wait("the handoff refusal", 5.0, |h| h.toasts().iter().any(|t| t.contains("read-only import")));
    // Continue as new thread: one summary call, then a fresh ordinary thread whose first message
    // carries the packet.
    h.cmd(Command::ContinueImport { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("the new thread's first turn", 30.0, |h| h.threads().len() == 2 && h.thread("t-0002").is_some_and(|x| x.turns == 1));
    let new = h.thread("t-0002").unwrap();
    assert!(new.imported.is_none() && new.started && new.native_session_id != GONE_ID, "an ordinary thread on a fresh session");
    assert_eq!(new.title, "Write the migration tool (continued)");
    assert!(new.seed_packet.is_none(), "delivered once");
    assert_eq!(h.calls().iter().filter(|c| c["env"]["LOOM_ROLE"] == "handoff").count(), 1, "one stripped summary call");
    let first = sent_texts(&h.thread_calls("t-0002")[..1]).into_iter().next().unwrap();
    assert!(first.contains("<handoff_packet>") && first.contains(WORD), "{first}");
    let item = h.transcript("t-0001").into_iter().rev().find(|i| i.kind() == "handoff").unwrap();
    assert_eq!(item.status(), "done");
    assert!(item.detail().starts_with("Continued as a new thread, t-0002."), "{}", item.detail());
    assert!(h.thread_calls("t-0001").iter().all(|c| c["env"]["LOOM_ROLE"] == "handoff"), "the read-only import itself never ran");
}

#[cfg(test)]
fn assert_force_stop_races_and_guards(h: &mut H) {
    let calls_before = h.thread_calls("t-0001").len();
    let turns_before = h.thread("t-0001").expect("thread").turns;
    h.cmd(Command::ForceStopAndSwitchThreadModel { slug: "demo".into(), tid: "t-0001".into(), model: "google/gemini-4-argon".into(), effort: "medium".into() });
    h.wait("race switch applied cleanly", 5.0, |h| {
        h.thread("t-0001").is_some_and(|t| t.model == "google/gemini-4-argon" && t.effort == "medium")
            && h.toasts().iter().any(|t| t.contains("Turn already finished"))
    });
    assert_eq!((h.thread("t-0001").expect("thread").turns, h.thread_calls("t-0001").len()), (turns_before, calls_before));

    h.send_thread("t-0001", "short fail");
    h.wait("working short fail", 10.0, |h| h.state("t-0001") == Some(Working));
    h.cmd(Command::SetThreadModel { slug: "demo".into(), tid: "t-0001".into(), model: "anthropic/claude-opus-5-5".into(), effort: "medium".into() });
    h.wait("pending kept before stop", 5.0, |h| h.thread("t-0001").is_some_and(|t| t.pending_model.is_some()));
    h.cmd(Command::StopThread { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("stopped keeps pending", 10.0, |h| h.state("t-0001") == Some(Stopped) && h.thread("t-0001").is_some_and(|t| t.pending_model.is_some()));
    h.send_thread("t-0001", "after resume error");
    h.wait("immediate send applies pending", 15.0, |h| {
        h.thread("t-0001").is_some_and(|t| t.model == "anthropic/claude-opus-5-5" && t.effort == "medium" && t.pending_model.is_none() && t.last_report.contains("recovered on opus"))
    });

    h.send_thread("t-0001", "ask permission");
    h.wait("waiting on permission", 10.0, |h| h.state("t-0001") == Some(WaitingOnYou));
    h.cmd(Command::ForceStopAndSwitchThreadModel { slug: "demo".into(), tid: "t-0001".into(), model: "google/gemini-4-argon".into(), effort: "medium".into() });
    h.wait("refused while request open", 5.0, |h| h.toasts().iter().any(|t| t.contains("Answer or deny the open request")));
    assert_eq!(h.state("t-0001"), Some(WaitingOnYou));
    assert!(h.transcript("t-0001").iter().any(|i| i.kind() == "permission" && i.status() == "open"));
}

#[test]
fn force_stop_and_switch_thread_model_preserves_history_worktree_and_handles_races_and_errors() {
    use loom_core::model::AgentChoice;

    let rules = json!([
        coord("start pi", "Started.", json!([common::start("Pi switch", "first turn")])),
        quiet_reports(),
        thread_rule("first turn", json!([{"fs": {"write": "keep.txt", "content": "turn 1 data\n"}}, {"report": {"status": "done", "summary": "first done"}}])),
        thread_rule("slow midturn", json!([{"fs": {"write": "wip.txt", "content": "in flight wip\n"}}, {"text": "working ", "repeat": 400, "delay_ms": 50}, {"report": {"status": "done", "summary": "never completes"}}])),
        thread_rule("Your last turn was stopped to switch to", json!([{"report": {"status": "done", "summary": "resumed cleanly on opus"}}])),
        thread_rule("short fail", json!([{"text": "working ", "repeat": 200, "delay_ms": 50}])),
        thread_rule("after resume error", json!([{"report": {"status": "done", "summary": "recovered on opus"}}])),
        thread_rule("ask permission", json!([{"tool": "bash", "input": {"command": "ls"}, "ask_permission": true, "result": "ok"}, {"report": {"status": "done", "summary": "after perm"}}])),
    ]);
    let mut h = H::new("pi-force-stop-switch", rules);
    let haiku = AgentChoice { provider: "pi".into(), model: "anthropic/claude-haiku-5-5".into(), effort: "low".into() };
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Threads(haiku) });
    h.wait("pi threads", 5.0, |h| h.project().threads.as_ref().is_some_and(|t| t.provider == "pi"));

    h.send("start pi");
    h.wait("turn 1 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state.kind() != Working));
    let wt = std::path::PathBuf::from(&h.thread("t-0001").unwrap().cwd);
    assert_eq!(std::fs::read_to_string(wt.join("keep.txt")).unwrap(), "turn 1 data\n");

    h.send_thread("t-0001", "slow midturn");
    h.wait("working", 10.0, |h| h.state("t-0001") == Some(Working));
    h.cmd(Command::SetThreadModel { slug: "demo".into(), tid: "t-0001".into(), model: "anthropic/claude-opus-5-5".into(), effort: "high".into() });
    h.wait("pending recorded", 5.0, |h| h.thread("t-0001").is_some_and(|t| t.pending_model.is_some()));
    h.cmd(Command::SetThreadModel { slug: "demo".into(), tid: "t-0001".into(), model: "anthropic/claude-haiku-5-5".into(), effort: "low".into() });
    h.wait("pending cleared on revert", 5.0, |h| h.thread("t-0001").is_some_and(|t| t.pending_model.is_none()));

    h.cmd(Command::ForceStopAndSwitchThreadModel { slug: "demo".into(), tid: "t-0001".into(), model: "anthropic/claude-opus-5-5".into(), effort: "high".into() });
    h.wait("resumed on opus", 20.0, |h| {
        h.thread("t-0001").is_some_and(|t| t.model == "anthropic/claude-opus-5-5" && t.effort == "high" && t.pending_model.is_none() && t.state.kind() == ReadyForReview && t.last_report.contains("resumed cleanly on opus"))
    });
    assert_eq!(std::fs::read_to_string(wt.join("keep.txt")).unwrap(), "turn 1 data\n");
    assert_eq!(std::fs::read_to_string(wt.join("wip.txt")).unwrap(), "in flight wip\n");
    let calls = h.thread_calls("t-0001");
    assert_eq!((calls.len(), &calls[1]["resume"]), (2, &json!(true)));
    let a = argv(&calls[1]);
    assert!(has_pair(&a, "--model", "anthropic/claude-opus-5-5") && has_pair(&a, "--thinking", "high"), "{a:?}");
    h.wait("interrupted and resumed turn checkpoints exist", 10.0, |h| {
        h.events.iter().rev().any(|e| matches!(e, UiEvent::Checkpoints { tid, items, .. } if tid == "t-0001"
            && items.iter().any(|c| c.summary.contains("Stopped before it finished: switched to Claude Opus 5.5") && c.oid.is_some())
            && items.iter().any(|c| c.summary.contains("resumed cleanly on opus") && c.oid.is_some())))
    });
    let cps = h.events.iter().rev().find_map(|e| if let UiEvent::Checkpoints { tid, items, .. } = e && tid == "t-0001" { Some(items.clone()) } else { None }).unwrap();
    let stop_idx = cps.iter().position(|c| c.summary.contains("Stopped before it finished: switched to Claude Opus 5.5")).unwrap();
    let resume_idx = cps.iter().position(|c| c.summary.contains("resumed cleanly on opus")).unwrap();
    assert!(stop_idx < resume_idx);

    assert_force_stop_races_and_guards(&mut h);
}

#[test]
fn declared_write_ledger_ignores_denied_writes_and_stays_separate_from_revert() {
    let rules = json!([
        coord("build", "Started.", json!([common::start("Denied write test", "denied write turn")])),
        quiet_reports(),
        thread_rule("denied write turn", json!([
            {"tool": "Write", "input": {"file_path": "blocked.rs"}, "ask_permission": true},
            {"tool": "Edit", "input": {"file_path": "kept.rs"}},
            {"fs": {"write": "kept.rs", "content": "v1\n"}},
            {"report": {"status": "done", "summary": "Edited kept.rs only"}}
        ])),
    ]);
    let mut h = H::new("p5b-denied-write", rules);
    // Manual permission mode so the gated Write prompts and can be denied.
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PermissionMode(PermissionMode::Manual) });
    h.wait("manual mode", 5.0, |h| h.eff().permission_mode == PermissionMode::Manual);
    h.send("build");
    h.wait("permission asked", 20.0, |h| h.state("t-0001") == Some(WaitingOnYou));
    let req = h.transcript("t-0001").iter().find_map(|i| {
        if let Item::Permission(p) = &i.body && p.status == ReqStatus::Open {
            Some(p.id.clone())
        } else {
            None
        }
    }).expect("open permission id");
    h.cmd(Command::AnswerPermission { slug: "demo".into(), tid: "t-0001".into(), req, choice: loom_core::hub::PermChoice::Deny(None) });
    h.wait("turn finished after denial", 20.0, |h| {
        h.thread("t-0001").is_some_and(|t| t.turns == 1)
            && h.events.iter().rev().any(|e| matches!(e, UiEvent::Checkpoints { tid, items, .. } if tid == "t-0001" && items.len() == 2))
    });

    let ledger = h.store.read_turn_changes("demo", "t-0001");
    assert_eq!(ledger.len(), 1);
    assert_eq!(ledger[0].declared_writes, vec!["kept.rs"], "denied write must never appear in turn_changes.jsonl: {ledger:?}");

    // Whole-worktree revert still works independently and never deletes turn_changes.jsonl.
    let wt = std::path::PathBuf::from(h.thread("t-0001").unwrap().cwd);
    assert!(wt.join("kept.rs").exists());
    h.cmd(Command::Revert { slug: "demo".into(), tid: "t-0001".into(), id: 1, what: loom_core::checkpoint::RevertWhat::Files });
    h.wait("reverted to start", 10.0, |_| !wt.join("kept.rs").exists());
    assert_eq!(h.store.read_turn_changes("demo", "t-0001"), ledger, "turn_changes.jsonl remains append-only and separate from revert");
}
