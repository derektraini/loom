//! Phase 3 (Tier 2) hub behaviour, against the fake CLI.
//!
//! Q1: same-thread provider handoff. A thread continues on the other provider in place; the
//! receiving provider starts a fresh session seeded with a handoff packet whose summary comes from
//! one stripped one-shot on that provider.

mod common;
use common::*;
use loom_core::checkpoint::{Checkpoint, RevertWhat};
use loom_core::hub::{Command, ProjectPatch, UiEvent};
use loom_core::model::ThreadState::*;
use loom_core::model::{AgentChoice, TranscriptItem};
use serde_json::{Value, json};

// ---- Q1: same-thread provider handoff ---------------------------------------------------------

const GOAL: &str = "Make the checkout tests pass reliably";
const DECISION: &str = "Pin the clock because the test depends on midnight";
const STATE: &str = "Two commits on the branch; the rounding fix is done";
const QUESTION: &str = "Should the 5% rollout wait for QA?";

fn summary() -> Value {
    json!({"goal": GOAL, "decisions": [DECISION], "state": STATE, "open_questions": [QUESTION]})
}

/// The summary one-shot on claude: schema output, like the real CLI.
fn claude_summary() -> Value {
    json!({"when": {"role": "handoff"}, "envelope": summary()})
}

/// The summary one-shot on pi: pi has no schema output, so a fenced JSON block.
fn pi_summary() -> Value {
    json!({"when": {"role": "handoff"}, "text": format!("```json\n{}\n```", summary())})
}

fn use_pi(h: &mut H) {
    h.cmd(Command::UpdateProject { slug: "demo".into(), patch: ProjectPatch { threads: Some(AgentChoice { provider: "pi".into(), model: "haiku".into(), effort: "low".into() }), ..Default::default() } });
    h.wait("pi threads", 5.0, |h| h.project().threads.provider == "pi");
}

fn start(h: &H, prompt: &str) {
    h.cmd(Command::StartThread { slug: "demo".into(), title: "Fix tests".into(), prompt: prompt.into(), repo: Some("demo".into()) });
}

/// Wait for turn `n` to end and its checkpoint to be written (the checkpoint follows the state).
fn turn_done(h: &mut H, tid: &str, n: u32) {
    let tid2 = tid.to_owned();
    h.wait(&format!("turn {n}"), 30.0, move |h| h.thread(&tid2).is_some_and(|t| t.turns == n && !matches!(t.state, Working | Queued)) && loom_core::store::read_jsonl::<Checkpoint>(&h.store.thread_dir("demo", &tid2).join("checkpoints.jsonl")).iter().any(|c| c.kind == "turn" && c.turn == n));
}

fn turn(h: &mut H, tid: &str, text: &str, n: u32) {
    h.send_thread(tid, text);
    turn_done(h, tid, n);
}

fn handoff(h: &H, tid: &str) {
    h.cmd(Command::Handoff { slug: "demo".into(), tid: tid.into(), to: None });
}

fn handoff_item(h: &H, tid: &str) -> Option<TranscriptItem> {
    h.transcript(tid).into_iter().rev().find(|i| i.kind == "handoff")
}

fn handed_off(h: &mut H, tid: &str, to: &str) {
    handoff(h, tid);
    let to = to.to_owned();
    h.wait("the handoff", 30.0, move |h| h.thread(tid).is_some_and(|t| t.provider == to) && handoff_item(h, tid).is_some_and(|i| i.status == "done"));
}

/// Invocations of the summary one-shot.
fn summary_calls(h: &H) -> Vec<Value> {
    h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "handoff").collect()
}

/// Session invocations of the thread on one provider (`claude` or `pi`).
fn sessions(h: &H, tid: &str, provider: &str) -> Vec<Value> {
    h.thread_calls(tid).into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "thread" && (c["provider"] == "pi") == (provider == "pi")).collect()
}

/// Every message written to the thread's sessions on one provider.
fn writes(h: &H, tid: &str, provider: &str) -> Vec<String> {
    sessions(h, tid, provider).iter().flat_map(|c| c["stdin"].as_array().cloned().unwrap_or_default()).filter(|l| l["type"] == "user" || l["type"] == "prompt" || l["type"] == "steer" || l["type"] == "follow_up").map(|l| l.to_string()).collect()
}

fn mark(i: usize) -> String {
    format!("MARK{i:02}")
}

#[test]
fn a_claude_thread_continues_on_pi_with_the_packet_and_keeps_its_place() {
    let mut rules = vec![pi_summary(), quiet_reports()];
    rules.push(thread_rule("after the handoff", json!([{"report": {"status": "done", "summary": "Pi carried on"}}])));
    let mut h = H::new("q1-c2p", json!(rules));
    h.cmd(Command::SaveInstructions { slug: "demo".into(), text: "Always run the linter before reporting.".into() });
    start(&h, &format!("{} start the work", mark(1)));
    turn_done(&mut h, "t-0001", 1);
    for i in 2..=11 {
        turn(&mut h, "t-0001", &format!("{} carry on", mark(i)), i as u32);
    }
    let before = h.thread("t-0001").unwrap();
    let cps_before: Vec<Checkpoint> = loom_core::store::read_jsonl(&h.store.thread_dir("demo", "t-0001").join("checkpoints.jsonl"));
    assert_eq!(before.provider, "claude");
    assert!(before.cost_checkpoint_usd > 0.0);

    handed_off(&mut h, "t-0001", "pi");
    let t = h.thread("t-0001").unwrap();
    // Same thread, same worktree, same branch, same checkpoints; a new provider session.
    assert_eq!((t.id.as_str(), t.cwd.as_str(), t.branch.as_deref(), t.base_oid.as_deref()), (before.id.as_str(), before.cwd.as_str(), before.branch.as_deref(), before.base_oid.as_deref()));
    assert!(t.native_session_id != before.native_session_id && !t.started);
    assert_eq!(t.provider_trail(), ["claude", "pi"]);
    assert_eq!(t.segments.len(), 2);
    assert_eq!((t.segments[0].provider.as_str(), t.segments[0].native_session_id.as_str()), ("claude", before.native_session_id.as_str()));
    assert_eq!((t.segments[1].provider.as_str(), t.segments[1].since_turn), ("pi", 11));
    assert_eq!(t.cost_checkpoint_usd, 0.0, "the cost checkpoint restarts with the new session");
    assert_eq!(t.seed_packet.as_deref(), Some("001.md"));
    let cps_after: Vec<Checkpoint> = loom_core::store::read_jsonl(&h.store.thread_dir("demo", "t-0001").join("checkpoints.jsonl"));
    assert_eq!(cps_after.len(), cps_before.len(), "the checkpoints are the thread's, untouched");
    assert!(cps_after.iter().all(|c| c.provider == "claude"));

    // The summary came from one stripped one-shot on the receiving provider: no tools, no session.
    let calls = summary_calls(&h);
    assert_eq!(calls.len(), 1, "one summary call");
    let argv: Vec<String> = calls[0]["argv"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_owned()).collect();
    assert_eq!(calls[0]["provider"], "pi", "the receiving provider writes the summary");
    assert!(argv.contains(&"--no-tools".into()) && argv.contains(&"--no-session".into()) && argv.windows(2).any(|w| w == ["--mode", "json"]), "{argv:?}");
    assert!(!argv.iter().any(|a| a == "rpc"), "never a conversational session");
    let prompt = calls[0]["prompt"].as_str().unwrap_or_default();
    assert!(prompt.contains("<event type=\"handoff_summary\">") && prompt.contains(&mark(1)) && prompt.contains(&mark(11)), "the summarizer sees the conversation");

    // The event in the thread, and on the strip.
    let item = handoff_item(&h, "t-0001").unwrap();
    assert_eq!((item.id.as_str(), item.tool.as_str()), ("claude", "pi"));
    assert!(item.detail.starts_with("Summary written by pi"), "{}", item.detail);
    assert!(item.text.starts_with("This thread, \"Fix tests\", was running on claude"), "{}", &item.text[..80.min(item.text.len())]);
    // (The note is emitted just after the event is written to disk, which is what the wait above saw.)
    h.wait("the strip note", 5.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::ThreadNote { tid, text, .. } if tid == "t-0001" && text == "handed off from claude to pi")));
    let packet = std::fs::read_to_string(h.store.thread_dir("demo", "t-0001").join("handoffs/001.md")).unwrap();
    assert_eq!(packet, item.text);
    // A handoff by itself spends nothing on the new session: no pi session yet.
    assert!(sessions(&h, "t-0001", "pi").is_empty());

    // The next message carries the packet to a fresh pi session.
    turn(&mut h, "t-0001", "after the handoff, carry on", 12);
    let pi = sessions(&h, "t-0001", "pi");
    assert_eq!(pi.len(), 1);
    assert_eq!(pi[0]["session_id"], t.native_session_id.as_str());
    let first = writes(&h, "t-0001", "pi");
    assert_eq!(first.len(), 1);
    let sent = &first[0];
    for want in ["<handoff_packet>", "Always run the linter before reporting.", GOAL, DECISION, STATE, QUESTION, "The last 10 of 11 turns, verbatim", "after the handoff, carry on"] {
        assert!(sent.contains(want), "missing {want:?} in what pi was sent: {sent}");
    }
    for i in 2..=11 {
        assert!(sent.contains(&mark(i)), "turn {i} is one of the last ten");
    }
    assert!(!sent.contains(&mark(1)), "the 11th-oldest turn is not carried verbatim");
    let t = h.thread("t-0001").unwrap();
    assert!(t.seed_packet.is_none() && t.started && t.provider == "pi" && t.last_report == "Pi carried on");
    assert!(!h.thread_calls("t-0001").iter().any(|c| c["provider"] != "pi" && c["n"].as_u64() > calls[0]["n"].as_u64()), "nothing more went to claude");

    // Usage: the summary call is the receiving provider's, and the new session's cost is a
    // delta against a checkpoint that restarted with it.
    let rows: Vec<_> = h.usage().into_iter().filter(|r| r.thread.as_deref() == Some("t-0001")).collect();
    assert_eq!(rows.iter().filter(|r| r.provider == "claude").count(), 11);
    let pi_rows: Vec<_> = rows.iter().filter(|r| r.provider == "pi").collect();
    assert_eq!(pi_rows.len(), 2, "the summary call and the first pi turn: {pi_rows:?}");
    assert!(pi_rows.iter().all(|r| r.scope == "thread"));
    let last = pi_rows.last().unwrap();
    assert_eq!(last.cost_usd.map(|c| (c * 1e6).round() as i64), Some((t.cost_checkpoint_usd * 1e6).round() as i64), "the first turn's cost is its whole session total");
}

