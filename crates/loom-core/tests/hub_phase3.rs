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
    assert!(item.text.contains("# Handoff packet: Fix tests"));
    assert!(h.events.iter().any(|e| matches!(e, UiEvent::ThreadNote { tid, text, .. } if tid == "t-0001" && text == "handed off from claude to pi")));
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
    h.wait("stopped", 20.0, |h| h.state("t-0001") == Some(Idle));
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
    items.push(TranscriptItem { n, ts: 0, kind: "handoff".into(), text: String::new(), tool: "pi".into(), id: "claude".into(), status: "preparing".into(), detail: String::new() });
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