#[test]
fn a_pi_thread_continues_on_claude_and_the_cost_checkpoint_restarts() {
    let rules = json!([
        claude_summary(),
        quiet_reports(),
        thread_rule("on claude now", json!([{"report": {"status": "done", "summary": "Claude carried on"}}])),
    ]);
    let mut h = H::new("q1-p2c", rules);
    use_pi(&mut h);
    start(&h, "pi turn one");
    turn_done(&mut h, "t-0001", 1);
    assert_eq!(h.thread("t-0001").unwrap().provider, "pi");
    turn(&mut h, "t-0001", "pi turn two", 2);
    let before = h.thread("t-0001").unwrap();
    assert!(before.cost_checkpoint_usd > 0.0);

    handed_off(&mut h, "t-0001", "claude");
    let t = h.thread("t-0001").unwrap();
    assert_eq!(t.provider_trail(), ["pi", "claude"]);
    assert_eq!((t.cwd.as_str(), t.branch.as_deref()), (before.cwd.as_str(), before.branch.as_deref()));
    assert_eq!(t.cost_checkpoint_usd, 0.0);
    // The summary: one claude one-shot, schema output, an explicit empty tool list, no session.
    let calls = summary_calls(&h);
    assert_eq!(calls.len(), 1);
    assert!(calls[0]["provider"] != "pi");
    let argv: Vec<String> = calls[0]["argv"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_owned()).collect();
    assert!(argv.windows(2).any(|w| w[0] == "--tools" && w[1].is_empty()), "no tools: {argv:?}");
    assert!(argv.iter().any(|a| a == "--json-schema") && argv.iter().any(|a| a == "--system-prompt-file"));
    assert!(!argv.iter().any(|a| a == "--input-format" || a == "--session-id" || a == "--resume"), "never a session: {argv:?}");
    assert_eq!(calls[0]["session_id"].as_str().map(|s| s.starts_with("00000000-0000-4000-8000-")), Some(true));
    assert!(handoff_item(&h, "t-0001").unwrap().detail.starts_with("Summary written by claude"));

    turn(&mut h, "t-0001", "on claude now, carry on", 3);
    let claude = sessions(&h, "t-0001", "claude");
    assert_eq!(claude.len(), 1);
    assert_eq!((claude[0]["resume"].as_bool(), claude[0]["session_id"].as_str()), (Some(false), Some(t.native_session_id.as_str())), "a fresh claude session");
    let sent = &writes(&h, "t-0001", "claude")[0];
    for want in ["<handoff_packet>", "running on pi and continues with you (claude)", GOAL, DECISION, STATE, QUESTION, "pi turn one", "pi turn two"] {
        assert!(sent.contains(want), "missing {want:?}: {sent}");
    }
    // The fake claude reports a session total of 0.001 after its first turn. Against the pi
    // session's checkpoint that would have been counted as no spend at all.
    let t = h.thread("t-0001").unwrap();
    let row = h.usage().into_iter().rev().find(|r| r.thread.as_deref() == Some("t-0001")).unwrap();
    assert_eq!((row.provider.as_str(), row.cost_usd.map(|c| (c * 1e6).round() as i64)), ("claude", Some(1000)));
    assert_eq!((t.cost_checkpoint_usd * 1e6).round() as i64, 1000);
    let summary_row = h.usage().into_iter().find(|r| r.thread.as_deref() == Some("t-0001") && r.provider == "claude").unwrap();
    assert_eq!(summary_row.cost_usd.map(|c| (c * 1e6).round() as i64), Some(500), "the summary call is claude's, at its own cost");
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
    handed_off(&mut h, "t-0001", "pi");
    let item = handoff_item(&h, "t-0001").unwrap();
    assert!(item.detail.contains("No summary could be written") && item.detail.contains("model overloaded"), "{}", item.detail);
    assert!(item.text.contains("assembled from the thread record") && item.text.contains("**Goal.** FIRST request"), "{}", item.text);
    // The handoff happened anyway, and the next message carries the fallback packet.
    turn(&mut h, "t-0001", "SECOND request", 2);
    assert!(writes(&h, "t-0001", "pi")[0].contains("assembled from the thread record"));
    // Back to claude: a reply with no summary in it is the same fallback.
    handed_off(&mut h, "t-0001", "claude");
    let item = handoff_item(&h, "t-0001").unwrap();
    assert!(item.detail.contains("its answer held no usable summary"), "{}", item.detail);
    assert_eq!(h.thread("t-0001").unwrap().provider_trail(), ["claude", "pi", "claude"]);
    assert_eq!(summary_calls(&h).len(), 2, "one summary call per handoff");
}

#[test]
fn a_parked_thread_hands_its_pending_turn_to_the_other_provider_and_never_writes_to_the_parked_one_again() {
    let rules = json!([
        pi_summary(),
        quiet_reports(),
        thread_rule("Continue the turn the usage limit interrupted on claude", json!([{"fs": {"write": "done.txt", "content": "ok\n"}}, {"git_commit": "finish on pi"}, {"report": {"status": "done", "summary": "Finished on pi"}}])),
        thread_rule("the original request", json!([{"text": "working"}, {"rate_limit": {"status": "rejected", "no_reset": true}}])),
    ]);
    let mut h = H::new("q1-parked", rules);
    h.wall_clock();
    start(&h, "the original request: add done.txt");
    h.wait("parked", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.state == WaitingOnYou && t.limit_park.is_some()));
    let parked_writes = writes(&h, "t-0001", "claude");
    assert_eq!(parked_writes.len(), 1, "claude took the request once");
    let claude_procs = sessions(&h, "t-0001", "claude").len();

    handoff(&h, "t-0001");
    h.wait("the pending turn ran on pi", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.last_report == "Finished on pi" && t.state == ReadyForReview));
    let t = h.thread("t-0001").unwrap();
    assert!(t.limit_park.is_none() && t.limit_resets_at.is_none() && t.provider == "pi", "the park is cleared");
    // Zero further writes to the parked provider: no new process, no new message, no resume nudge.
    assert_eq!(sessions(&h, "t-0001", "claude").len(), claude_procs);
    assert_eq!(writes(&h, "t-0001", "claude"), parked_writes);
    assert!(!h.calls().iter().any(|c| c["provider"] != "pi" && c["env"]["LOOM_ROLE"] == "thread" && c["resume"] == true), "the parked session was never resumed");
    assert!(!h.transcript("t-0001").iter().any(|i| i.kind == "user" && i.text.contains("limit has reset")));
    // pi got the packet and the pending request in one app-written message.
    let pi = writes(&h, "t-0001", "pi");
    assert_eq!(pi.len(), 1, "{pi:?}");
    assert!(pi[0].contains("<handoff_packet>") && pi[0].contains("Continue the turn the usage limit interrupted on claude. The request was:") && pi[0].contains("the original request: add done.txt"));
    assert!(h.transcript("t-0001").iter().any(|i| i.kind == "user" && i.text.starts_with("Continue the turn the usage limit interrupted on claude") && i.status == "sent"));
    assert!(std::path::Path::new(&t.cwd).join("done.txt").exists());
    // The user's request reached a CLI session once on each side of the handoff: claude took it
    // before the limit, pi was handed it. It was never re-sent to claude.
    assert_eq!(writes(&h, "t-0001", "claude").iter().filter(|w| w.contains("the original request")).count(), 1);
}

#[test]
fn a_handoff_is_refused_while_a_turn_runs_and_while_one_is_being_prepared() {
    let rules = json!([
        {"when": {"role": "handoff"}, "delay_ms": 1500, "envelope": summary()},
        quiet_reports(),
        thread_rule("written while preparing", json!([{"report": {"status": "done", "summary": "Pi took it"}}])),
        thread_rule("long turn", json!([{"text": "tick ", "delay_ms": 50, "repeat": 400}])),
    ]);
    let mut h = H::new("q1-refuse", rules);
    start(&h, "long turn please");
    h.wait("working", 30.0, |h| h.state("t-0001") == Some(Working));
    handoff(&h, "t-0001");
    h.wait("the refusal", 5.0, |h| h.toasts().iter().any(|t| t.contains("Not handed off") && t.contains("is working") && t.contains("Stop it or wait")));
    assert!(handoff_item(&h, "t-0001").is_none() && summary_calls(&h).is_empty());
    assert_eq!(h.thread("t-0001").unwrap().provider, "claude");
    h.cmd(Command::StopThread { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("stopped", 20.0, |h| h.state("t-0001") == Some(Stopped));
    // Already on that provider.
    h.cmd(Command::Handoff { slug: "demo".into(), tid: "t-0001".into(), to: Some("claude".into()) });
    h.wait("already there", 5.0, |h| h.toasts().iter().any(|t| t.contains("is already on claude")));
    // A second request while the first is being prepared.
    handoff(&h, "t-0001");
    h.wait("preparing", 10.0, |h| handoff_item(h, "t-0001").is_some_and(|i| i.status == "preparing"));
    handoff(&h, "t-0001");
    h.wait("the second refusal", 5.0, |h| h.toasts().iter().any(|t| t.contains("already being prepared")));
    // A message written meanwhile waits and goes to the new provider.
    h.send_thread("t-0001", "written while preparing");
    h.wait("done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.provider == "pi" && t.turns == 2 && t.state != Working));
    assert_eq!(summary_calls(&h).len(), 1);
    assert!(writes(&h, "t-0001", "pi")[0].contains("written while preparing") && writes(&h, "t-0001", "pi")[0].contains("<handoff_packet>"));
    assert!(!writes(&h, "t-0001", "claude").iter().any(|w| w.contains("written while preparing")));
}

#[test]
fn a_handoff_cut_off_by_a_quit_leaves_the_thread_on_its_old_provider() {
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
    h.wait("held", 5.0, |h| h.transcript("t-0001").iter().any(|i| i.text == "written while preparing" && i.status == "pending"));
    h.restart();
    h.wait("the project after restart", 10.0, |h| h.thread("t-0001").is_some());
    let t = h.thread("t-0001").unwrap();
    assert_eq!((t.provider.as_str(), t.native_session_id.as_str(), t.started), ("claude", before.native_session_id.as_str(), true), "nothing was switched");
    assert!(t.segments.is_empty() && t.seed_packet.is_none());
    let item = handoff_item(&h, "t-0001").unwrap();
    assert_eq!(item.status, "interrupted");
    assert!(item.detail.contains("still on claude"), "{}", item.detail);
    let held = h.transcript("t-0001").into_iter().find(|i| i.text == "written while preparing").unwrap();
    assert_eq!(held.status, "failed", "never sent, and never sent later");
    assert!(!h.store.thread_dir("demo", "t-0001").join("handoffs/001.md").exists());
    // The thread carries on where it was: the next message resumes the claude session.
    std::thread::sleep(std::time::Duration::from_millis(300));
    turn(&mut h, "t-0001", "after the restart", 2);
    let last = sessions(&h, "t-0001", "claude").pop().unwrap();
    assert_eq!((last["resume"].as_bool(), last["session_id"].as_str()), (Some(true), Some(before.native_session_id.as_str())));
    assert!(!last["stdin"].to_string().contains("written while preparing") && !last["stdin"].to_string().contains("handoff_packet"));
    assert!(sessions(&h, "t-0001", "pi").is_empty());

    // A crash leaves the item `preparing` on disk: the next launch says it was interrupted.
    h.hub.shutdown();
    let path = h.store.transcript_path("demo", "t-0001");
    let mut items = h.store.transcript("demo", "t-0001");
    let n = items.last().unwrap().n + 1;
    items.push(TranscriptItem { n, ts: 0, kind: "handoff".into(), text: String::new(), tool: "pi".into(), id: "claude".into(), status: "preparing".into(), detail: String::new(), ..Default::default() });
    loom_core::store::write_jsonl(&path, &items).unwrap();
    h.restart();
    h.wait("recovered", 10.0, |h| handoff_item(h, "t-0001").is_some_and(|i| i.n == n && i.status == "interrupted"));
    assert!(handoff_item(&h, "t-0001").unwrap().detail.contains("Loom quit before the handoff to pi finished"));
    assert_eq!(h.thread("t-0001").unwrap().provider, "claude");
}

fn cps(h: &H) -> Vec<Checkpoint> {
    loom_core::store::read_jsonl(&h.store.thread_dir("demo", "t-0001").join("checkpoints.jsonl"))
}

#[test]
fn checkpoints_diff_comments_and_files_work_across_a_handoff() {
    let rules = json!([
        pi_summary(),
        quiet_reports(),
        thread_rule("Review feedback", json!([{"fs": {"write": "a.txt", "content": "addressed by pi\n"}}, {"report": {"status": "done", "summary": "Pi addressed the feedback"}}])),
        thread_rule("turn two", json!([{"fs": {"write": "a.txt", "content": "two\n"}}, {"report": {"status": "done", "summary": "Did turn two"}}])),
        thread_rule("turn one", json!([{"fs": {"write": "a.txt", "content": "one\n"}}, {"git_commit": "one"}, {"report": {"status": "done", "summary": "Did turn one"}}])),
    ]);
    let mut h = H::new("q1-cps", rules);
    start(&h, "turn one");
    h.wait("turn 1", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state == ReadyForReview) && cps(h).len() == 2);
    let turn1 = cps(&h)[1].clone();
    assert_eq!(turn1.provider, "claude");
    handed_off(&mut h, "t-0001", "pi");
    turn(&mut h, "t-0001", "turn two", 2);
    let dir = std::path::PathBuf::from(h.thread("t-0001").unwrap().cwd);
    assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "two\n");
    assert_eq!(cps(&h).last().unwrap().provider, "pi", "a checkpoint records the provider it was taken on");
    // A checkpoint from before the handoff still reverts the files after it.
    h.drain();
    h.events.clear();
    h.cmd(Command::Revert { slug: "demo".into(), tid: "t-0001".into(), id: turn1.id, what: RevertWhat::Files });
    h.wait("reverted", 15.0, |h| h.toasts().iter().any(|t| t.starts_with("Reverted files")));
    assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "one\n");
    assert_eq!(h.thread("t-0001").unwrap().provider, "pi", "a files revert does not touch the session");
    // The diff and its comments are git-level: the review loads and a comment reaches pi.
    h.cmd(Command::LoadReview { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("the review", 10.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::Review { diff, .. } if diff.contains("a.txt"))));
    h.cmd(Command::AddComment { slug: "demo".into(), tid: "t-0001".into(), path: "a.txt".into(), side: "new".into(), line: 1, end_line: 1, line_text: "one".into(), text: "Say who wrote this.".into() });
    h.wait("the comment", 5.0, |h| h.store.thread_dir("demo", "t-0001").join("comments.json").exists());
    h.cmd(Command::SendComments { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("pi addressed it", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.last_report == "Pi addressed the feedback"));
    assert!(writes(&h, "t-0001", "pi").iter().any(|w| w.contains("Review feedback on your changes") && w.contains("1. a.txt:1") && w.contains("Say who wrote this.")));
    assert!(!writes(&h, "t-0001", "claude").iter().any(|w| w.contains("Review feedback")));
}

#[test]
fn a_chat_revert_across_a_handoff_goes_back_to_the_earlier_provider_session() {
    let rules = json!([
        pi_summary(),
        quiet_reports(),
        thread_rule("turn five", json!([{"report": {"status": "done", "summary": "Did turn five"}}])),
        thread_rule("turn four", json!([{"report": {"status": "done", "summary": "Did turn four"}}])),
        thread_rule("turn three", json!([{"report": {"status": "done", "summary": "Did turn three"}}])),
        thread_rule("turn two", json!([{"report": {"status": "done", "summary": "Did turn two"}}])),
        thread_rule("turn one", json!([{"report": {"status": "done", "summary": "Did turn one"}}])),
    ]);
    let mut h = H::new("q1-revert", rules);
    start(&h, "turn one");
    turn_done(&mut h, "t-0001", 1);
    turn(&mut h, "t-0001", "turn two", 2);
    let claude_session = h.thread("t-0001").unwrap().native_session_id;
    handed_off(&mut h, "t-0001", "pi");
    turn(&mut h, "t-0001", "turn three", 3);
    let pi_session = h.thread("t-0001").unwrap().native_session_id;
    let rows = cps(&h);
    let at = |turn: u32| rows.iter().find(|c| c.kind == "turn" && c.turn == turn).unwrap().clone();

    // To turn one: not where claude's session ended, so a fresh session on the current provider,
    // briefed with the conversation; no packet.
    h.cmd(Command::Revert { slug: "demo".into(), tid: "t-0001".into(), id: at(1).id, what: RevertWhat::Chat });
    h.wait("the chat revert", 15.0, |h| h.thread("t-0001").is_some_and(|t| t.native_session_id != pi_session));
    let t = h.thread("t-0001").unwrap();
    assert!(t.provider == "pi" && !t.started && t.reseed && t.seed_packet.is_none() && t.native_session_id != claude_session);
    assert!(handoff_item(&h, "t-0001").is_none(), "the handoff event is after that point");

    // To turn two: exactly where claude's session ended. That session is that point in time, so
    // the thread is back on claude, resuming it, and the switch is recorded.
    h.cmd(Command::Revert { slug: "demo".into(), tid: "t-0001".into(), id: at(2).id, what: RevertWhat::Chat });
    h.wait("back on claude", 15.0, |h| h.thread("t-0001").is_some_and(|t| t.provider == "claude"));
    let t = h.thread("t-0001").unwrap();
    assert!(t.native_session_id == claude_session && t.started && !t.reseed && t.seed_packet.is_none());
    assert_eq!(t.provider_trail(), ["claude", "pi", "claude"]);
    turn(&mut h, "t-0001", "turn four", 4);
    let last = sessions(&h, "t-0001", "claude").pop().unwrap();
    assert_eq!((last["resume"].as_bool(), last["session_id"].as_str()), (Some(true), Some(claude_session.as_str())));
    assert!(!last["stdin"].to_string().contains("handoff_packet") && !last["stdin"].to_string().contains("conversation_so_far"));
}

#[test]
fn the_coordinator_can_only_suggest_a_handoff_as_a_card() {
    let rules = json!([
        coord("is it stuck", "t-0001 could continue on pi.", json!([{"type": "suggest_handoff", "thread": "t-0001", "reason": "parked on the usage limit; pi could continue it"}])),
        coord("bogus", "Hm.", json!([{"type": "suggest_handoff", "thread": "t-0099", "reason": "nope"}])),
        coord("again", "Again.", json!([{"type": "suggest_handoff", "thread": "t-0001"}])),
        pi_summary(),
        quiet_reports(),
    ]);
    let mut h = H::new("q1-suggest", rules);
    start(&h, "first request");
    turn_done(&mut h, "t-0001", 1);
    h.send("is it stuck?");
    h.wait("the card", 20.0, |h| h.conv().iter().any(|e| e.kind == "handoff_suggestion"));
    h.settle();
    let card = h.conv().into_iter().find(|e| e.kind == "handoff_suggestion").unwrap();
    assert_eq!((card.thread.as_deref(), card.status.as_str(), card.text.as_str()), (Some("t-0001"), "open", "parked on the usage limit; pi could continue it"));
    // Only a card: nothing ran, nothing switched.
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(summary_calls(&h).is_empty() && handoff_item(&h, "t-0001").is_none());
    assert_eq!(h.thread("t-0001").unwrap().provider, "claude");
    // The coordinator sees which provider each thread is on.
    assert!(h.coordinator_prompts().last().unwrap().contains("t-0001 | Fix tests | ") && h.coordinator_prompts().last().unwrap().contains(" | claude | "));
    // Dismissed by hand.
    h.cmd(Command::DismissCard { slug: "demo".into(), entry: card.n });
    h.wait("dismissed", 5.0, |h| h.conv().iter().any(|e| e.n == card.n && e.status == "dismissed"));
    // A suggestion for a thread that does not exist shows nothing.
    h.send("bogus");
    h.settle();
    assert_eq!(h.conv().iter().filter(|e| e.kind == "handoff_suggestion").count(), 1);
    // Accepting a card is the ordinary handoff, and the card is marked done.
    h.send("again");
    h.wait("a second card", 20.0, |h| h.conv().iter().filter(|e| e.kind == "handoff_suggestion").count() == 2);
    let second = h.conv().into_iter().filter(|e| e.kind == "handoff_suggestion").last().unwrap();
    assert_eq!(second.text, "pi could continue this thread.");
    handed_off(&mut h, "t-0001", "pi");
    h.wait("the card done", 5.0, |h| h.conv().iter().any(|e| e.n == second.n && e.status == "done"));
    assert!(h.coordinator_prompts().last().is_some());
}

// ---- Q2: fan-out compare ----------------------------------------------------------------------

use loom_core::fanout::Candidate;
use loom_core::model::FanoutGroup;

const FAN_PROMPT: &str = "Speed up the parser";

fn fan_out(h: &H, count: u8) {
    h.cmd(Command::FanOut { slug: "demo".into(), title: "Speed up".into(), prompt: FAN_PROMPT.into(), count, repo: None, entry: None });
}

fn groups(h: &H) -> Vec<FanoutGroup> {
    h.store.fanouts("demo")
}

/// A thread rule for one thread id.
fn member(tid: &str, script: Value) -> Value {
    json!({"when": {"role": "thread", "thread": tid}, "script": script})
}

/// A turn that keeps its worker slot until it is stopped.
fn hold() -> Value {
    json!([{"text": "holding"}, {"sleep_ms": 600000}])
}

/// Workers running right now, counted from every project's threads on disk.
fn running(h: &H) -> usize {
    h.store.list_projects().iter().map(|p| h.store.list_threads(&p.slug).iter().filter(|t| matches!(t.state, Working | Landing)).count()).sum()
}

fn compare(h: &mut H, gid: &str) -> Vec<Candidate> {
    h.drain();
    h.events.clear();
    h.cmd(Command::LoadCompare { slug: "demo".into(), group: gid.into() });
    let g = gid.to_owned();
    h.wait("the compare data", 10.0, move |h| h.events.iter().any(|e| matches!(e, UiEvent::Compare { group, .. } if *group == g)));
    h.events.iter().rev().find_map(|e| if let UiEvent::Compare { group, candidates, .. } = e { (group == gid).then(|| candidates.clone()) } else { None }).unwrap()
}

fn stop(h: &mut H, tid: &str) {
    h.cmd(Command::StopThread { slug: "demo".into(), tid: tid.into() });
    let t = tid.to_owned();
    h.wait(&format!("{tid} stopped"), 20.0, move |h| h.state(&t).is_some_and(|s| !matches!(s, Working | Queued)));
}

fn hold_thread(h: &mut H, title: &str) -> String {
    let n = h.threads().len();
    h.cmd(Command::StartThread { slug: "demo".into(), title: title.into(), prompt: format!("hold {title}"), repo: Some("demo".into()) });
    h.wait("the hold thread", 10.0, move |h| h.threads().len() > n);
    h.threads().last().unwrap().id.clone()
}

fn three_outcomes() -> Vec<Value> {
    vec![
        member("t-0003", json!([{"sleep_ms": 1500}, {"fs": {"write": "a.txt", "content": "one\n"}}, {"git_commit": "attempt one"}, {"report": {"status": "done", "summary": "Attempt one: wrote a.txt"}}])),
        member("t-0004", json!([{"sleep_ms": 1500}, {"fs": {"write": "b.txt", "content": "two\n"}}, {"fs": {"write": "b2.txt", "content": "two too\n"}}, {"git_commit": "attempt two"}, {"report": {"status": "done", "summary": "Attempt two: wrote b.txt and b2.txt"}}])),
        member("t-0005", json!([{"fs": {"write": "c.txt", "content": "three\n"}}, {"git_commit": "attempt three"}, {"fs": {"write": "README.md", "content": "hello\nedited, not committed\n"}}, {"fs": {"write": "notes/todo.txt", "content": "untracked work\n"}}, {"report": {"status": "done", "summary": "Attempt three: c.txt, plus uncommitted work"}}])),
    ]
}

fn wt(h: &H, tid: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(h.thread(tid).unwrap().cwd)
}

#[test]
fn a_fan_out_of_three_runs_distinct_attempts_from_one_pinned_commit_and_compares_them() {
    let mut rules = three_outcomes();
    rules.push(quiet_reports());
    rules.push(thread_rule("hold", hold()));
    let mut h = H::new("q2-three", json!(rules));
    let pinned = git(&h.repo, &["rev-parse", "main"]);
    // Two ordinary threads hold the two ordinary slots.
    let (a, b) = (hold_thread(&mut h, "A"), hold_thread(&mut h, "B"));
    h.wait("A and B working", 20.0, |h| running(h) == 2);
    fan_out(&h, 3);
    h.wait("the group", 10.0, |h| groups(h).first().is_some_and(|g| g.members.len() == 3));
    let g = groups(&h)[0].clone();
    assert_eq!((g.id.as_str(), g.status.as_str(), g.count, g.base.as_str(), g.base_oid.as_str()), ("f-001", "active", 3, "main", pinned.as_str()));
    assert_eq!(g.members, ["t-0003", "t-0004", "t-0005"]);
    // Two members take the extra slots; the third waits for a fourth-or-fewer slot.
    h.wait("four running", 20.0, |h| running(h) == 4 && h.state("t-0003") == Some(Working) && h.state("t-0004") == Some(Working));
    assert_eq!(h.state("t-0005"), Some(Queued));
    assert!(h.thread_calls("t-0005").is_empty());
    h.advance(30);
    // The base branch moves after the group was created: the waiting attempt must not see it.
    std::fs::write(h.repo.join("moved.txt"), "later\n").unwrap();
    git(&h.repo, &["add", "-A"]);
    git(&h.repo, &["commit", "-q", "-m", "main moved on"]);
    let moved = git(&h.repo, &["rev-parse", "main"]);
    stop(&mut h, &a);
    h.wait("all three reported", 40.0, |h| ["t-0003", "t-0004", "t-0005"].iter().all(|t| h.thread(t).is_some_and(|t| t.turns == 1 && t.state == ReadyForReview)));
    assert!(running(&h) <= 4);
    for tid in ["t-0003", "t-0004", "t-0005"] {
        let t = h.thread(tid).unwrap();
        assert_eq!((t.fanout.as_deref(), t.base_oid.as_deref(), t.origin.as_str(), t.kind.as_str()), (Some("f-001"), Some(pinned.as_str()), "fanout", "code"), "{tid}");
        assert!(t.title.starts_with("Speed up (") && t.title.ends_with(" of 3)"), "{}", t.title);
        // Each worktree is its own branch, forked from the pinned commit, not from where main is now.
        let w = wt(&h, tid);
        assert_eq!(git(&w, &["rev-parse", "HEAD~1"]), pinned, "{tid}");
        assert!(!w.join("moved.txt").exists() && git(&w, &["merge-base", "HEAD", &moved]) == pinned, "{tid} saw the later commit");
    }
    assert_eq!(h.thread("t-0005").unwrap().title, "Speed up (3 of 3)");
    // Distinct outcomes, each in its own worktree only.
    assert!(wt(&h, "t-0003").join("a.txt").exists() && !wt(&h, "t-0003").join("b.txt").exists());
    assert!(wt(&h, "t-0004").join("b2.txt").exists() && !wt(&h, "t-0004").join("c.txt").exists());
    assert_eq!(std::fs::read_to_string(wt(&h, "t-0005").join("notes/todo.txt")).unwrap(), "untracked work\n");
    // Nothing was written to the main checkout.
    assert_eq!(git(&h.repo, &["status", "--porcelain"]), "");
    assert!(!h.repo.join("a.txt").exists());
    // One fan-out card instead of three thread cards.
    assert_eq!(h.conv().iter().filter(|e| e.kind == "fanout_card").count(), 1);
    assert!(!h.conv().iter().any(|e| e.kind == "thread_card" && e.thread.as_deref() == Some("t-0003")));

    // The compare data is what each candidate actually did.
    let c = compare(&mut h, "f-001");
    assert_eq!(c.len(), 3);
    let usage = h.usage();
    let cost = |tid: &str| usage.iter().filter(|r| r.thread.as_deref() == Some(tid)).filter_map(|r| r.cost_usd).sum::<f64>();
    let want = [("t-0003", 1, vec!["a.txt"], "Attempt one: wrote a.txt", false), ("t-0004", 2, vec!["b.txt", "b2.txt"], "Attempt two: wrote b.txt and b2.txt", false), ("t-0005", 3, vec!["README.md", "c.txt", "notes/todo.txt"], "Attempt three: c.txt, plus uncommitted work", true)];
    for (i, (tid, adds, files, summary, dirty)) in want.iter().enumerate() {
        let x = &c[i];
        let t = h.thread(tid).unwrap();
        assert_eq!((x.tid.as_str(), x.index, x.additions, x.deletions), (*tid, i + 1, *adds, 0), "{x:?}");
        assert_eq!(x.files, *files, "{tid}");
        assert_eq!((x.summary.as_str(), x.state, x.dirty, x.ahead, x.archived), (*summary, ReadyForReview, *dirty, 1, false), "{tid}");
        assert_eq!(x.elapsed_secs, t.work_secs, "{tid}: elapsed is the time it spent in turns");
        assert!((x.cost_usd.unwrap() - cost(tid)).abs() < 1e-9 && x.cost_usd.unwrap() > 0.0, "{tid}: {:?}", x.cost_usd);
        assert_eq!(x.pick_block, None, "{tid}");
    }
    assert_eq!(c[0].elapsed_secs, 30, "attempt one was in its turn while 30 s passed");
    assert!(c[2].merge_note.as_deref().unwrap().contains("uncommitted"), "{:?}", c[2].merge_note);
    stop(&mut h, &b);
}

#[test]
fn the_ceiling_is_four_only_for_members_of_an_active_group_counted_at_every_step() {
    let rules = json!([quiet_reports(), thread_rule("hold", hold()), thread_rule(FAN_PROMPT, hold()), thread_rule("again", hold())]);
    let mut h = H::new("q2-ceiling", rules);
    let x = hold_thread(&mut h, "X");
    h.wait("X working", 20.0, |h| running(h) == 1);
    fan_out(&h, 3);
    h.wait("three members working", 20.0, |h| running(h) == 4);
    assert_eq!(["t-0002", "t-0003", "t-0004"].iter().filter(|t| h.state(t) == Some(Working)).count(), 3);
    // A non-member during the fan-out waits until fewer than two run.
    let y = hold_thread(&mut h, "Y");
    let quiet = |h: &mut H, n: usize, why: &str| {
        for _ in 0..25 {
            std::thread::sleep(std::time::Duration::from_millis(20));
            h.drain();
            assert_eq!(running(h), n, "{why}");
        }
    };
    quiet(&mut h, 4, "four running: Y waits");
    assert_eq!(h.state(&y), Some(Queued));
    stop(&mut h, "t-0002");
    quiet(&mut h, 3, "three running: Y still waits (it needs fewer than two)");
    assert_eq!(h.state(&y), Some(Queued));
    stop(&mut h, "t-0003");
    quiet(&mut h, 2, "two running: Y still waits");
    assert!(h.thread_calls(&y).is_empty());
    stop(&mut h, &x);
    h.wait("Y starts once fewer than two run", 20.0, |h| h.state(&y) == Some(Working));
    assert_eq!(running(&h), 2);
    // A member may take a third slot while its group is active.
    h.send_thread("t-0002", "again please");
    h.wait("the member running again", 20.0, |h| h.state("t-0002") == Some(Working));
    assert_eq!(running(&h), 3);
    stop(&mut h, "t-0002");
    // After the group ends the ceiling is 2 again, for its former members too.
    h.cmd(Command::CloseFanout { slug: "demo".into(), group: "f-001".into() });
    h.wait("closed", 5.0, |h| groups(h)[0].status == "closed");
    assert_eq!(running(&h), 2);
    h.send_thread("t-0003", "again please");
    quiet(&mut h, 2, "the group is closed: no third worker");
    assert_eq!(h.state("t-0003"), Some(Queued));
    stop(&mut h, &y);
    h.wait("the former member starts in a free ordinary slot", 20.0, |h| h.state("t-0003") == Some(Working));
    assert_eq!(running(&h), 2);
    // Closing keeps the attempts as ordinary threads, worktrees and all.
    assert!(wt(&h, "t-0002").exists() && !h.thread("t-0002").unwrap().archived);
    stop(&mut h, "t-0003");
    stop(&mut h, "t-0004");
}

#[test]
fn two_projects_cannot_stack_fan_out_exceptions_past_four() {
    let rules = json!([quiet_reports(), thread_rule(FAN_PROMPT, hold())]);
    let mut h = H::new("q2-two-projects", rules);
    let other = h.repo.parent().unwrap().join("other");
    init_repo(&other);
    h.cmd(Command::CreateProject { name: "Other".into(), goal: String::new(), repos: vec![other], files: vec![], explore: false });
    h.wait("the second project", 10.0, |h| h.store.load_project("other").is_ok());
    fan_out(&h, 3);
    h.wait("three running", 20.0, |h| running(h) == 3);
    h.cmd(Command::FanOut { slug: "other".into(), title: String::new(), prompt: FAN_PROMPT.into(), count: 3, repo: None, entry: None });
    h.wait("the other group", 10.0, |h| h.store.fanouts("other").first().is_some_and(|g| g.members.len() == 3));
    h.wait("four running", 20.0, |h| running(h) == 4);
    for _ in 0..25 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        h.drain();
        assert_eq!(running(&h), 4, "two active groups still share one ceiling of four");
    }
    let other_working = |h: &H| h.store.list_threads("other").iter().filter(|t| t.state == Working).count();
    assert_eq!(other_working(&h), 1);
    stop(&mut h, "t-0001");
    h.wait("one more in the other project", 20.0, |h| other_working(h) == 2);
    assert_eq!(running(&h), 4);
    // Close both groups, then stop whatever still runs.
    h.cmd(Command::CloseFanout { slug: "demo".into(), group: "f-001".into() });
    h.cmd(Command::CloseFanout { slug: "other".into(), group: "f-001".into() });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while running(&h) > 0 && std::time::Instant::now() < deadline {
        for p in ["demo", "other"] {
            for t in h.store.list_threads(p).into_iter().filter(|t| t.state == Working) {
                h.cmd(Command::StopThread { slug: p.into(), tid: t.id.clone() });
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    assert_eq!(running(&h), 0);
}

#[test]
fn a_fan_out_is_refused_in_words_outside_two_to_four_without_a_worktree_repository_and_while_one_runs() {
    let rules = json!([quiet_reports(), thread_rule(FAN_PROMPT, json!([{"report": {"status": "done", "summary": "ok"}}]))]);
    let mut h = H::new("q2-refuse", rules);
    for n in [0u8, 1, 5] {
        fan_out(&h, n);
        h.wait("the refusal", 5.0, move |h| h.toasts().iter().any(|t| t.starts_with("Not fanned out.") && t.contains(&format!("2 to 4 attempts; {n} was asked for"))));
    }
    // Worktrees off for the repository.
    let mut repos = h.project().repos;
    repos[0].use_worktree = false;
    h.cmd(Command::UpdateProject { slug: "demo".into(), patch: ProjectPatch { repos: Some(repos.clone()), ..Default::default() } });
    h.wait("worktrees off", 5.0, |h| !h.project().repos[0].use_worktree);
    fan_out(&h, 3);
    h.wait("the worktree refusal", 5.0, |h| h.toasts().iter().any(|t| t.contains("worktrees are off") && t.contains("needs a worktree of its own")));
    repos[0].use_worktree = true;
    h.cmd(Command::UpdateProject { slug: "demo".into(), patch: ProjectPatch { repos: Some(repos), ..Default::default() } });
    h.wait("worktrees on", 5.0, |h| h.project().repos[0].use_worktree);
    // A project with no repository.
    h.cmd(Command::CreateProject { name: "Notes".into(), goal: String::new(), repos: vec![], files: vec![], explore: false });
    h.wait("the notes project", 10.0, |h| h.store.load_project("notes").is_ok());
    h.cmd(Command::FanOut { slug: "notes".into(), title: String::new(), prompt: FAN_PROMPT.into(), count: 3, repo: None, entry: None });
    h.wait("the repository refusal", 5.0, |h| h.toasts().iter().any(|t| t.contains("needs a repository") && t.contains("this project has none")));
    assert!(groups(&h).is_empty() && h.store.fanouts("notes").is_empty() && h.threads().is_empty());
    // One active group per project.
    fan_out(&h, 2);
    h.wait("the group", 10.0, |h| groups(h).len() == 1 && groups(h)[0].members.len() == 2);
    fan_out(&h, 3);
    h.wait("the second refusal", 5.0, |h| h.toasts().iter().any(|t| t.contains("\"Speed up\" is still running as a fan-out") && t.contains("Pick its winner or close it first")));
    assert_eq!(groups(&h).len(), 1);
    h.wait("both done", 30.0, |h| h.threads().iter().all(|t| t.turns == 1));
    assert_eq!(h.threads().len(), 2);
}

/// Run the three distinct attempts to their reports (no ceiling games).
fn three_done(tag: &str) -> H {
    let mut rules = vec![
        thread_rule("after reopening", json!([{"fs": {"write": "d.txt", "content": "four\n"}}, {"report": {"status": "done", "summary": "Carried on after reopening"}}])),
        member("t-0001", json!([{"fs": {"write": "a.txt", "content": "one\n"}}, {"git_commit": "attempt one"}, {"report": {"status": "done", "summary": "Attempt one: wrote a.txt"}}])),
        member("t-0002", json!([{"fs": {"write": "b.txt", "content": "two\n"}}, {"git_commit": "attempt two"}, {"report": {"status": "done", "summary": "Attempt two: wrote b.txt"}}])),
        member("t-0003", json!([{"fs": {"write": "c.txt", "content": "three\n"}}, {"git_commit": "attempt three"}, {"fs": {"write": "README.md", "content": "hello\nedited, not committed\n"}}, {"fs": {"write": "notes/todo.txt", "content": "untracked work\n"}}, {"report": {"status": "done", "summary": "Attempt three: c.txt, plus uncommitted work"}}])),
    ];
    rules.push(quiet_reports());
    let mut h = H::new(tag, json!(rules));
    fan_out(&h, 3);
    h.wait("all three reported", 40.0, |h| groups(h).first().is_some_and(|g| g.members.len() == 3) && ["t-0001", "t-0002", "t-0003"].iter().all(|t| h.thread(t).is_some_and(|t| t.turns == 1 && t.state == ReadyForReview)));
    h
}

fn pick(h: &H, tid: &str) {
    h.cmd(Command::PickWinner { slug: "demo".into(), group: "f-001".into(), tid: tid.into() });
}

#[test]
fn picking_a_winner_merges_exactly_it_then_archives_the_others_losslessly_and_they_reopen() {
    let mut h = three_done("q2-pick");
    let dirty_wt = wt(&h, "t-0003");
    let before_status = git(&dirty_wt, &["status", "--porcelain"]);
    let before_readme = std::fs::read_to_string(dirty_wt.join("README.md")).unwrap();
    let transcript_before = h.transcript("t-0003").len();
    // A diff comment on the dirty candidate, which must survive its archive.
    h.cmd(Command::AddComment { slug: "demo".into(), tid: "t-0003".into(), path: "c.txt".into(), side: "new".into(), line: 1, end_line: 1, line_text: "three".into(), text: "Why three?".into() });
    h.wait("the comment", 5.0, |h| h.store.thread_dir("demo", "t-0003").join("comments.json").exists());
    let base_before = git(&h.repo, &["rev-parse", "main"]);

    pick(&h, "t-0002");
    h.wait("picked and archived", 20.0, |h| groups(h)[0].status == "picked" && groups(h)[0].notes.len() == 2 && h.conv().iter().any(|e| e.kind == "fanout_card" && e.status == "picked") && h.conv().iter().any(|e| e.text.starts_with("Picked attempt")));
    let g = groups(&h)[0].clone();
    assert_eq!(g.winner.as_deref(), Some("t-0002"));
    // Exactly the winner was merged, through the guarded merge (a --no-ff merge commit by Loom).
    assert!(h.repo.join("b.txt").exists() && !h.repo.join("a.txt").exists() && !h.repo.join("c.txt").exists() && !h.repo.join("notes").exists());
    assert_eq!(git(&h.repo, &["rev-parse", "HEAD^1"]), base_before);
    assert!(git(&h.repo, &["log", "-1", "--format=%s"]).contains("(Loom)"));
    assert_eq!(std::fs::read_to_string(h.repo.join("README.md")).unwrap(), "hello\n", "the dirty candidate's work did not leak");
    let w = h.thread("t-0002").unwrap();
    assert_eq!((w.state, w.reason.as_str(), w.archived), (Resolved, "Merged", false));
    assert!(wt(&h, "t-0002").exists(), "the winner keeps its worktree");

    for tid in ["t-0001", "t-0003"] {
        let t = h.thread(tid).unwrap();
        assert!(t.archived && t.state == Resolved && t.reason.starts_with("Archived"), "{tid}: {:?} {}", t.state, t.reason);
        assert!(!wt(&h, tid).exists(), "{tid}: worktree removed");
        let branch = t.branch.clone().unwrap();
        assert!(!git(&h.repo, &["branch", "--list", &branch]).is_empty(), "{tid}: branch kept");
        let rows: Vec<Checkpoint> = loom_core::store::read_jsonl(&h.store.thread_dir("demo", tid).join("checkpoints.jsonl"));
        let last = rows.last().unwrap();
        assert_eq!(last.kind, "archive");
        let refs = loom_core::checkpoint::list_refs(&h.repo, &loom_core::checkpoint::ref_prefix("demo", tid));
        for c in rows.iter().filter(|c| c.refname.is_some()) {
            assert!(refs.contains(c.refname.as_ref().unwrap()), "{tid}: checkpoint ref {:?} kept", c.refname);
        }
        assert!(g.notes[tid].starts_with("Worktree removed; branch"), "{}", g.notes[tid]);
    }
    assert!(h.transcript("t-0003").len() > transcript_before, "the transcript is kept (and says it was archived)");
    assert!(h.transcript("t-0003").last().unwrap().text.starts_with("Archived: another attempt"));
    assert!(h.conv().iter().any(|e| e.kind == "system" && e.text.starts_with("Picked attempt 2 of \"Speed up\"")));
    assert_eq!(h.conv().iter().find(|e| e.kind == "fanout_card").unwrap().status, "picked");

    // The archived candidate's diff and comments still open (from its last checkpoint).
    h.drain();
    h.events.clear();
    h.cmd(Command::LoadReview { slug: "demo".into(), tid: "t-0003".into() });
    h.wait("the archived review", 10.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::Review { tid, diff, blocker, .. } if tid == "t-0003" && diff.contains("notes/todo.txt") && diff.contains("c.txt") && blocker.as_deref().is_some_and(|b| b.contains("archived")))));
    h.wait("the event the UI is sent", 5.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::Comments { tid, items, .. } if tid == "t-0003" && items.len() == 1)));
    let c = compare(&mut h, "f-001");
    assert!(c[2].archived && c[2].from_checkpoint && c[2].files == ["README.md", "c.txt", "notes/todo.txt"], "{:?}", c[2]);
    assert!(c[1].winner && c.iter().all(|x| x.pick_block.is_some()));

    // An archived candidate refuses messages, in words, and sends nothing.
    let calls = h.thread_calls("t-0003").len();
    h.send_thread("t-0003", "after reopening, carry on");
    h.wait("the refusal", 5.0, |h| h.toasts().iter().any(|t| t.contains("This candidate was archived") && t.contains("Reopen it")));
    assert!(!h.transcript("t-0003").iter().any(|i| i.text == "after reopening, carry on"));
    // Nor can it be merged.
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0003".into() });
    h.wait("no merge", 5.0, |h| h.toasts().iter().any(|t| t.contains("Reopen it before merging")));

    // Reopen: the worktree comes back with exactly the files it had, uncommitted and untracked too.
    h.cmd(Command::ReopenThread { slug: "demo".into(), tid: "t-0003".into() });
    h.wait("reopened", 10.0, |h| h.thread("t-0003").is_some_and(|t| !t.archived && t.state == Idle));
    assert_eq!(git(&dirty_wt, &["status", "--porcelain"]), before_status);
    assert_eq!(std::fs::read_to_string(dirty_wt.join("README.md")).unwrap(), before_readme);
    assert_eq!(std::fs::read_to_string(dirty_wt.join("notes/todo.txt")).unwrap(), "untracked work\n");
    assert_eq!(std::fs::read_to_string(dirty_wt.join("c.txt")).unwrap(), "three\n");
    assert!(h.transcript("t-0003").last().unwrap().text.contains("uncommitted and untracked ones included"));
    // It is an ordinary thread again: messages run.
    turn(&mut h, "t-0003", "after reopening, carry on", 2);
    assert!(h.thread_calls("t-0003").len() > calls);
    assert_eq!(h.thread("t-0003").unwrap().last_report, "Carried on after reopening");
    assert!(dirty_wt.join("d.txt").exists());
}

#[test]
fn a_refused_blocked_or_conflicting_pick_archives_nothing_and_says_why() {
    let rules = json!([
        member("t-0001", json!([{"fs": {"write": "a.txt", "content": "one\n"}}, {"git_commit": "attempt one"}, {"fs": {"write": "scratch.txt", "content": "uncommitted\n"}}, {"report": {"status": "done", "summary": "One, with uncommitted work"}}])),
        member("t-0002", json!([{"fs": {"write": "README.md", "content": "hello from attempt two\n"}}, {"git_commit": "attempt two"}, {"report": {"status": "done", "summary": "Two rewrote the README"}}])),
        quiet_reports(),
    ]);
    let mut h = H::new("q2-blocked", rules);
    fan_out(&h, 2);
    h.wait("both reported", 30.0, |h| ["t-0001", "t-0002"].iter().all(|t| h.thread(t).is_some_and(|t| t.turns == 1 && t.state == ReadyForReview)));
    let unchanged = |h: &H| groups(h)[0].status == "active" && groups(h)[0].winner.is_none() && h.threads().iter().all(|t| !t.archived) && wt(h, "t-0001").exists() && wt(h, "t-0002").exists();
    let main0 = git(&h.repo, &["rev-parse", "main"]);

    // 1. The guarded merge refuses before starting (the winner has uncommitted changes).
    pick(&h, "t-0001");
    h.wait("refused", 5.0, |h| h.toasts().iter().any(|t| t.contains("uncommitted changes; ask it to commit first")) && h.toasts().iter().any(|t| t.contains("nothing was archived")));
    assert!(unchanged(&h));
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), main0);

    // 2. Blocked: the main checkout has uncommitted changes.
    std::fs::write(h.repo.join("README.md"), "my own edit\n").unwrap();
    h.drain();
    h.events.clear();
    pick(&h, "t-0002");
    h.wait("blocked", 10.0, |h| h.toasts().iter().any(|t| t.starts_with("Merge not started") && t.contains("uncommitted changes")) && h.toasts().iter().any(|t| t.contains("was not merged, so nothing was archived")));
    h.wait("back to review", 5.0, |h| h.state("t-0002") == Some(ReadyForReview));
    assert!(unchanged(&h));
    assert_eq!(std::fs::read_to_string(h.repo.join("README.md")).unwrap(), "my own edit\n", "the user's checkout is untouched");
    git(&h.repo, &["checkout", "--", "README.md"]);

    // 3. Conflict: main changed the same lines since the fan-out started.
    std::fs::write(h.repo.join("README.md"), "hello from main\n").unwrap();
    git(&h.repo, &["commit", "-qam", "main edits README"]);
    let main1 = git(&h.repo, &["rev-parse", "main"]);
    h.drain();
    h.events.clear();
    pick(&h, "t-0002");
    h.wait("the conflict", 15.0, |h| h.toasts().iter().any(|t| t.contains("was not merged, so nothing was archived")));
    h.wait("conflict state", 5.0, |h| h.thread("t-0002").is_some_and(|t| t.reason.starts_with("Merge conflict")));
    assert!(h.transcript("t-0002").iter().any(|i| i.text.contains("hit conflicts in README.md and was aborted")));
    assert!(unchanged(&h));
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), main1, "the merge was aborted");
    assert_eq!(git(&h.repo, &["status", "--porcelain"]), "");
}

/// Integration of Q2 with Q4: "Pick as winner" is a merge, so the todo guard holds it too.
#[test]
fn an_unchecked_blocking_todo_refuses_a_pick_names_the_todo_and_archives_nothing() {
    let mut h = three_done("q2q4-pick-guard");
    let main0 = git(&h.repo, &["rev-parse", "main"]);
    h.cmd(Command::AddTodo { slug: "demo".into(), text: "Run the migration on staging first".into(), blocks_merge: true });
    h.wait("the todo", 5.0, |h| h.store.todos("demo").len() == 1);
    // The compare card says so before anything is pressed.
    let note = compare(&mut h, "f-001").into_iter().find(|c| c.tid == "t-0001").and_then(|c| c.merge_note).unwrap_or_default();
    assert!(note.starts_with("A pick would be refused: 1 blocking todo is unchecked: \"Run the migration on staging first\""), "{note}");

    pick(&h, "t-0001");
    h.wait("the refusal naming the todo", 5.0, |h| h.toasts().iter().any(|t| t.starts_with("Merge refused: 1 blocking todo is unchecked: \"Run the migration on staging first\"")) && h.toasts().iter().any(|t| t.contains("was not merged, so nothing was archived")));
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), main0, "the base branch is untouched");
    let g = groups(&h)[0].clone();
    assert!(g.status == "active" && g.winner.is_none());
    assert!(h.threads().iter().all(|t| !t.archived) && ["t-0001", "t-0002", "t-0003"].iter().all(|t| wt(&h, t).exists()), "nothing was archived");
    assert_eq!(h.state("t-0001"), Some(ReadyForReview));

    // Checking the blocker off lets the same pick through, and only then are the others archived.
    let id = h.store.todos("demo")[0].id;
    h.cmd(Command::UpdateTodo { slug: "demo".into(), id, patch: loom_core::todos::TodoPatch { done: Some(true), ..Default::default() } });
    h.wait("checked off", 5.0, |h| h.store.todos("demo")[0].done);
    pick(&h, "t-0001");
    h.wait("picked and the others archived", 30.0, |h| groups(h)[0].status == "picked" && h.thread("t-0002").is_some_and(|t| t.archived) && h.thread("t-0003").is_some_and(|t| t.archived));
    assert_eq!(groups(&h)[0].winner.as_deref(), Some("t-0001"));
    assert!(h.repo.join("a.txt").exists(), "the winner's work is on the base branch");
}

#[test]
fn a_quit_mid_fan_out_and_between_merge_and_archive_leaves_a_consistent_group() {
    let rules = json!([
        thread_rule("finish", json!([{"report": {"status": "done", "summary": "finished"}}])),
        member("t-0001", json!([{"fs": {"write": "a.txt", "content": "one\n"}}, {"git_commit": "attempt one"}, {"sleep_ms": 600000}])),
        member("t-0002", json!([{"fs": {"write": "b.txt", "content": "two\n"}}, {"git_commit": "attempt two"}, {"sleep_ms": 600000}])),
        member("t-0003", json!([{"fs": {"write": "c.txt", "content": "three\n"}}, {"fs": {"write": "u.txt", "content": "untracked\n"}}, {"sleep_ms": 600000}])),
        quiet_reports(),
    ]);
    let mut h = H::new("q2-quit", rules);
    fan_out(&h, 3);
    h.wait("three working", 20.0, |h| running(h) == 3);
    h.wait("the files written", 10.0, |h| wt(h, "t-0003").join("u.txt").exists() && wt(h, "t-0002").join("b.txt").exists());
    // Quit while all three work.
    h.restart();
    h.wait("after restart", 10.0, |h| h.thread("t-0001").is_some_and(|t| t.state == Stopped));
    let g = groups(&h)[0].clone();
    assert_eq!((g.status.as_str(), g.members.len()), ("active", 3), "the group is still whole and active");
    for tid in ["t-0001", "t-0002", "t-0003"] {
        let t = h.thread(tid).unwrap();
        assert_eq!((t.state, t.fanout.as_deref(), t.archived), (Stopped, Some("f-001"), false), "{tid}");
        assert!(t.reason.contains("Interrupted when Loom quit"));
    }
    // Still a fan-out after the restart: all three may run again at once (the exception holds).
    for tid in ["t-0001", "t-0002", "t-0003"] {
        h.send_thread(tid, "finish up");
    }
    h.wait("all finished", 30.0, |h| ["t-0001", "t-0002", "t-0003"].iter().all(|t| h.thread(t).is_some_and(|t| t.last_report == "finished")));

    // Between merge and archive: the winner is merged, then Loom stops before archiving.
    h.hub.shutdown();
    let branch = h.thread("t-0002").unwrap().branch.unwrap();
    git(&h.repo, &["-c", "user.name=T", "-c", "user.email=t@t", "merge", "--no-ff", "-q", "-m", "merged", &branch]);
    let u_before = std::fs::read_to_string(wt(&h, "t-0003").join("u.txt")).unwrap();
    h.restart();
    h.wait("the pick finished at launch", 15.0, |h| groups(h)[0].status == "picked" && groups(h)[0].notes.len() == 2 && h.conv().iter().any(|e| e.text.contains("found merged when Loom started again")));
    let g = groups(&h)[0].clone();
    assert_eq!(g.winner.as_deref(), Some("t-0002"));
    assert!(h.thread("t-0001").unwrap().archived && h.thread("t-0003").unwrap().archived && !h.thread("t-0002").unwrap().archived);
    assert!(!wt(&h, "t-0001").exists() && !wt(&h, "t-0003").exists());
    assert!(h.conv().iter().any(|e| e.text.contains("found merged when Loom started again")));
    assert_eq!(h.state("t-0002"), Some(Resolved));

    // A reopened loser stays an ordinary thread, with exactly its files, across later launches.
    h.cmd(Command::ReopenThread { slug: "demo".into(), tid: "t-0003".into() });
    h.wait("reopened", 10.0, |h| h.thread("t-0003").is_some_and(|t| !t.archived));
    assert_eq!(std::fs::read_to_string(wt(&h, "t-0003").join("u.txt")).unwrap(), u_before);

    // A crash after a pick was recorded but before its archive ran: a second fan-out, picked on
    // disk only. The next launch archives its loser, and leaves the reopened thread alone.
    fan_out(&h, 2);
    h.wait("the second group done", 30.0, |h| groups(h).len() == 2 && groups(h)[1].members.len() == 2 && groups(h)[1].members.iter().all(|m| h.thread(m).is_some_and(|t| t.turns == 1 && t.state != Working)));
    let (w2, l2) = (groups(&h)[1].members[0].clone(), groups(&h)[1].members[1].clone());
    h.hub.shutdown();
    let mut on_disk = h.store.fanouts("demo");
    on_disk[1].status = "picked".into();
    on_disk[1].winner = Some(w2.clone());
    loom_core::store::write_json(&h.store.project_dir("demo").join("fanouts.json"), &on_disk).unwrap();
    assert!(wt(&h, &l2).exists());
    h.restart();
    h.wait("archived at launch", 15.0, |h| h.thread(&l2).is_some_and(|t| t.archived) && groups(h)[1].notes.contains_key(&l2));
    assert!(!wt(&h, &l2).exists() && wt(&h, &w2).exists());
    assert!(groups(&h)[1].notes[&l2].starts_with("Worktree removed"));
    assert!(!h.thread("t-0003").unwrap().archived && wt(&h, "t-0003").join("u.txt").exists(), "the reopened thread was not archived again");
}

#[test]
fn the_coordinator_can_only_suggest_a_fan_out_as_a_card() {
    let rules = json!([
        coord("two ways", "Worth trying a few ways.", json!([{"type": "suggest_fanout", "title": "Faster parser", "prompt": FAN_PROMPT, "repo": "demo", "count": 3}])),
        coord("lots", "Many.", json!([{"type": "suggest_fanout", "title": "Many", "prompt": "Try many", "count": 9}])),
        coord("bogus", "Hm.", json!([{"type": "suggest_fanout", "title": "Nope", "prompt": "x", "repo": "nope"}])),
        thread_rule(FAN_PROMPT, json!([{"report": {"status": "done", "summary": "ok"}}])),
        quiet_reports(),
    ]);
    let mut h = H::new("q2-suggest", rules);
    h.send("this could go two ways");
    h.wait("the card", 20.0, |h| h.conv().iter().any(|e| e.kind == "fanout_suggestion"));
    h.settle();
    let card = h.conv().into_iter().find(|e| e.kind == "fanout_suggestion").unwrap();
    assert_eq!(card.status, "open");
    assert_eq!((card.items[0].title.as_str(), card.items[0].prompt.as_str(), card.items[0].repo.as_deref(), card.items[0].count), ("Faster parser", FAN_PROMPT, Some("demo"), Some(3)));
    // Only a card: no group, no thread, nothing sent to a worker.
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(groups(&h).is_empty() && h.threads().is_empty() && h.calls().iter().all(|c| c["role"] != "thread"));
    h.send("try lots");
    h.wait("a clamped card", 20.0, |h| h.conv().iter().filter(|e| e.kind == "fanout_suggestion").count() == 2);
    assert_eq!(h.conv().iter().filter(|e| e.kind == "fanout_suggestion").last().unwrap().items[0].count, Some(4), "a count outside 2..4 is brought into range");
    h.send("bogus");
    h.settle();
    assert_eq!(h.conv().iter().filter(|e| e.kind == "fanout_suggestion").count(), 2, "an unknown repository shows no card");
    // Starting it is the ordinary FanOut, and the card says it started.
    h.cmd(Command::FanOut { slug: "demo".into(), title: card.items[0].title.clone(), prompt: card.items[0].prompt.clone(), count: 3, repo: card.items[0].repo.clone(), entry: Some(card.n) });
    h.wait("started", 10.0, |h| h.conv().iter().any(|e| e.n == card.n && e.status == "started") && groups(h).len() == 1);
    assert_eq!(groups(&h)[0].title, "Faster parser");
    let second = h.conv().into_iter().filter(|e| e.kind == "fanout_suggestion").last().unwrap();
    h.cmd(Command::DismissCard { slug: "demo".into(), entry: second.n });
    h.wait("dismissed", 5.0, |h| h.conv().iter().any(|e| e.n == second.n && e.status == "dismissed"));
    h.wait("done", 30.0, |h| h.threads().len() == 3 && h.threads().iter().all(|t| t.turns == 1));
}
