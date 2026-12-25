//! L2 lifecycle: permissions, stop, crash recovery, pause, limits, merge, resolve, memory,
//! library, schedules. Everything here runs the real adapter against `fakeagent`.

mod common;
use common::*;
use loom_core::hub::{BtwOp, Command, ImproveOp, MemoryOp, PermChoice, ProjectEdit, UiEvent};
use loom_core::model::StateKind::*;
use loom_core::model::*;
use serde_json::json;

fn perm_rules() -> serde_json::Value {
    json!([
        coord("needs permission", "Started.", json!([start("Risky", "job with permission")])),
        quiet_reports(),
        thread_rule("job with permission", json!([
            {"tool": "bash", "input": {"command": "touch fix.txt", "description": "Create fix.txt"}, "ask_permission": true, "result": "ok"},
            {"fs": {"write": "fix.txt", "content": "ok\n"}},
            {"git_commit": "fix"},
            {"report": {"status": "done", "summary": "Done after permission"}}
        ])),
        thread_rule("again", json!([
            {"tool": "bash", "input": {"command": "ls"}, "ask_permission": true, "result": "ok"},
            {"report": {"status": "done", "summary": "Second run"}}
        ])),
    ])
}

fn open_request(h: &H, tid: &str) -> Option<String> {
    h.transcript(tid).into_iter().find(|i| i.kind() == "permission" && i.status() == "open").map(|i| i.id())
}

#[test]
fn a_permission_prompt_parks_the_thread_until_the_user_answers() {
    let mut h = H::new("perm", perm_rules());
    h.send("this needs permission");
    h.wait("waiting on you", 20.0, |h| h.state("t-0001") == Some(WaitingOnYou) && open_request(h, "t-0001").is_some());
    let t = h.thread("t-0001").unwrap();
    assert!(t.reason().to_lowercase().contains("bash"), "{}", t.reason());
    assert!(!std::path::Path::new(&t.cwd).join("fix.txt").exists(), "nothing ran before the answer");
    let req = open_request(&h, "t-0001").unwrap();
    h.cmd(Command::AnswerPermission { slug: "demo".into(), tid: "t-0001".into(), req: req.clone(), choice: PermChoice::AllowOnce });
    h.wait("done", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let item = h.transcript("t-0001").into_iter().find(|i| i.id() == req).unwrap();
    assert_eq!(item.status(), "allowed");
    assert!(item.detail().contains("touch fix.txt"));
    // Answering twice is refused, not double-sent.
    h.cmd(Command::AnswerPermission { slug: "demo".into(), tid: "t-0001".into(), req, choice: PermChoice::Deny(None) });
    h.wait("refusal toast", 5.0, |h| h.toasts().iter().any(|t| t.contains("already answered") || t.contains("no longer open")));
}

#[test]
fn a_denied_permission_lets_the_turn_continue_and_is_recorded() {
    let mut h = H::new("deny", perm_rules());
    h.send("this needs permission");
    h.wait("waiting", 20.0, |h| open_request(h, "t-0001").is_some());
    let req = open_request(&h, "t-0001").unwrap();
    h.cmd(Command::AnswerPermission { slug: "demo".into(), tid: "t-0001".into(), req: req.clone(), choice: PermChoice::Deny(None) });
    h.wait("turn finished", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1));
    assert_eq!(h.transcript("t-0001").into_iter().find(|i| i.id() == req).unwrap().status(), "denied");
    // On pi a denied call never ran, so it shows no tool row; the worker is told it was denied.
    assert!(!h.transcript("t-0001").iter().any(|i| i.kind() == "tool" && i.tool() == "bash"), "the denied tool never shows as run");
    let gates = h.thread_gates("t-0001");
    assert_eq!(gates.len(), 1);
    assert_eq!(gates[0]["allow"], false, "{gates:?}");
    assert_eq!(h.thread("t-0001").unwrap().last_report, "Done after permission", "the turn went on after the denial");
}

#[test]
fn a_denied_permission_with_feedback_sends_the_note_to_the_worker_and_records_it() {
    let mut h = H::new("deny-note", perm_rules());
    h.send("this needs permission");
    h.wait("waiting", 20.0, |h| open_request(h, "t-0001").is_some());
    let req = open_request(&h, "t-0001").unwrap();
    h.cmd(Command::AnswerPermission {
        slug: "demo".into(),
        tid: "t-0001".into(),
        req: req.clone(),
        choice: PermChoice::Deny(Some("  Use pnpm instead of npm.  ".into())),
    });
    h.wait("turn finished", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1));
    let item = h.transcript("t-0001").into_iter().find(|i| i.id() == req).unwrap();
    assert_eq!(item.status(), "denied");
    assert_eq!(item.text(), "Use pnpm instead of npm.");
    let gates = h.thread_gates("t-0001");
    assert_eq!(gates.len(), 1);
    assert_eq!(gates[0]["allow"], false, "{gates:?}");
    let reason = gates[0]["reason"].as_str().unwrap_or("");
    assert!(reason.contains("Use pnpm instead of npm."), "deny feedback reaches pi: {gates:?}");
}

#[test]
fn allow_for_this_thread_survives_a_process_respawn() {
    // Provider session rules die with the process; the hub remembers the choice.
    let mut h = H::with_config("allowsession", perm_rules(), |c| c.idle_grace_secs = 0);
    h.send("this needs permission");
    h.wait("waiting", 20.0, |h| open_request(h, "t-0001").is_some());
    let req = open_request(&h, "t-0001").unwrap();
    h.cmd(Command::AnswerPermission { slug: "demo".into(), tid: "t-0001".into(), req, choice: PermChoice::AllowSession });
    h.wait("first turn done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1));
    assert_eq!(h.thread("t-0001").unwrap().allowed_tools, vec!["bash"]);
    h.wait("process closed", 10.0, |h| h.thread_calls("t-0001").len() == 1);
    std::thread::sleep(std::time::Duration::from_millis(300));
    h.send_thread("t-0001", "again please");
    h.wait("second turn done without asking", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2));
    assert_eq!(h.thread_calls("t-0001").len(), 2, "a new process handled the second turn");
    assert!(open_request(&h, "t-0001").is_none());
    let perms: Vec<String> = h.transcript("t-0001").into_iter().filter(|i| i.kind() == "permission").map(|i| i.status()).collect();
    assert_eq!(perms, ["allowed_session", "allowed_session"], "the second prompt was answered by the remembered choice");
}

#[test]
fn stop_interrupts_the_turn_and_the_thread_resumes_the_same_session() {
    let rules = json!([coord("slow", "Started.", json!([start("Slow job", "slow work")])), quiet_reports(), thread_rule("slow work", json!([{"text": "tick ", "repeat": 800, "delay_ms": 10}])), thread_rule("carry on", work_script("c.txt", "Carried on"))]);
    let mut h = H::new("stop", rules);
    h.send("start the slow thing");
    h.wait("working", 20.0, |h| h.state("t-0001") == Some(Working) && h.thread("t-0001").unwrap().started);
    let t0 = std::time::Instant::now();
    h.cmd(Command::StopThread { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("stopped after stop", 10.0, |h| h.state("t-0001") == Some(Stopped));
    assert!(t0.elapsed().as_secs_f64() < 5.0, "interrupt took {:?}", t0.elapsed());
    assert_eq!(h.thread("t-0001").unwrap().reason(), "Stopped by you");
    h.send_thread("t-0001", "carry on");
    h.wait("resumed and finished", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let sid = h.thread("t-0001").unwrap().native_session_id;
    assert!(h.thread_calls("t-0001").iter().all(|c| c["session_id"] == sid.as_str()), "same native session throughout");
}

#[test]
fn stop_kills_a_pi_worker_hung_in_a_tool_call_that_ignores_abort() {
    let hung = json!({"when": {"role": "thread", "contains": "hang in a tool"}, "hang": true, "ignore_abort": true});
    let rules = json!([coord("hung", "Started.", json!([start("Hung job", "hang in a tool")])), quiet_reports(), hung, thread_rule("carry on", work_script("c.txt", "Carried on"))]);
    let mut h = H::new("stop-hung", rules);
    let pi = AgentChoice { provider: "pi".into(), model: "haiku".into(), effort: "low".into() };
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Threads(pi) });
    h.wait("pi threads", 5.0, |h| h.eff().threads.provider == "pi");
    h.send("start the hung thing");
    h.wait("working in the tool", 20.0, |h| h.state("t-0001") == Some(Working) && h.thread("t-0001").unwrap().started && h.thread_calls("t-0001").len() == 1);
    std::thread::sleep(std::time::Duration::from_millis(300));
    h.cmd(Command::StopThread { slug: "demo".into(), tid: "t-0001".into() });
    // The abort is ignored, so only the grace-period kill can end the turn.
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(h.state("t-0001"), Some(Working), "still waiting on the abort inside the grace");
    h.wait("stopped after the grace", 15.0, |h| h.state("t-0001") == Some(Stopped));
    assert_eq!(h.thread("t-0001").unwrap().reason(), "Stopped by you");
    assert!(h.transcript("t-0001").iter().any(|i| i.kind() == "system" && i.text().contains("ended its process")));
    // The slot is free and the thread resumes in a new process.
    h.send_thread("t-0001", "carry on");
    h.wait("resumed and finished", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    assert_eq!(h.thread_calls("t-0001").len(), 2, "a new process took the next turn");
}

#[test]
fn a_second_stop_kills_a_hung_worker_at_once() {
    let hung = json!({"when": {"role": "thread", "contains": "hang in a tool"}, "hang": true, "ignore_abort": true});
    let rules = json!([coord("hung", "Started.", json!([start("Hung job", "hang in a tool")])), quiet_reports(), hung]);
    let mut h = H::new("stop-twice", rules);
    let pi = AgentChoice { provider: "pi".into(), model: "haiku".into(), effort: "low".into() };
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Threads(pi) });
    h.wait("pi threads", 5.0, |h| h.eff().threads.provider == "pi");
    h.send("start the hung thing");
    h.wait("working", 20.0, |h| h.state("t-0001") == Some(Working) && h.thread("t-0001").unwrap().started && h.thread_calls("t-0001").len() == 1);
    std::thread::sleep(std::time::Duration::from_millis(300));
    let t0 = std::time::Instant::now();
    h.cmd(Command::StopThread { slug: "demo".into(), tid: "t-0001".into() });
    h.cmd(Command::StopThread { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("stopped", 5.0, |h| h.state("t-0001") == Some(Stopped));
    assert!(t0.elapsed() < std::time::Duration::from_secs(3), "the second Stop did not wait out the grace ({:?})", t0.elapsed());
}

#[test]
fn a_worker_crash_mid_turn_fails_the_thread_with_the_error() {
    let rules = json!([coord("crash", "Started.", json!([start("Crashy", "crash now")])), quiet_reports(), thread_rule("crash now", json!([{"text": "about to die"}, {"exit": 3}])), thread_rule("recover", work_script("r.txt", "Recovered"))]);
    let mut h = H::new("crash", rules);
    h.send("please crash");
    h.wait("failed state", 20.0, |h| h.state("t-0001") == Some(Failed));
    h.wait("a failure notifies", 5.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::Notify { kind: NotifyKind::ThreadError, .. })));
    assert!(h.thread("t-0001").unwrap().reason().starts_with("Error:") || h.thread("t-0001").unwrap().reason() == "The worker process disappeared", "{}", h.dump());
    // Under load the liveness check can see the dead process before its exit event: it says
    // "disappeared" instead of the exit error. Both fail the thread and free its slot.
    assert!(h.transcript("t-0001").iter().any(|i| i.kind() == "system" && (i.text().contains("failed") || i.text().contains("disappeared"))));
    // The slot is free again and the thread is recoverable with a message.
    h.send_thread("t-0001", "recover please");
    h.wait("recovered", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
}

#[test]
fn quitting_mid_turn_leaves_the_thread_stopped_and_nothing_is_replayed() {
    let rules = json!([coord("slow", "Started.", json!([start("Slow job", "slow work")])), quiet_reports(), thread_rule("slow work", json!([{"text": "tick ", "repeat": 3000, "delay_ms": 10}])), thread_rule("continue", work_script("c.txt", "Continued"))]);
    let mut h = H::new("quit", rules);
    h.send("start the slow thing");
    h.wait("working", 20.0, |h| h.state("t-0001") == Some(Working) && h.thread("t-0001").unwrap().started);
    let pid = h.thread_calls("t-0001")[0]["pid"].as_i64().unwrap() as i32;
    h.restart();
    h.wait("stopped after restart", 10.0, |h| h.state("t-0001") == Some(Stopped));
    assert!(h.thread("t-0001").unwrap().reason().contains("Loom quit"));
    // The worker process is really gone (no orphan keeps editing).
    // SAFETY: signal 0 only checks that the process exists.
    h.wait("worker process gone", 10.0, |_| unsafe { libc::kill(pid, 0) } != 0);
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(h.thread_calls("t-0001").len(), 1, "nothing was re-sent automatically");
    assert!(h.transcript("t-0001").iter().any(|i| i.kind() == "system" && i.text().contains("Nothing was re-sent")));
    // The user continues it; the session resumes.
    h.send_thread("t-0001", "continue please");
    h.wait("continued", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let last = h.thread_calls("t-0001").pop().unwrap();
    assert_eq!(last["resume"], true);
}

#[test]
fn an_unconfirmed_dispatch_is_reported_after_a_crash_and_never_retried() {
    let mut h = H::new("uncertain", json!([coord("hello", "hi", json!([]))]));
    h.hub.shutdown();
    // Simulate a crash between "intent" and "done" for an action, and a turn left running.
    std::fs::write(h.home.join("projects/demo/dispatch.jsonl"), "{\"key\":\"m-1/0/0\",\"action\":\"start_thread\",\"state\":\"intent\",\"detail\":\"\",\"ts\":1}\n").unwrap();
    std::fs::create_dir_all(h.home.join("projects/demo/coordinator/turns")).unwrap();
    std::fs::write(h.home.join("projects/demo/coordinator/turns/00001.json"), "{\"n\":1,\"state\":\"running\"}").unwrap();
    h.restart();
    h.wait("recovery note", 10.0, |h| h.conv_has("system", "not re-sent"));
    assert!(h.conv_has("system", "start_thread (m-1/0/0)"));
    assert!(h.threads().is_empty() && h.calls().is_empty(), "nothing was replayed");
    // A second restart does not repeat the note.
    h.restart();
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(h.conv().iter().filter(|e| e.kind() == "system").count(), 1);
}

#[test]
fn pause_stops_everything_and_refuses_messages_until_resumed() {
    let rules = json!([coord("slow", "Started.", json!([start("Slow job", "slow work")])), coord("hello", "hi", json!([])), quiet_reports(), thread_rule("slow work", json!([{"text": "tick ", "repeat": 3000, "delay_ms": 10}]))]);
    let mut h = H::new("pause", rules);
    h.send("start the slow thing");
    h.wait("working", 20.0, |h| h.state("t-0001") == Some(Working) && h.thread("t-0001").unwrap().started);
    let pid = h.thread_calls("t-0001")[0]["pid"].as_i64().unwrap() as i32;
    h.cmd(Command::Pause { slug: "demo".into() });
    h.wait("paused", 10.0, |h| h.project().status == ProjectStatus::Paused && h.state("t-0001") == Some(Stopped));
    // SAFETY: signal 0 only checks that the process exists.
    h.wait("worker killed", 10.0, |_| unsafe { libc::kill(pid, 0) } != 0);
    let n = h.conv().len();
    h.send("hello while paused");
    h.send_thread("t-0001", "hello thread");
    h.wait("refusal", 5.0, |h| h.toasts().iter().filter(|t| t.contains("paused")).count() >= 2);
    assert_eq!(h.conv().len(), n, "a paused project accepts no messages");
    h.cmd(Command::Resume { slug: "demo".into() });
    h.wait("active", 5.0, |h| h.project().status == ProjectStatus::Active);
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(h.state("t-0001"), Some(Stopped), "resume does not replay the interrupted turn");
    h.send("hello again");
    h.wait("coordinator works again", 10.0, |h| h.conv_has("coordinator", "hi"));
}

#[test]
fn a_usage_limit_waits_and_continues_at_the_reported_reset() {
    let rules = json!([
        coord("limited", "Started.", json!([start("Limited", "hit the limit")])),
        quiet_reports(),
        thread_rule("hit the limit", json!([{"text": "working"}, {"rate_limit": {"status": "rejected", "resets_in_secs": 3600}}])),
        thread_rule("limit has reset", work_script("l.txt", "Finished after the limit")),
    ]);
    let mut h = H::new("limit", rules);
    // The fake CLI reports its reset in real time, so this test's clock starts at real time.
    h.wall_clock();
    h.send("this will be limited");
    h.wait("parked on the limit", 20.0, |h| h.state("t-0001") == Some(WaitingOnYou));
    let t = h.thread("t-0001").unwrap();
    assert_eq!(t.reason(), "Usage limit reached");
    assert!(t.state.park().and_then(|p| p.armed()).is_some(), "the reported reset time was kept");
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert_eq!(h.thread("t-0001").unwrap().turns, 1, "it waits before the reset");
    // Jump the clock past the reset: the thread continues by itself, once.
    h.advance(3_700);
    h.wait("continued after reset", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    assert_eq!(h.thread("t-0001").unwrap().turns, 2);
    assert!(h.thread("t-0001").unwrap().state.park().and_then(|p| p.armed()).is_none());
}

#[test]
fn merge_lands_clean_work_and_reports_conflicts_without_touching_base() {
    let rules = json!([
        coord("two edits", "Started.", json!([start("Add file", "job add"), start("Edit readme", "job readme")])),
        quiet_reports(),
        thread_rule("job add", work_script("new.txt", "Added new.txt")),
        thread_rule("job readme", json!([{"fs": {"write": "README.md", "content": "from thread\n"}}, {"git_commit": "edit readme"}, {"report": {"status": "done", "summary": "Edited README"}}])),
    ]);
    let mut h = H::new("merge", rules);
    h.send("make two edits");
    h.wait("both ready", 30.0, |h| h.threads().len() == 2 && h.threads().iter().all(|t| t.state.kind() == ReadyForReview));
    // Review shows the diff, including what changed.
    h.cmd(Command::LoadReview { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("review loaded", 5.0, |h| h.events.iter().any(|e| matches!(e, loom_core::hub::UiEvent::Review { diff, blocker: None, .. } if diff.contains("new.txt"))));
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("merged and resolved", 10.0, |h| h.state("t-0001") == Some(Resolved));
    assert!(h.repo.join("new.txt").exists(), "the work is on main");
    assert!(git(&h.repo, &["branch", "--list", "loom/demo/t-0001-add-file"]).contains("t-0001"), "the branch is kept");
    // A conflicting change lands on main; merging the second thread aborts cleanly.
    std::fs::write(h.repo.join("README.md"), "from main\n").unwrap();
    git(&h.repo, &["commit", "-qam", "main edit"]);
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0002".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("conflict", 10.0, |h| h.state("t-0002") == Some(WaitingOnYou));
    assert!(h.thread("t-0002").unwrap().reason().contains("README.md"));
    assert_eq!(std::fs::read_to_string(h.repo.join("README.md")).unwrap(), "from main\n", "base is unchanged");
    assert_eq!(git(&h.repo, &["status", "--porcelain"]), "", "the aborted merge left no mess");
    // A dirty main checkout blocks the merge before it starts.
    std::fs::write(h.repo.join("README.md"), "dirty\n").unwrap();
    h.cmd(Command::LoadReview { slug: "demo".into(), tid: "t-0002".into() });
    h.wait("blocker reported", 5.0, |h| h.events.iter().any(|e| matches!(e, loom_core::hub::UiEvent::Review { tid, blocker: Some(b), .. } if tid == "t-0002" && b.contains("uncommitted"))));
}

#[test]
fn resolve_reopen_and_the_seven_day_sweep() {
    let rules = json!([coord("note", "Started.", json!([{"type": "start_thread", "title": "Notes", "prompt": "write notes", "repo": null, "kind": "research"}])), quiet_reports(), thread_rule("write notes", json!([{"report": {"status": "done", "summary": "Wrote nothing"}}]))]);
    let mut h = H::new("resolve", rules);
    h.send("take a note");
    h.wait("idle", 20.0, |h| h.state("t-0001") == Some(Idle));
    let t = h.thread("t-0001").unwrap();
    assert_eq!((t.kind().as_str(), t.repo().is_none(), t.branch().is_none()), ("research", true, true));
    h.cmd(Command::ResolveThread { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("resolved", 5.0, |h| h.state("t-0001") == Some(Resolved));
    h.cmd(Command::ReopenThread { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("reopened", 5.0, |h| h.state("t-0001") == Some(Idle));
    // Seven days without activity resolves an idle thread.
    h.advance(7 * 86_400 + 3_700);
    h.wait("swept", 10.0, |h| h.state("t-0001") == Some(Resolved));
    assert!(h.thread("t-0001").unwrap().reason().contains("7 days"));
    // A message to a resolved thread reopens it.
    h.send_thread("t-0001", "write notes again");
    h.wait("woken", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state.kind() == Idle));
}

#[test]
fn needs_input_parks_the_thread_with_its_question() {
    let rules = json!([coord("audit", "Started.", json!([start("Audit", "audit job")])), quiet_reports(), thread_rule("audit job", json!([{"report": {"status": "needs_input", "summary": "Collected strings", "question": "Which locales?"}}]))]);
    let mut h = H::new("needsinput", rules);
    h.send("audit the copy");
    h.wait("waiting on you", 20.0, |h| h.state("t-0001") == Some(WaitingOnYou));
    assert_eq!(h.thread("t-0001").unwrap().reason(), "Which locales?");
    h.wait("the question reached the coordinator", 10.0, |h| h.coordinator_prompts().iter().any(|p| p.contains("It asks: Which locales?")));
    h.drain();
    assert!(h.events.iter().any(|e| matches!(e, loom_core::hub::UiEvent::Notify { kind: NotifyKind::NeedsInput, .. })));
}

#[test]
fn deliverables_flow_from_the_outbox_into_the_library() {
    let mut h = H::new("outbox", json!([]));
    // The worker reads a library file: the library is one of its read roots, so no one is asked.
    let lib_spec = h.store.library_dir("demo").join("files/spec.md");
    let rules = json!([
        coord("write up", "Started.", json!([{"type": "start_thread", "title": "Write-up", "prompt": "write it", "repo": null, "kind": "research"}])),
        quiet_reports(),
        thread_rule("write it", json!([{"tool": "read", "input": {"path": lib_spec.display().to_string()}, "ask_permission": true, "result": "v1"}, {"outbox": {"name": "notes.md", "content": "# Notes\n"}}, {"outbox": {"name": "undeclared.md", "content": "x"}}, {"report": {"status": "done", "summary": "Wrote notes", "files": ["notes.md", "../../../project.json"]}}])),
    ]);
    std::fs::write(&h.scenario, serde_json::to_string_pretty(&json!({"rules": rules})).unwrap()).unwrap();
    let extra = h.home.parent().unwrap().join("spec.md");
    std::fs::write(&extra, "v1").unwrap();
    h.cmd(Command::AddLibrary { slug: "demo".into(), paths: vec![extra.clone()], replace: false });
    h.send("please write up");
    h.wait("idle", 20.0, |h| h.state("t-0001") == Some(Idle));
    let lib = loom_core::library::Library::new(h.store.library_dir("demo"));
    h.wait("library has both", 5.0, |_| lib.items().len() == 2);
    let items = lib.items();
    assert!(items.iter().any(|i| i.path == "files/spec.md" && i.origin == "user"));
    assert!(items.iter().any(|i| i.path == "artifacts/t-0001/notes.md" && i.thread.as_deref() == Some("t-0001")));
    assert!(!items.iter().any(|i| i.path.contains("undeclared") || i.path.contains("project.json")), "only declared files inside the outbox are taken");
    // The worker was given the library to read: its read went ahead without a permission card.
    let tr = h.transcript("t-0001");
    assert!(!tr.iter().any(|i| i.kind() == "permission"), "{tr:?}");
    assert!(tr.iter().any(|i| i.kind() == "tool" && i.tool() == "read" && i.status() == "ok"), "{tr:?}");
    assert_eq!(h.thread_gates("t-0001")[0]["allow"], true);
    // A name clash is reported, not overwritten.
    std::fs::write(&extra, "v2").unwrap();
    h.cmd(Command::AddLibrary { slug: "demo".into(), paths: vec![extra], replace: false });
    h.wait("clash reported", 5.0, |h| h.events.iter().any(|e| matches!(e, loom_core::hub::UiEvent::Library { clashes, .. } if clashes == &vec!["files/spec.md".to_owned()])));
    assert_eq!(std::fs::read_to_string(h.store.library_dir("demo").join("files/spec.md")).unwrap(), "v1");
}

#[test]
fn memory_three_inlets_history_and_injection() {
    let rules = json!([
        // Inlet 1: explicit, in the conversation.
        coord("forget the release", "Forgotten.", json!([{"type": "forget", "title": "Release moved to Friday"}])),
        coord("remember the release", "Saved.", json!([{"type": "remember", "file": "decisions.md", "title": "Release moved to Friday", "hook": "release day", "content": "The release moved to Friday.", "kind": "decision"}])),
        coord("first job", "Started.", json!([start("First", "job one")])),
        coord("second job", "Started.", json!([start("Second", "job two")])),
        // Inlet 2: thread candidates are curated by the coordinator.
        {"when": {"role": "coordinator", "event": "thread_reports", "contains": "Memory candidates"}, "envelope": {"say": "", "actions": [{"type": "remember", "title": "Login test needs TZ=UTC", "content": "Run the login tests with TZ=UTC.", "kind": "pitfall"}]}},
        quiet_reports(),
        thread_rule("job one", json!([{"report": {"status": "done", "summary": "One done", "remember": [
            {"title": "Login test needs TZ=UTC", "kind": "pitfall", "content": "needs UTC", "explicit": false},
            {"title": "User prefers tabs", "kind": "preference", "content": "The user asked for tabs.", "explicit": true}
        ]}}])),
        thread_rule("job two", json!([{"report": {"status": "done", "summary": "Two done"}}])),
        thread_rule("follow up", json!([{"report": {"status": "done", "summary": "Followed up"}}])),
    ]);
    let mut h = H::new("memory", rules);
    h.cmd(Command::SaveInstructions { slug: "demo".into(), text: "Always use pnpm.".into() });
    h.send("remember the release moved to Friday");
    h.wait("remembered", 10.0, |h| h.memory().index().contains("Release moved to Friday"));
    assert!(h.memory().read("decisions.md").contains("The release moved to Friday."));

    h.send("first job please");
    h.wait("first thread done", 20.0, |h| h.state("t-0001") == Some(Idle));
    // A new thread's brief snapshots instructions and the memory index.
    let brief = std::fs::read_to_string(h.home.join("projects/demo/threads/t-0001/brief.md")).unwrap();
    assert!(brief.contains("Always use pnpm.") && brief.contains("Release moved to Friday"));
    assert!(!h.thread("t-0001").unwrap().context_hash.is_empty());
    // Explicit items apply at once; the inferred one waits for the coordinator, who accepts it.
    h.wait("explicit applied", 5.0, |h| h.memory().read("preferences.md").contains("The user asked for tabs."));
    h.wait("candidate accepted", 15.0, |h| h.memory().read("pitfalls.md").contains("Run the login tests with TZ=UTC."));
    assert!(h.coordinator_prompts().iter().any(|p| p.contains("Memory candidates") && p.contains("from t-0001 [pitfall] Login test needs TZ=UTC")));
    assert!(h.memory().history_len() >= 1 || h.memory().files().len() == 3);

    // A running thread learns what changed since it last looked, on its next message.
    h.send_thread("t-0001", "follow up please");
    h.wait("follow-up done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2));
    let stdin = serde_json::to_string(&h.thread_calls("t-0001").last().unwrap()["stdin"]).unwrap();
    assert!(stdin.contains("<memory_update>") && stdin.contains("Login test needs TZ=UTC"), "{stdin}");

    // Forget removes it for future threads and tombstones it.
    h.send("forget the release date");
    h.wait("forgotten", 10.0, |h| !h.memory().index().contains("Release moved to Friday"));
    assert!(h.memory().is_tombstoned("Release moved to Friday"));
    h.send("second job please");
    h.wait("second thread done", 20.0, |h| h.state("t-0002") == Some(Idle));
    let brief2 = std::fs::read_to_string(h.home.join("projects/demo/threads/t-0002/brief.md")).unwrap();
    assert!(!brief2.contains("Release moved to Friday") && brief2.contains("Login test needs TZ=UTC"));
    // Undo restores the last change.
    h.cmd(Command::Memory { slug: "demo".into(), op: MemoryOp::Undo });
    h.wait("undo", 5.0, |h| h.memory().index().contains("Release moved to Friday"));

    // Memory off: nothing is read or captured.
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::MemoryEnabled(false) });
    h.wait("memory off", 5.0, |h| !h.eff().memory_enabled);
    h.send("say hello");
    h.wait("turn ran", 10.0, |h| h.coordinator_prompts().last().is_some_and(|p| p.contains("say hello")));
    assert!(h.coordinator_prompts().last().unwrap().contains("<memory_index disabled=\"true\"/>"));
}

#[test]
fn path_scoped_memory_and_rejected_alternatives_bound_worker_briefs() {
    let rules = json!([
        coord("save scoped", "Saved.", json!([
            {
                "type": "remember",
                "file": "decisions.md",
                "title": "Memory brief budget",
                "hook": "cap worker briefs at 8 KB",
                "content": "Use brief_index with INDEX_MAX_CHARS.",
                "kind": "decision",
                "paths": ["crates/loom-core/src/memory.rs", "crates/loom-core/src/hub/**"],
                "rejected_alternatives": ["Raise cap to 50 KB"]
            },
            {
                "type": "remember",
                "file": "pitfalls.md",
                "title": "Theme dark surface",
                "hook": "theme.rs bg_deep quirk",
                "content": "Set dark override on bg_deep.",
                "kind": "pitfall",
                "paths": ["crates/loom-app/src/theme.rs"]
            }
        ])),
        coord("work on memory", "Started.", json!([start("Memory work", "Update crates/loom-core/src/memory.rs for scoping")])),
        coord("work on theme", "Started.", json!([start("Theme work", "Adjust crates/loom-app/src/theme.rs colors")])),
        coord("fix flicker", "Started.", json!([start("Fix flicker", "Investigate the flicker on startup")])),
        coord("forget budget", "Forgotten.", json!([{"type": "forget", "title": "Memory brief budget"}])),
        quiet_reports(),
        thread_rule("crates/loom-core/src/memory.rs", json!([{"report": {"status": "done", "summary": "Memory done"}}])),
        thread_rule("crates/loom-app/src/theme.rs", json!([{"report": {"status": "done", "summary": "Theme done"}}])),
        thread_rule("also check crates/loom-core/src/hub/threads.rs", json!([{"report": {"status": "done", "summary": "Checked hub"}}])),
        thread_rule("now summarize what you found", json!([{"report": {"status": "done", "summary": "Summarized"}}])),
        thread_rule("final check after forget", json!([{"report": {"status": "done", "summary": "Final"}}])),
        thread_rule("Investigate the flicker on startup", json!([{"report": {"status": "done", "summary": "Found it", "files": ["crates/loom-app/src/theme.rs"]}}])),
        thread_rule("apply the flicker fix", json!([{"report": {"status": "done", "summary": "Fixed flicker"}}])),
    ]);
    let mut h = H::new("memory_scoped", rules);

    // Populate >40 KB of global memory entries first.
    let mut big = String::from("# Reference\n");
    for i in 0..240 {
        big.push_str(&format!(
            "\n## Reference entry {i:03} with realistic title length\n<!-- loom: kind=reference; hook=Long reference hook {i:03} taking space in MEMORY.md so total exceeds 40 KB -->\n\nBody {i}.\n"
        ));
    }
    h.cmd(Command::Memory { slug: "demo".into(), op: MemoryOp::SaveFile { file: "reference.md".into(), text: big } });
    h.wait("big memory saved", 5.0, |h| h.memory().index().chars().count() > 35_000);

    // Save two path-scoped entries via coordinator action.
    h.send("save scoped rules");
    h.wait("scoped saved", 10.0, |h| h.memory().index().contains("Memory brief budget") && h.memory().index().contains("Theme dark surface"));

    // Thread targeting memory.rs gets the memory.rs decision + rejected_alternatives, stays <= 8 KB for memory section, and omits theme.rs.
    h.send("work on memory");
    h.wait("t1 done", 20.0, |h| h.state("t-0001") == Some(Idle));
    let brief1 = std::fs::read_to_string(h.home.join("projects/demo/threads/t-0001/brief.md")).unwrap();
    let mem_section = &brief1[brief1.find("## Project memory").unwrap()..brief1.find("## Workspace").unwrap()];
    assert!(mem_section.chars().count() <= loom_core::memory::INDEX_MAX_CHARS + 200, "memory section len={}", mem_section.chars().count());
    assert!(mem_section.contains("Memory brief budget") && mem_section.contains("(rejected: Raise cap to 50 KB)"), "{mem_section}");
    assert!(!mem_section.contains("Theme dark surface"), "{mem_section}");

    // Thread targeting theme.rs gets the theme pitfall, not the memory.rs decision.
    h.send("work on theme");
    h.wait("t2 done", 20.0, |h| h.state("t-0002") == Some(Idle));
    let brief2 = std::fs::read_to_string(h.home.join("projects/demo/threads/t-0002/brief.md")).unwrap();
    let mem_section2 = &brief2[brief2.find("## Project memory").unwrap()..brief2.find("## Workspace").unwrap()];
    assert!(mem_section2.contains("Theme dark surface"), "{mem_section2}");
    assert!(!mem_section2.contains("Memory brief budget"), "{mem_section2}");

    // When t-0002 later receives a message mentioning hub/threads.rs, <memory_update> delivers the matching scoped decision
    // without falsely reporting any budget-displaced global entries as removed.
    h.send_thread("t-0002", "also check crates/loom-core/src/hub/threads.rs");
    h.wait("t2 turn 2 done", 20.0, |h| h.thread("t-0002").is_some_and(|t| t.turns == 2));
    let stdin2 = serde_json::to_string(&h.thread_calls("t-0002").last().unwrap()["stdin"]).unwrap();
    assert!(stdin2.contains("<memory_update>") && stdin2.contains("Memory brief budget"), "{stdin2}");
    assert!(!stdin2.contains("removed:"), "budget eviction must not emit removed: {stdin2}");

    // A subsequent path-less follow-up message carries prior target paths forward and NEVER reports removed:.
    h.send_thread("t-0002", "now summarize what you found");
    h.wait("t2 turn 3 done", 20.0, |h| h.thread("t-0002").is_some_and(|t| t.turns == 3));
    let msg3 = h
        .thread_calls("t-0002")
        .last()
        .unwrap()["stdin"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.to_string())
        .find(|s| s.contains("now summarize what you found"))
        .expect("turn 3 prompt message");
    assert!(!msg3.contains("removed:"), "path-less follow-up must not emit removed: {msg3}");
    assert!(!msg3.contains("<memory_update>"), "no memory changed, so no spurious update: {msg3}");

    // Genuinely forgetting the entry DOES report removed: on the next turn.
    h.send("forget budget");
    h.wait("budget forgotten", 10.0, |h| !h.memory().index().contains("Memory brief budget"));
    h.send_thread("t-0002", "final check after forget");
    h.wait("t2 turn 4 done", 20.0, |h| h.thread("t-0002").is_some_and(|t| t.turns == 4));
    let stdin4 = serde_json::to_string(&h.thread_calls("t-0002").last().unwrap()["stdin"]).unwrap();
    assert!(stdin4.contains("<memory_update>") && stdin4.contains("removed:") && stdin4.contains("Memory brief budget"), "{stdin4}");

    // Advisor Finding 2: a thread whose initial prompt names no files still surfaces path-scoped
    // pitfalls on its next turn once turn 1 touches/reports matching files.
    h.send("fix flicker");
    h.wait("t3 turn 1 done", 20.0, |h| h.state("t-0003") == Some(Idle));
    let brief3 = std::fs::read_to_string(h.home.join("projects/demo/threads/t-0003/brief.md")).unwrap();
    assert!(!brief3.contains("Theme dark surface"), "no paths yet at brief time");
    h.send_thread("t-0003", "apply the flicker fix");
    h.wait("t3 turn 2 done", 20.0, |h| h.thread("t-0003").is_some_and(|t| t.turns == 2));
    let stdin_t3 = serde_json::to_string(&h.thread_calls("t-0003").last().unwrap()["stdin"]).unwrap();
    assert!(stdin_t3.contains("<memory_update>") && stdin_t3.contains("Theme dark surface"), "{stdin_t3}");
}

#[test]
fn instructions_proposals_need_a_click_and_the_limit_holds() {
    let rules = json!([coord("tighten", "Here is a proposal.", json!([{"type": "propose_instructions", "content": "Use pnpm. Keep updates short."}]))]);
    let mut h = H::new("proposal", rules);
    h.send("tighten the instructions");
    h.wait("proposal card", 10.0, |h| h.conv().iter().any(|e| e.kind() == "proposal" && e.status() == "open"));
    assert_eq!(h.store.instructions("demo"), "", "a proposal is never applied silently");
    let n = h.conv().iter().find(|e| e.kind() == "proposal").unwrap().n;
    h.cmd(Command::ApplyProposal { slug: "demo".into(), entry: n, apply: true });
    h.wait("applied", 5.0, |h| h.store.instructions("demo") == "Use pnpm. Keep updates short." && h.conv().iter().any(|e| e.n == n && e.status() == "applied"));
    h.cmd(Command::SaveInstructions { slug: "demo".into(), text: "x".repeat(INSTRUCTIONS_LIMIT + 1) });
    h.wait("limit toast", 5.0, |h| h.toasts().iter().any(|t| t.contains("16000")));
    assert_eq!(h.store.instructions("demo"), "Use pnpm. Keep updates short.");
}

#[test]
fn archive_unarchive_and_delete_keep_branches() {
    let rules = json!([coord("work", "Started.", json!([start("Job", "do job")])), quiet_reports(), thread_rule("do job", work_script("j.txt", "Job done"))]);
    let mut h = H::new("archive", rules);
    h.send("some work");
    h.wait("ready", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let wt = std::path::PathBuf::from(h.thread("t-0001").unwrap().cwd);
    h.cmd(Command::Archive { slug: "demo".into() });
    h.wait("archived", 5.0, |h| h.home.join("projects/.archive/demo/project.json").exists() && !h.home.join("projects/demo").exists());
    h.cmd(Command::Unarchive { slug: "demo".into() });
    h.wait("unarchived", 5.0, |h| h.store.load_project("demo").is_ok_and(|p| p.status == ProjectStatus::Active));
    assert_eq!(h.state("t-0001"), Some(ReadyForReview), "threads come back as they were");
    h.cmd(Command::Delete { slug: "demo".into(), remove_worktrees: true, skip_teardown: false });
    h.wait("deleted", 5.0, |h| !h.home.join("projects/demo").exists());
    assert!(git(&h.repo, &["branch", "--list", "loom/demo/t-0001-job"]).contains("t-0001"), "the branch survives deletion");
    assert!(!wt.exists(), "a clean worktree was removed on request");
    let manifest = std::fs::read_dir(h.home.join("deleted")).unwrap().next().unwrap().unwrap().path();
    assert!(std::fs::read_to_string(manifest).unwrap().contains("loom/demo/t-0001-job"));
}

#[test]
fn a_keep_awake_assertion_is_held_only_while_a_thread_works() {
    use std::os::unix::fs::PermissionsExt;
    let rules = json!([coord("slow", "Started.", json!([start("Slow job", "slow work")])), quiet_reports(), thread_rule("slow work", json!([{"text": "tick ", "repeat": 150, "delay_ms": 10}, {"report": {"status": "done", "summary": "done"}}]))]);
    let stub_dir = temp_dir("awake-stub");
    let stamp = stub_dir.join("caffeinate.stamp");
    let stub = stub_dir.join("fake-caffeinate");
    std::fs::write(&stub, format!("#!/bin/sh\nprintf '%s %s\n' \"$$\" \"$*\" > '{}'\nexec /bin/sleep 60\n", stamp.display())).unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut h = H::with_caffeinate_bin("awake", rules, |c| c.keep_awake = true, stub);
    let expected_args = format!("-i -w {}", std::process::id());
    let held = || {
        let Ok(raw) = std::fs::read_to_string(&stamp) else { return false };
        let mut parts = raw.trim().splitn(2, ' ');
        let (Some(pid_s), Some(args)) = (parts.next(), parts.next()) else { return false };
        let Ok(pid) = pid_s.parse::<i32>() else { return false };
        if args != expected_args {
            return false;
        }
        // SAFETY: kill(pid, 0) only probes process existence without sending a signal.
        unsafe { libc::kill(pid, 0) == 0 }
    };
    assert!(!held());
    h.send("start the slow thing");
    h.wait("working", 20.0, |h| h.state("t-0001") == Some(Working));
    h.wait("caffeinate held", 5.0, |_| held());
    h.wait("turn finished", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1));
    h.wait("caffeinate released", 5.0, |_| !held());
}

#[test]
fn pi_threads_and_a_pi_coordinator_work_through_the_same_hub() {
    let rules = json!([
        coord("pi job", "Started on pi.", json!([start("Pi job", "do the pi work")])),
        quiet_reports(),
        thread_rule("do the pi work", work_script("pi.txt", "Pi finished")),
        thread_rule("more pi", json!([{"report": {"status": "done", "summary": "More pi done"}}])),
    ]);
    let mut h = H::with_config("pi", rules, |c| c.idle_grace_secs = 0);
    // Threads on pi, and the coordinator on pi too (schema output through `loom_respond`).
    let pi = |model: &str| AgentChoice { provider: "pi".into(), model: model.into(), effort: "low".into() };
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Threads(pi("haiku")) });
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Coordinator(pi("haiku")) });
    h.wait("providers switched", 5.0, |h| h.eff().threads.provider == "pi" && h.eff().coordinator.provider == "pi");
    h.send("a pi job please");
    h.wait("pi thread ready for review", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let t = h.thread("t-0001").unwrap();
    assert_eq!(t.provider, "pi");
    assert_eq!((t.git.ahead, t.last_report.as_str()), (1, "Pi finished"));
    // The coordinator turn went through pi's JSON mode and answered through `loom_respond`.
    let coord_call = h.calls().into_iter().find(|c| c["role"] == "coordinator").unwrap();
    assert_eq!(coord_call["provider"], "pi");
    assert_eq!(coord_call["structured"], true, "the coordinator gets a response schema on pi");
    assert_eq!(coord_call["tools"], "read,find,grep,ls,loom_respond", "read-only tools and loom_respond");
    assert!(!coord_call["prompt"].as_str().unwrap().contains("fenced block"), "no fenced-envelope instruction when the schema is there");
    assert!(h.conv_has("coordinator", "Started on pi."));
    // The worker ran in pi's RPC mode, in its worktree, with its sessions kept in the thread folder.
    let call = &h.thread_calls("t-0001")[0];
    let argv: Vec<String> = call["argv"].as_array().unwrap().iter().filter_map(|v| v.as_str().map(str::to_owned)).collect();
    assert_eq!(call["provider"], "pi");
    assert!(argv.windows(2).any(|w| w[0] == "--mode" && w[1] == "rpc"));
    assert!(argv.windows(2).any(|w| w[0] == "--session-dir" && w[1].ends_with("threads/t-0001/pi-sessions")));
    assert!(argv.windows(2).any(|w| w[0] == "--append-system-prompt" && w[1].ends_with("threads/t-0001/brief.md")));
    // Usage: tokens summed over the turn's assistant messages, cost as a delta.
    let rows: Vec<_> = h.usage().into_iter().filter(|r| r.scope == "thread").collect();
    assert_eq!((rows.len(), rows[0].provider.as_str()), (1, "pi"));
    assert!(rows[0].input > 0 && rows[0].cost_usd.unwrap() > 0.0);
    // A follow-up after the process closed reopens the same pi session; cost stays a delta.
    h.wait("process closed", 10.0, |h| h.thread_calls("t-0001").len() == 1);
    std::thread::sleep(std::time::Duration::from_millis(300));
    h.send_thread("t-0001", "more pi please");
    h.wait("second pi turn", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2));
    let calls = h.thread_calls("t-0001");
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1]["resume"], true);
    assert_eq!(calls[0]["session_id"], calls[1]["session_id"]);
    let rows: Vec<_> = h.usage().into_iter().filter(|r| r.scope == "thread").collect();
    assert!((rows[1].cost_usd.unwrap() - 0.001).abs() < 1e-9, "the second turn costs its own delta: {:?}", rows[1].cost_usd);
}

#[test]
fn a_per_thread_model_change_switches_the_live_pi_process_in_place() {
    let rules = json!([coord("job", "Started.", json!([start("Job", "do job")])), quiet_reports(), thread_rule("do job", work_script("a.txt", "done")), thread_rule("again", json!([{"report": {"status": "done", "summary": "again done"}}]))]);
    let mut h = H::new("model", rules);
    h.send("a job please");
    h.wait("first turn", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1));
    h.cmd(Command::SetThreadModel { slug: "demo".into(), tid: "t-0001".into(), model: "sonnet".into(), effort: "high".into() });
    h.wait("model saved", 5.0, |h| h.thread("t-0001").unwrap().model.contains("sonnet"));
    // pi switches the idle process with RPC `set_model` + `set_thinking_level`: no respawn, same
    // session, and the next message runs on the new model.
    h.send_thread("t-0001", "again please");
    h.wait("second turn", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2));
    let calls = h.thread_calls("t-0001");
    assert_eq!(calls.len(), 1, "the same process ran both turns");
    let argv: Vec<String> = calls[0]["argv"].as_array().unwrap().iter().filter_map(|v| v.as_str().map(str::to_owned)).collect();
    assert!(argv.windows(2).any(|w| w[0] == "--model" && w[1] == "anthropic/claude-haiku-5-5"), "{argv:?}");
    let changes = calls[0]["model_changes"].as_array().cloned().unwrap_or_default();
    assert!(changes.last().is_some_and(|c| c["modelId"].as_str().is_some_and(|m| m.contains("sonnet"))), "{changes:?}");
    let thinking = calls[0]["thinking_changes"].as_array().cloned().unwrap_or_default();
    assert!(thinking.last().is_some_and(|c| c["requested"] == "high"), "{thinking:?}");
    // The switch came before the second prompt.
    let stdin: Vec<String> = calls[0]["stdin"].as_array().unwrap().iter().filter_map(|l| l["type"].as_str().map(str::to_owned)).collect();
    let set = stdin.iter().position(|t| t == "set_model").expect("set_model sent");
    let second = stdin.iter().enumerate().filter(|(_, t)| *t == "prompt").nth(1).map(|(i, _)| i).expect("second prompt");
    assert!(set < second, "{stdin:?}");
}

#[test]
fn memory_past_its_budget_is_tidied_once_and_can_be_undone() {
    let sources: Vec<String> = (1..200).map(|i| format!("UTC note {i}")).collect();
    let ops = json!([
        {
            "op": "merge",
            "file": "pitfalls.md",
            "target_title": "UTC note 0",
            "source_titles": sources,
            "hook": "tests assume UTC",
            "content": "Run the test suite with TZ=UTC."
        },
        {"op": "update_hook", "file": "../../project.json", "title": "No such entry", "hook": "bad"},
        {"op": "merge", "file": "decisions.md", "target_title": "One more", "source_titles": [], "content": "   "}
    ]);
    let rules = json!([
        {"when": {"role": "curator"}, "envelope": {"ops": ops, "summary": "Merged 200 duplicate UTC notes."}},
        coord("remember one more", "Saved.", json!([{"type": "remember", "file": "decisions.md", "title": "One more", "content": "Another decision.", "kind": "decision"}])),
    ]);
    let mut h = H::new("curate", rules);
    // 200 near-duplicate entries put the index over its 150-line budget.
    let mut big = String::from("# Pitfalls\n");
    for i in 0..200 {
        big.push_str(&format!("\n## UTC note {i}\n<!-- loom: kind=pitfall; hook=utc {i} -->\n\nTests need TZ=UTC ({i}).\n"));
    }
    h.cmd(Command::Memory { slug: "demo".into(), op: MemoryOp::SaveFile { file: "pitfalls.md".into(), text: big.clone() } });
    h.wait("the big file", 5.0, |h| h.memory().over_budget());
    h.send("remember one more thing");
    h.wait("tidied and re-indexed", 15.0, |h| h.memory().sections("pitfalls.md").len() == 1 && !h.memory().over_budget());
    assert!(h.memory().read("pitfalls.md").contains("Run the test suite with TZ=UTC."));
    assert!(h.memory().read("decisions.md").contains("Another decision."), "an empty merge is refused");
    assert!(h.store.load_project("demo").unwrap().name == "Demo", "a file name outside memory is confined, not followed");
    h.wait("the toast", 5.0, |h| h.toasts().iter().any(|t| t.contains("Memory was tidied")));
    let curator_calls: Vec<_> = h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "curator").collect();
    assert_eq!(curator_calls.len(), 1);
    let prompt = curator_calls[0]["prompt"].as_str().unwrap_or("");
    assert!(prompt.contains("<memory_inventory>") && prompt.contains("<memory_index>"), "dreaming prompt carries inventory & index");
    assert!(prompt.contains("<recent_git_log>"), "dreaming prompt carries recent git log");
    assert!(!prompt.contains("<file name=\"pitfalls.md\">"), "dreaming prompt no longer dumps raw whole topic files");
    let log = h.memory().curation_log();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].status, "partial", "1 valid merge + 2 invalid ops recorded: {:?}", log[0]);
    assert_eq!(log[0].ops_applied, 1);
    assert_eq!(log[0].ops_failed, 2);
    // Another write inside the hour does not tidy again, and Undo restores the previous file.
    h.cmd(Command::Memory { slug: "demo".into(), op: MemoryOp::Undo });
    h.wait("undone", 5.0, |h| h.memory().read("pitfalls.md") == big);
    h.send("remember one more thing");
    h.settle();
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "curator").count(), 1, "at most once an hour");
}

#[test]
fn memory_is_tidied_on_a_pi_coordinator_through_loom_respond() {
    // Before pi had schema output, a pi coordinator never tidied memory.
    let sources: Vec<String> = (1..200).map(|i| format!("UTC note {i}")).collect();
    let ops = json!([
        {
            "op": "merge",
            "file": "pitfalls.md",
            "target_title": "UTC note 0",
            "source_titles": sources,
            "hook": "tests assume UTC",
            "content": "Run the test suite with TZ=UTC."
        }
    ]);
    let rules = json!([
        {"when": {"role": "curator"}, "envelope": {"ops": ops, "summary": "Consolidated UTC pitfalls."}},
        coord("remember one more", "Saved.", json!([{"type": "remember", "file": "decisions.md", "title": "One more", "content": "Another decision.", "kind": "decision"}])),
    ]);
    let mut h = H::new("curate-pi", rules);
    let pi = AgentChoice { provider: "pi".into(), model: "haiku".into(), effort: "low".into() };
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Coordinator(pi) });
    h.wait("pi coordinator", 5.0, |h| h.eff().coordinator.provider == "pi");
    let mut big = String::from("# Pitfalls\n");
    for i in 0..200 {
        big.push_str(&format!("\n## UTC note {i}\n<!-- loom: kind=pitfall; hook=utc {i} -->\n\nTests need TZ=UTC ({i}).\n"));
    }
    h.cmd(Command::Memory { slug: "demo".into(), op: MemoryOp::SaveFile { file: "pitfalls.md".into(), text: big.clone() } });
    h.wait("the big file", 5.0, |h| h.memory().over_budget());
    h.send("remember one more thing");
    h.wait("tidied on pi", 15.0, |h| h.memory().sections("pitfalls.md").len() == 1 && !h.memory().over_budget());
    let curator: Vec<_> = h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "curator").collect();
    assert_eq!(curator.len(), 1);
    assert_eq!((curator[0]["provider"].as_str(), curator[0]["structured"].as_bool()), (Some("pi"), Some(true)));
    let tools = curator[0]["tools"].as_str().unwrap_or("");
    assert!(tools.contains("read") && tools.contains("grep") && tools.contains("find"), "curator gets read-only tools: {tools}");
    // Undo still restores the file the pi curator patched.
    h.cmd(Command::Memory { slug: "demo".into(), op: MemoryOp::Undo });
    h.wait("undone", 5.0, |h| h.memory().read("pitfalls.md") == big);
}

#[test]
fn memory_lint_feeds_settings_and_curator_prompt() {
    let mut sources: Vec<String> = vec!["Shared title".into()];
    sources.extend((1..160).map(|i| format!("Note {i}")));
    let ops = json!([
        {
            "op": "merge",
            "file": "pitfalls.md",
            "target_title": "Note 0",
            "source_titles": sources,
            "hook": "short clean hook",
            "content": "Tidied."
        }
    ]);
    let rules = json!([
        {"when": {"role": "curator"}, "envelope": {"ops": ops, "summary": "Fixed lint findings."}},
        coord("remember one more", "Saved.", json!([{"type": "remember", "file": "decisions.md", "title": "One more", "content": "Another decision.", "kind": "decision"}])),
    ]);
    let mut h = H::new("curate-lint", rules);
    let long_hook = "x".repeat(loom_core::memory::HOOK_MAX_CHARS + 5);
    let mut big = String::from("# Pitfalls\n");
    big.push_str(&format!(
        "\n## Shared title\n<!-- loom: kind=pitfall; hook={long_hook}; paths=src/does_not_exist.rs -->\n\nStale path and oversized hook.\n"
    ));
    for i in 0..160 {
        big.push_str(&format!("\n## Note {i}\n<!-- loom: kind=pitfall; hook=note {i} -->\n\nBody {i}.\n"));
    }
    h.cmd(Command::Memory {
        slug: "demo".into(),
        op: MemoryOp::SaveFile {
            file: "decisions.md".into(),
            text: "# Decisions\n\n## shared title\n<!-- loom: kind=decision; hook=valid hook -->\n\nBody.\n".into(),
        },
    });
    h.cmd(Command::Memory { slug: "demo".into(), op: MemoryOp::SaveFile { file: "pitfalls.md".into(), text: big } });
    h.wait("memory lint emitted to UI", 5.0, |h| {
        h.events.iter().any(|e| {
            matches!(
                e,
                loom_core::hub::UiEvent::Memory { slug, lint: Some(lint), .. }
                    if slug == "demo"
                        && lint.iter().any(|f| f.kind == loom_core::memory::MemoryLintKind::DeadPath)
                        && lint.iter().any(|f| f.kind == loom_core::memory::MemoryLintKind::DuplicateTitle)
                        && lint.iter().any(|f| f.kind == loom_core::memory::MemoryLintKind::InvalidHook)
            )
        })
    });

    h.send("remember one more thing");
    h.wait("tidied", 15.0, |h| h.memory().sections("pitfalls.md").len() == 1 && !h.memory().over_budget());
    let curator: Vec<_> = h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "curator").collect();
    assert_eq!(curator.len(), 1);
    let prompt = curator[0]["prompt"].as_str().unwrap_or("");
    assert!(prompt.contains("<memory_lint>"), "curator prompt missing <memory_lint>:\n{prompt}");
    assert!(prompt.contains("[dead_path]") && prompt.contains("src/does_not_exist.rs"), "{prompt}");
    assert!(prompt.contains("[duplicate_title]"), "{prompt}");
    assert!(prompt.contains("[invalid_hook]"), "{prompt}");
}

#[test]
fn routine_memory_candidates_batch_for_offline_dreaming_and_dedupe_parallel_threads() {
    let rules = json!([
        coord("run parallel", "Started both.", json!([start("Alpha", "work alpha"), start("Beta", "work beta")])),
        // Urgent pitfall rides the live thread_reports fast path; routine candidates must not.
        {"when": {"role": "coordinator", "event": "thread_reports", "contains": "Login test needs TZ=UTC"}, "envelope": {"say": "", "actions": [{"type": "remember", "title": "Login test needs TZ=UTC", "content": "Run login tests with TZ=UTC.", "kind": "pitfall"}]}},
        quiet_reports(),
        thread_rule("work alpha", json!([{"report": {"status": "done", "summary": "Alpha done", "remember": [
            {"title": "User prefers tabs", "kind": "preference", "content": "The user explicitly asked for tabs.", "explicit": true},
            {"title": "Login test needs TZ=UTC", "kind": "pitfall", "content": "needs UTC", "explicit": false},
            {"title": "Use SQLite WAL", "kind": "decision", "content": "Enable WAL mode.", "paths": ["crates/db/**"], "rejected_alternatives": ["Rollback journal"], "explicit": false}
        ]}}])),
        thread_rule("work beta", json!([{"report": {"status": "done", "summary": "Beta done", "remember": [
            {"title": "use  sqlite wal", "kind": "decision", "content": "Enable WAL mode for concurrent reads.", "paths": ["crates/store/**"], "rejected_alternatives": ["Memory journal"], "explicit": false},
            {"title": "API port is 8080", "kind": "reference", "content": "Dev server listens on 8080.", "explicit": false}
        ]}}])),
        {"when": {"role": "curator", "contains": "Use SQLite WAL"}, "envelope": {"remember": [
            {"title": "Use SQLite WAL", "kind": "decision", "content": "Enable WAL mode for concurrent reads.", "paths": ["crates/db/**", "crates/store/**"], "rejected_alternatives": ["Rollback journal", "Memory journal"]}
        ]}},
        {"when": {"role": "curator", "contains": "use  sqlite wal"}, "envelope": {"remember": [
            {"title": "Use SQLite WAL", "kind": "decision", "content": "Enable WAL mode for concurrent reads.", "paths": ["crates/db/**", "crates/store/**"], "rejected_alternatives": ["Rollback journal", "Memory journal"]}
        ]}},
    ]);
    let mut h = H::new("dream-batch", rules);
    // Seed decisions.md so UndoMemory has a prior snapshot to restore after the dreaming write.
    h.cmd(Command::Memory {
        slug: "demo".into(),
        op: MemoryOp::SaveFile {
            file: "decisions.md".into(),
            text: "# Decisions\n\n## Initial decision\n<!-- loom: kind=decision; hook=seed -->\n\nSeed entry.\n".into(),
        },
    });
    h.wait("seed decision saved", 5.0, |h| h.memory().read("decisions.md").contains("Seed entry."));
    h.send("run parallel jobs");
    h.wait("both threads done", 20.0, |h| h.state("t-0001") == Some(Idle) && h.state("t-0002") == Some(Idle));
    // Fast-path: explicit remember is written immediately on thread report, never queued in inbox.
    h.wait("explicit written immediately", 5.0, |h| h.memory().read("preferences.md").contains("The user explicitly asked for tabs."));
    // Fast-path: urgent pitfall rides live thread_reports and is accepted by the coordinator.
    h.wait("urgent pitfall accepted", 15.0, |h| h.memory().read("pitfalls.md").contains("Run login tests with TZ=UTC."));
    h.settle();

    // Routine candidates did NOT crowd live thread_reports turns.
    let report_prompts: Vec<String> = h.coordinator_prompts().into_iter().filter(|p| p.contains("<event type=\"thread_reports\">")).collect();
    assert!(!report_prompts.is_empty());
    assert!(report_prompts.iter().any(|p| p.contains("Login test needs TZ=UTC")), "urgent pitfall must ride thread_reports");
    assert!(report_prompts.iter().all(|p| !p.contains("SQLite WAL") && !p.contains("API port is 8080")), "routine candidates must not crowd thread_reports: {report_prompts:?}");

    // Urgent pitfall was dropped on coordinator success; the 3 routine candidates remain batched in inbox.jsonl.
    let pending: Vec<String> = h.memory().peek_inbox(20).into_iter().map(|c| c.title).collect();
    assert_eq!(pending.len(), 3, "expected 3 routine candidates in inbox, got {pending:?}");
    assert!(!pending.iter().any(|t| t == "Login test needs TZ=UTC"));
    assert_eq!(h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "curator").count(), 0, "dreaming waits for the offline sweep");

    // Advance one hour to trigger the offline dreaming pass.
    h.advance(3600);
    h.wait("dreaming consolidated routine decision", 15.0, |h| h.memory().read("decisions.md").contains("Enable WAL mode for concurrent reads."));
    h.wait("inbox drained after commit", 5.0, |h| h.memory().peek_inbox(20).is_empty());

    // Overlapping parallel candidates were deduplicated into one merged entry before reaching the curator.
    let curator_calls: Vec<_> = h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "curator").collect();
    assert_eq!(curator_calls.len(), 1);
    let prompt = curator_calls[0]["prompt"].as_str().unwrap_or_default();
    assert!(prompt.contains("<memory_candidates>"), "prompt missing candidates: {prompt}");
    assert!(prompt.contains("t-0001") && prompt.contains("t-0002"), "merged thread provenance missing: {prompt}");
    assert!(prompt.contains("crates/db/**") && prompt.contains("crates/store/**"), "merged paths missing: {prompt}");
    assert!(prompt.contains("Rollback journal") && prompt.contains("Memory journal"), "merged rejected_alternatives missing: {prompt}");
    assert_eq!(prompt.to_lowercase().matches("sqlite wal").count(), 1, "overlapping candidates must be deduplicated: {prompt}");
    // Ignored candidate was not saved, and accepted entry is undoable (written via Memory single-writer).
    assert!(!h.memory().read("reference.md").contains("8080"));
    h.cmd(Command::Memory { slug: "demo".into(), op: MemoryOp::Undo });
    h.wait("dreaming write undone", 5.0, |h| !h.memory().read("decisions.md").contains("Enable WAL mode"));
}

#[test]
fn dreaming_crash_safety_preserves_inbox_candidates_across_failed_turns() {
    let rules = json!([
        coord("run job", "Started.", json!([start("Worker", "do work")])),
        quiet_reports(),
        thread_rule("do work", json!([{"report": {"status": "done", "summary": "Done", "remember": [
            {"title": "Ship on Tuesdays", "kind": "decision", "content": "Weekly releases ship on Tuesdays.", "explicit": true},
            {"title": "Cache build artifacts", "kind": "reference", "content": "Share sccache across builds.", "explicit": false},
            {"title": "Use cargo nextest", "kind": "preference", "content": "Prefer nextest for fast local runs.", "explicit": false}
        ]}}])),
        // Attempt 1: provider error -> inbox must survive.
        {"when": {"role": "curator", "attempt": 1}, "fail": "API Error: 500"},
        // Attempt 2: malformed non-JSON reply -> inbox must survive.
        {"when": {"role": "curator", "attempt": 2}, "text": "not valid json"},
        // Attempt 3: clean commit -> accepted entry saved and inbox drained.
        {"when": {"role": "curator", "attempt": 3}, "envelope": {"remember": [
            {"title": "Cache build artifacts", "kind": "reference", "content": "Share sccache across builds."}
        ]}},
    ]);
    let mut h = H::new("dream-crash-safety", rules);
    h.send("run job please");
    h.wait("worker done", 20.0, |h| h.state("t-0001") == Some(Idle));
    // Explicit remember is applied immediately, independent of offline dreaming.
    h.wait("explicit written immediately", 5.0, |h| h.memory().read("decisions.md").contains("Weekly releases ship on Tuesdays."));
    h.settle();

    let initial: Vec<String> = h.memory().peek_inbox(10).into_iter().map(|c| c.title).collect();
    assert_eq!(initial, ["Cache build artifacts", "Use cargo nextest"]);

    // Pass 1 fails with API error: candidates must survive in inbox.jsonl.
    h.advance(3600);
    h.wait("curator attempt 1 ran", 15.0, |h| h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "curator").count() == 1);
    h.settle();
    let after_err: Vec<String> = h.memory().peek_inbox(10).into_iter().map(|c| c.title).collect();
    assert_eq!(after_err, ["Cache build artifacts", "Use cargo nextest"], "candidates must survive a failed dreaming turn");

    // Pass 2 returns unparseable text: candidates must still survive in inbox.jsonl.
    h.advance(3600);
    h.wait("curator attempt 2 ran", 15.0, |h| h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "curator").count() == 2);
    h.settle();
    let after_bad_json: Vec<String> = h.memory().peek_inbox(10).into_iter().map(|c| c.title).collect();
    assert_eq!(after_bad_json, ["Cache build artifacts", "Use cargo nextest"], "candidates must survive a malformed dreaming reply");

    // Pass 3 succeeds: accepted entry is committed and inbox.jsonl is drained.
    h.advance(3600);
    h.wait("dreaming succeeded on attempt 3", 15.0, |h| h.memory().read("reference.md").contains("Share sccache across builds."));
    h.wait("inbox drained after successful commit", 5.0, |h| h.memory().peek_inbox(10).is_empty());
}

#[test]
fn startup_dreaming_drains_leftover_inbox_without_waiting_an_hour() {
    let rules = json!([
        coord("run job", "Started.", json!([start("Worker", "do work")])),
        quiet_reports(),
        thread_rule("do work", json!([{"report": {"status": "done", "summary": "Done", "remember": [
            {"title": "Dev server port 9000", "kind": "reference", "content": "Dev server binds port 9000.", "explicit": false}
        ]}}])),
        {"when": {"role": "curator", "contains": "Dev server port 9000"}, "envelope": {"remember": [
            {"title": "Dev server port 9000", "kind": "reference", "content": "Dev server binds port 9000."}
        ]}},
    ]);
    let mut h = H::new("dream-startup", rules);
    h.send("run job please");
    h.wait("worker done", 20.0, |h| h.state("t-0001") == Some(Idle));
    h.settle();
    assert_eq!(h.memory().peek_inbox(10).len(), 1);
    assert_eq!(h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "curator").count(), 0);

    // Restart the hub without advancing the clock by an hour: startup sweep drains leftover inbox.
    h.restart();
    h.wait("startup dreaming consolidated leftover candidate", 15.0, |h| h.memory().read("reference.md").contains("Dev server binds port 9000."));
    h.wait("inbox drained on startup", 5.0, |h| h.memory().peek_inbox(10).is_empty());
}

#[test]
fn urgent_pitfall_rides_fast_path_while_dreaming_is_in_flight() {
    let rules = json!([
        coord("run job", "Started.", json!([start("Worker", "emit pitfall")])),
        {"when": {"role": "coordinator", "event": "thread_reports", "contains": "Hotfix pitfall"}, "envelope": {"say": "", "actions": [{"type": "remember", "title": "Hotfix pitfall", "content": "Avoid concurrent lock acquisition.", "kind": "pitfall"}]}},
        quiet_reports(),
        thread_rule("emit pitfall", json!([{"report": {"status": "done", "summary": "Done", "remember": [
            {"title": "Hotfix pitfall", "kind": "pitfall", "content": "Avoid concurrent lock acquisition.", "explicit": false}
        ]}}])),
        {"when": {"role": "curator", "contains": "Prior routine note"}, "delay_ms": 800, "envelope": {"remember": [
            {"title": "Prior routine note", "kind": "decision", "content": "Keep routine notes batched."}
        ]}},
    ]);
    let mut h = H::new("dream-concurrent-pitfall", rules);
    // Seed a routine candidate and trigger dreaming (delayed 800ms so it stays in flight).
    h.memory()
        .push_candidate(&loom_core::memory::Candidate {
            thread: "t-0000".into(),
            title: "Prior routine note".into(),
            kind: loom_core::memory::MemoryKind::Decision,
            content: "Keep routine notes batched.".into(),
            paths: Vec::new(),
            rejected_alternatives: Vec::new(),
            source: None,
            verified: None,
            ts: 1,
            ..Default::default()
        })
        .unwrap();
    h.advance(3600);
    h.wait("curator started", 10.0, |h| h.calls().into_iter().any(|c| c["env"]["LOOM_ROLE"] == "curator"));

    // While dreaming is in flight, a worker finishes and emits a new urgent pitfall.
    h.send("run job please");
    h.wait("worker done", 20.0, |h| h.state("t-0001") == Some(Idle));
    h.wait("urgent pitfall accepted on fast path", 15.0, |h| h.memory().read("pitfalls.md").contains("Avoid concurrent lock acquisition."));
    h.wait("routine decision committed by dreaming", 15.0, |h| h.memory().read("decisions.md").contains("Keep routine notes batched."));
    h.wait("inbox completely drained with no race", 5.0, |h| h.memory().peek_inbox(10).is_empty());
    assert!(
        h.coordinator_prompts().iter().any(|p| p.contains("<event type=\"thread_reports\">") && p.contains("Hotfix pitfall")),
        "new urgent pitfall must ride thread_reports even while dreaming is in flight"
    );
}

#[test]
fn hourly_dreaming_retries_after_in_flight_pitfall_turn_finishes() {
    let rules = json!([
        coord("run job", "Started.", json!([start("Worker", "emit both")])),
        {"when": {"role": "coordinator", "event": "thread_reports", "contains": "Slow pitfall"}, "delay_ms": 600, "envelope": {"say": "", "actions": [{"type": "remember", "title": "Slow pitfall", "content": "Needs slow check.", "kind": "pitfall"}]}},
        quiet_reports(),
        thread_rule("emit both", json!([{"report": {"status": "done", "summary": "Done", "remember": [
            {"title": "Slow pitfall", "kind": "pitfall", "content": "Needs slow check.", "explicit": false},
            {"title": "Deferred decision", "kind": "decision", "content": "Retry dreaming after pitfall turn.", "explicit": false}
        ]}}])),
        {"when": {"role": "curator", "contains": "Deferred decision"}, "envelope": {"remember": [
            {"title": "Deferred decision", "kind": "decision", "content": "Retry dreaming after pitfall turn."}
        ]}},
    ]);
    let mut h = H::new("dream-retry-after-pitfall", rules);
    h.send("run job please");
    h.wait("worker done", 20.0, |h| h.state("t-0001") == Some(Idle));
    // Wait until the delayed thread_reports turn carrying the urgent pitfall is in flight.
    h.wait("pitfall report turn started", 10.0, |h| {
        h.coordinator_prompts().iter().any(|p| p.contains("<event type=\"thread_reports\">") && p.contains("Slow pitfall"))
    });
    // Advance one hour while coord_holds_inbox is true; the hourly slot must defer and retry
    // as soon as the pitfall turn completes, without waiting another hour.
    h.advance(3600);
    h.wait("pitfall accepted", 15.0, |h| h.memory().read("pitfalls.md").contains("Needs slow check."));
    h.wait("deferred dreaming retried and committed", 15.0, |h| h.memory().read("decisions.md").contains("Retry dreaming after pitfall turn."));
    h.wait("inbox drained", 5.0, |h| h.memory().peek_inbox(10).is_empty());
}

#[test]
fn curation_maintains_subsystem_hubs_and_archives_dropped_entries() {
    let hub = "# Test Hygiene\n<!-- loom: hook=Cross-thread synthesis of test environment rules -->\n\nSynthesizes [Use UTC in tests](../pitfalls.md#use-utc-in-tests).\n";
    let giant_hub = format!("# Giant Hub\n\n{}", "x".repeat(loom_core::memory::HUB_MAX_CHARS + 50));
    let rules = json!([
        {"when": {"role": "curator"}, "envelope": {
            "ops": [
                {"op": "demote_archive", "file": "pitfalls.md", "title": "UTC note 199", "reason": "consolidated into hub"}
            ],
            "files": [
                {"file": "hubs/test-hygiene.md", "content": hub},
                {"file": "hubs/giant.md", "content": giant_hub},
                {"file": "hubs/../../escape.md", "content": "# Escape\n\nNope.\n"}
            ]
        }},
        coord("remember one more", "Saved.", json!([{"type": "remember", "file": "decisions.md", "title": "One more", "content": "Another decision.", "kind": "decision"}])),
    ]);
    let mut h = H::new("curate-hubs", rules);
    let mut big = String::from("# Pitfalls\n");
    for i in 0..200 {
        big.push_str(&format!("\n## UTC note {i}\n<!-- loom: kind=pitfall; hook=utc {i} -->\n\nTests need TZ=UTC ({i}).\n"));
    }
    h.cmd(Command::Memory { slug: "demo".into(), op: MemoryOp::SaveFile { file: "pitfalls.md".into(), text: big } });
    h.wait("the big file", 5.0, |h| h.memory().over_budget());
    h.send("remember one more thing");
    h.wait("hub written and entry archived by curation", 15.0, |h| {
        h.memory().hub_files() == vec!["test-hygiene.md"]
            && !h.memory().sections(loom_core::memory::ARCHIVE_FILE).is_empty()
            // The archive is written before the entry leaves its topic file.
            && !h.memory().read("pitfalls.md").contains("UTC note 199")
    });
    assert!(h.memory().read_hub("test-hygiene.md").contains("Use UTC in tests"));
    assert!(h.memory().index().contains("hubs/test-hygiene.md"));
    assert!(!h.memory().hub_files().iter().any(|f| f == "giant.md" || f == "escape.md"), "oversized and traversal hubs rejected");
    // Demoted section from pitfalls.md was archived and is discoverable by search.
    let archived_hits = h.memory().search("UTC note 199", 5);
    assert!(archived_hits.iter().any(|hit| hit.source == loom_core::memory::SearchSource::Archive), "{archived_hits:?}");
    // Settings > Memory (UiEvent::Memory) surfaces both the new hub and the archive file.
    h.wait("memory event includes hub and archive", 5.0, |h| {
        h.events.iter().rev().find_map(|e| {
            if let loom_core::hub::UiEvent::Memory { files, .. } = e {
                Some(
                    files.iter().any(|(f, _)| f == "hubs/test-hygiene.md")
                        && files.iter().any(|(f, _)| f == loom_core::memory::ARCHIVE_FILE || f == "archive/pitfalls.md"),
                )
            } else {
                None
            }
        }) == Some(true)
    });
}

#[test]
fn memory_curation_failure_is_logged_and_surfaced_never_discarded() {
    let rules = json!([
        {"when": {"role": "curator"}, "text": "not valid json at all"},
        coord("remember one more", "Saved.", json!([{"type": "remember", "file": "decisions.md", "title": "One more", "content": "Another decision.", "kind": "decision"}])),
    ]);
    let mut h = H::new("curate-fail", rules);
    let mut big = String::from("# Pitfalls\n");
    for i in 0..200 {
        big.push_str(&format!("\n## UTC note {i}\n<!-- loom: kind=pitfall; hook=utc {i} -->\n\nTests need TZ=UTC ({i}).\n"));
    }
    h.cmd(Command::Memory { slug: "demo".into(), op: MemoryOp::SaveFile { file: "pitfalls.md".into(), text: big.clone() } });
    h.wait("the big file", 5.0, |h| h.memory().over_budget());
    h.send("remember one more thing");
    h.wait("failure toast surfaced", 15.0, |h| h.toasts().iter().any(|t| t.contains("Memory curation failed")));
    let log = h.memory().curation_log();
    assert_eq!(log.len(), 1, "failed curation run must be logged");
    assert_eq!(log[0].status, "failed");
    assert!(log[0].error.as_deref().is_some_and(|e| e.contains("missing ops array")), "{:?}", log[0]);
    assert_eq!(h.memory().read("pitfalls.md"), big, "failed run must leave memory files untouched");
}

#[test]
fn memory_dreaming_surfaces_thread_status_for_stale_pending_entries_and_archives() {
    let ops = json!([
        {
            "op": "mark_verified",
            "file": "reference.md",
            "title": "Auth refactor (t-0001, pending)",
            "verified": "t-0001-verified",
            "hook": "Auth refactor verified",
            "content": "Verified against t-0001 thread status."
        },
        {
            "op": "demote_archive",
            "file": "pitfalls.md",
            "title": "UTC note 0",
            "reason": "historical note"
        }
    ]);
    let rules = json!([
        {"when": {"role": "curator"}, "envelope": {"ops": ops, "summary": "Verified stale t-0001 entry and archived old pitfall."}},
        coord("remember one more", "Saved.", json!([{"type": "remember", "file": "decisions.md", "title": "One more", "content": "Another decision.", "kind": "decision"}])),
    ]);
    let mut h = H::new("curate-ground-truth", rules);
    // Seed a stale `(t-0001, pending)` reference entry plus enough pitfalls to trigger curation.
    h.cmd(Command::Memory {
        slug: "demo".into(),
        op: MemoryOp::SaveFile {
            file: "reference.md".into(),
            text: "# Reference\n\n## Auth refactor (t-0001, pending)\n<!-- loom: kind=reference; hook=auth pending -->\n\nWaiting on t-0001 (pending).\n".into(),
        },
    });
    let mut big = String::from("# Pitfalls\n");
    for i in 0..200 {
        big.push_str(&format!("\n## UTC note {i}\n<!-- loom: kind=pitfall; hook=utc {i} -->\n\nTests need TZ=UTC ({i}).\n"));
    }
    h.cmd(Command::Memory { slug: "demo".into(), op: MemoryOp::SaveFile { file: "pitfalls.md".into(), text: big } });
    h.wait("over budget", 5.0, |h| h.memory().over_budget());
    h.send("remember one more thing");
    h.wait("verified and archived", 15.0, |h| {
        h.memory().sections("reference.md").iter().any(|s| s.verified.as_deref() == Some("t-0001-verified"))
            && h.memory().sections(loom_core::memory::ARCHIVE_FILE).iter().any(|s| s.title == "UTC note 0")
            && !h.memory().curation_log().is_empty()
    });
    let curator: Vec<_> = h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "curator").collect();
    assert_eq!(curator.len(), 1);
    let prompt = curator[0]["prompt"].as_str().unwrap_or("");
    assert!(prompt.contains("<thread_status>") && prompt.contains("t-0001:"), "thread_status lists t-0001: {prompt}");
    assert!(!h.memory().index().contains("UTC note 0"), "archived entry leaves MEMORY.md");
    let log = h.memory().curation_log();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].status, "ok");
    assert_eq!(log[0].ops_applied, 2);
}

#[test]
fn window_layout_and_the_open_project_are_remembered_across_launches() {
    let mut h = H::new("prefs", json!([]));
    let prefs = UiPrefs { last_project: Some("demo".into()), sidebar_width: 300.0, sidebar_open: false, sidebar_mode: Some(loom_core::model::SidebarMode::Collapsed), inspector_width: 420.0, inspector_open: true, welcomed: false, plan_seen: Default::default(), cards_seen: [("demo".to_owned(), 7)].into_iter().collect(), pinned: vec!["demo".into()], project_sort: loom_core::model::ProjectSort::Recent, terminal_height: 360.0, terminal_open: true, terminal_option_as_alt: loom_core::model::TerminalOptionAsAlt::Left, drafts: loom_core::model::Drafts { coordinator: "unsent words".into(), threads: [("demo".to_owned(), [("t-0001".to_owned(), "thread words".to_owned())].into_iter().collect())].into_iter().collect() }, surface_opens: [("review".to_owned(), 2)].into_iter().collect(), away_folded: [("demo".to_owned(), vec![5])].into_iter().collect(), last_seen_whats_new: Some("0.9".into()), onboarding_phase2_dismissed: false, onboarding_phase2_completed: Default::default(), palette_frecency: Default::default(), veridian_strand: true };
    h.cmd(Command::SaveUi(Box::new(prefs.clone())));
    h.wait("state.json", 5.0, |h| h.home.join("state.json").exists());
    h.restart();
    h.wait("prefs replayed at startup", 5.0, |h| h.events.iter().any(|e| matches!(e, loom_core::hub::UiEvent::UiPrefs(p) if p == &prefs)));
    let first = h.events.iter().position(|e| matches!(e, loom_core::hub::UiEvent::UiPrefs(_))).unwrap();
    let projects = h.events.iter().position(|e| matches!(e, loom_core::hub::UiEvent::Projects { .. })).unwrap();
    assert!(first < projects, "prefs arrive before the project list so the right project opens");
    // The sidebar can order and describe every project from launch: the list carries each
    // project's last activity, and each project's threads follow it unasked.
    assert!(h.events.iter().any(|e| matches!(e, loom_core::hub::UiEvent::Projects { activity, .. } if activity.get("demo").is_some_and(|t| *t > 0))));
    h.wait("the threads of a project nobody opened", 5.0, |h| h.events.iter().skip(projects).any(|e| matches!(e, loom_core::hub::UiEvent::Threads { slug, .. } if slug == "demo")));
    // A sort this build does not know (from a newer Loom) costs nothing else in state.json.
    let text = std::fs::read_to_string(h.home.join("state.json")).unwrap().replace("\"recent\"", "\"by_mood\"");
    let read: UiPrefs = serde_json::from_str(&text).unwrap();
    assert_eq!((read.project_sort, read.pinned.as_slice(), read.last_project.as_deref()), (loom_core::model::ProjectSort::Name, ["demo".to_owned()].as_slice(), Some("demo")));
}

#[test]
fn messages_sent_while_a_worktree_is_being_prepared_or_a_turn_runs_are_not_lost_or_doubled() {
    let rules = json!([
        coord("job", "Started.", json!([start("Job", "first message")])),
        quiet_reports(),
        thread_rule("first message", json!([{"text": "working ", "repeat": 40, "delay_ms": 10}, {"fs": {"write": "a.txt", "content": "a"}}, {"git_commit": "a"}, {"report": {"status": "done", "summary": "first done"}}])),
        thread_rule("second message", json!([{"sleep_ms": 300}, {"report": {"status": "done", "summary": "second done"}}])),
        thread_rule("third message", json!([{"report": {"status": "done", "summary": "third done"}}])),
    ]);
    let mut h = H::new("midturn", rules);
    h.send("a job please");
    // As soon as the thread exists (its worktree may still be being created), pile on.
    h.wait("thread exists", 10.0, |h| h.thread("t-0001").is_some());
    h.send_thread("t-0001", "second message");
    h.wait("first turn running", 10.0, |h| h.state("t-0001") == Some(Working) && h.thread("t-0001").unwrap().started);
    h.send_thread("t-0001", "third message");
    // pi folds messages sent while its run is in flight into that run: one turn handles all three.
    h.wait("all three handled", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.state.kind() == ReadyForReview && t.last_report == "third done"));
    let t = h.thread("t-0001").unwrap();
    assert_eq!(t.turns, 1);
    assert_eq!(h.thread_calls("t-0001").len(), 1, "one process, one worktree");
    let sent: Vec<(String, String)> = h.transcript("t-0001").into_iter().filter(|i| i.kind() == "user").map(|i| (i.text().to_owned(), i.status())).collect();
    assert_eq!(sent.len(), 3);
    assert!(sent.iter().all(|(_, s)| s == "sent"), "{sent:?}");
    let texts = h.thread_sent("t-0001");
    for m in ["first message", "second message", "third message"] {
        assert_eq!(texts.iter().filter(|s| s.contains(m)).count(), 1, "{m} reached pi once: {texts:?}");
    }
    assert!(!h.transcript("t-0001").iter().any(|i| i.kind() == "system" && i.text().contains("Could not")), "no workspace error from a double preparation");
}

#[test]
fn a_decision_card_is_answered_by_picking_an_option() {
    let card = json!({"status": "needs_input", "summary": "Collected strings", "question": "Which locales?", "options": [{"label": "The 12 launch locales", "description": "Ships this week"}, {"label": "All 31", "description": "Needs two more days"}], "recommended": 0});
    let rules = json!([coord("audit", "Started.", json!([start("Audit", "audit job")])), quiet_reports(), thread_rule("audit job", json!([{"report": card}]))]);
    let mut h = H::new("decision", rules);
    h.send("audit the copy");
    h.wait("waiting on you", 20.0, |h| h.state("t-0001") == Some(WaitingOnYou));
    let report = h.transcript("t-0001").into_iter().rev().find(|i| i.kind() == "report").unwrap();
    assert_eq!(report.options().len(), 2);
    assert_eq!(report.recommended(), Some(0));
    assert_eq!(report.question(), "Which locales?");
    assert_eq!(open_decision(&h.transcript("t-0001")).map(|i| i.n), Some(report.n));
    h.wait("the options reached the coordinator", 10.0, |h| h.coordinator_prompts().iter().any(|p| p.contains("1. The 12 launch locales: Ships this week (recommended)")));

    // A pick that names another card is refused; the real one goes to the thread as the user's answer.
    h.cmd(Command::AnswerDecision { slug: h.project().slug, tid: "t-0001".into(), n: report.n + 99, pick: 0 });
    h.cmd(Command::AnswerDecision { slug: h.project().slug, tid: "t-0001".into(), n: report.n, pick: 1 });
    h.wait("the answer was sent", 20.0, |h| h.transcript("t-0001").iter().any(|i| i.kind() == "user" && i.text() == "Picked option 2: All 31 (Needs two more days)"));
    h.wait("the thread took it", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2));
    let t = h.transcript("t-0001");
    assert_eq!(t.iter().find(|i| i.n == report.n).unwrap().picked(), Some(1));
    assert!(h.toasts().iter().any(|m| m.contains("no longer open")));
    // Answered: a second pick is refused, never sent twice.
    h.cmd(Command::AnswerDecision { slug: h.project().slug, tid: "t-0001".into(), n: report.n, pick: 0 });
    h.settle();
    assert_eq!(h.transcript("t-0001").iter().filter(|i| i.kind() == "user" && i.text().starts_with("Picked option")).count(), 1);
    // The conversation keeps one receipt of the pick, and the coordinator's reply is marked as a
    // thread report.
    let conv = h.conv();
    let receipts: Vec<_> = conv.iter().filter(|e| e.kind() == "decision_receipt").collect();
    assert_eq!(receipts.len(), 1, "{conv:?}");
    assert_eq!((receipts[0].thread(), receipts[0].text(), receipts[0].asked().as_str()), (Some("t-0001"), "All 31", "Which locales?"));
    assert!(conv.iter().any(|e| e.kind() == "coordinator" && e.event() == "user_message"), "{conv:?}");
}

#[test]
fn typing_an_answer_closes_a_decision_card() {
    let card = json!({"status": "needs_input", "summary": "s", "question": "Which DB?", "options": [{"label": "Postgres"}, {"label": "SQLite"}]});
    let rules = json!([coord("db", "Started.", json!([start("DB", "db job")])), quiet_reports(), thread_rule("db job", json!([{"report": card}]))]);
    let mut h = H::new("decisiontyped", rules);
    h.send("pick a db");
    h.wait("waiting on you", 20.0, |h| h.state("t-0001") == Some(WaitingOnYou));
    assert!(open_decision(&h.transcript("t-0001")).is_some());
    h.send_thread("t-0001", "Neither, use DuckDB");
    h.wait("the card closed", 20.0, |h| open_decision(&h.transcript("t-0001")).is_none());
}

#[test]
fn research_decision_stays_waiting_and_resolves_with_auto_start_and_no_extra_turn() {
    use loom_core::hub::DecisionOp;
    use loom_core::model::{DecisionLaunchMode, DecisionResolution};
    let card = json!({
        "status": "done",
        "summary": "Compared 3 Strand progress layouts",
        "question": "Which Strand layout(s) should we build?",
        "multi_select": true,
        "recommended": 1,
        "options": [
            {"label": "Option A", "description": "Segmented dots", "follow_up": {"title": "Impl Option A", "prompt": "Build Option A.", "kind": "research"}},
            {"label": "Option B", "description": "Floor edge", "follow_up": {"title": "Impl Option B", "prompt": "Build Option B.", "kind": "research"}},
            {"label": "Option C", "description": "Popover rail"}
        ],
        "suggest_threads": [
            {"title": "Impl Option A", "prompt": "Duplicate should not mirror to Coordinator", "kind": "research"},
            {"title": "Audit theme contrast ratios", "prompt": "Unrelated proactive idea stays visible in Coordinator.", "kind": "research"}
        ]
    });
    let start_research = json!({"type": "start_thread", "title": "Research Strand", "prompt": "research strand", "repo": null, "kind": "research"});
    let rules = json!([
        coord("research", "Started research.", json!([start_research])),
        quiet_reports(),
        thread_rule("research strand", json!([{"report": card}])),
        thread_rule("Build Option A.", json!([{"report": {"status": "done", "summary": "Built A"}}])),
        thread_rule("Build Option B.", json!([{"report": {"status": "done", "summary": "Built B"}}]))
    ]);
    let mut h = H::new("research_auto", rules);
    h.send("research strand options");
    // SG-1: even with status="done" and no git changes, research stays WaitingOnYou.
    h.wait("research waiting on decision", 20.0, |h| h.state("t-0001") == Some(WaitingOnYou));
    let report = h.transcript("t-0001").into_iter().rev().find(|i| i.kind() == "report").unwrap();
    assert_eq!(report.options().len(), 3);
    assert!(open_decision(&h.transcript("t-0001")).unwrap().multi_select);
    // SG-3: duplicate decision options are NOT mirrored, while unrelated proactive suggestions stay offered.
    let sug_cards: Vec<_> = h.conv().into_iter().filter(|e| e.kind() == "suggestions").collect();
    assert_eq!(sug_cards.len(), 1, "unrelated proactive suggestion should still reach Coordinator");
    if let loom_core::model::ConvBody::Suggestions(ref sc) = sug_cards[0].body {
        assert_eq!(sc.items.len(), 1);
        assert_eq!(sc.items[0].title, "Audit theme contrast ratios");
    }

    // Resolve with multi-choice AutoStart.
    h.cmd(Command::Decision { slug: h.project().slug, tid: "t-0001".into(), n: report.n, op: DecisionOp::Resolve { picks: vec![0, 1], launch: DecisionLaunchMode::AutoStart } });
    h.wait("research marked Done and 2 follow-ups spawned", 20.0, |h| {
        h.state("t-0001") == Some(Resolved) && h.threads().len() == 3
    });
    // Zero extra LLM turn on the research thread, and follow-ups persist spawned_from on ThreadMeta!
    assert_eq!(h.thread("t-0001").unwrap().turns, 1);
    assert_eq!(h.thread("t-0002").unwrap().spawned_from.as_deref(), Some("t-0001"));
    assert_eq!(h.thread("t-0003").unwrap().spawned_from.as_deref(), Some("t-0001"));
    // Idempotent double-resolve refuses and spawns zero extra threads.
    h.cmd(Command::Decision { slug: h.project().slug, tid: "t-0001".into(), n: report.n, op: DecisionOp::Resolve { picks: vec![0], launch: DecisionLaunchMode::AutoStart } });
    h.settle();
    assert_eq!(h.threads().len(), 3);
    let settled = h.transcript("t-0001").into_iter().find(|i| i.n == report.n).unwrap();
    assert!(matches!(settled.body, loom_core::model::Item::Report(ref r) if matches!(r.decision, Some(DecisionResolution::Chosen { ref picks, ref spawned, .. }) if picks == &[0, 1] && spawned.len() == 2)));
    // Coordinator receives a 1-line DecisionReceipt.
    let receipts: Vec<_> = h.conv().into_iter().filter(|e| e.kind() == "decision_receipt").collect();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].text(), "Option A + Option B");
}

#[test]
fn research_decision_staged_launch_dismiss_and_close_none() {
    use loom_core::hub::DecisionOp;
    use loom_core::model::{DecisionLaunchMode, DecisionResolution};
    let card = json!({
        "status": "done",
        "summary": "Modeled pricing tiers",
        "question": "Which tier(s) to draft?",
        "multi_select": true,
        "options": [
            {"label": "Pro + Team", "description": "Seats", "follow_up": {"title": "Draft Pro + Team", "prompt": "Draft Pro", "kind": "research"}},
            {"label": "Usage packs", "description": "Credits", "follow_up": {"title": "Draft Usage packs", "prompt": "Draft Usage", "kind": "research"}}
        ]
    });
    let card_none = json!({
        "status": "done",
        "summary": "Explored idea",
        "question": "Proceed?",
        "options": [
            {"label": "Yes", "description": "Build it"},
            {"label": "Revisit later", "description": "Park it"}
        ]
    });
    let start_a = json!({"type": "start_thread", "title": "Pricing research", "prompt": "pricing job", "repo": null, "kind": "research"});
    let start_b = json!({"type": "start_thread", "title": "Idea research", "prompt": "idea job", "repo": null, "kind": "research"});
    let rules = json!([
        coord("both", "Started.", json!([start_a, start_b])),
        quiet_reports(),
        thread_rule("pricing job", json!([{"report": card}])),
        thread_rule("idea job", json!([{"report": card_none}])),
        thread_rule("Draft Pro", json!([{"report": {"status": "done", "summary": "Drafted Pro"}}]))
    ]);
    let mut h = H::new("research_staged", rules);
    h.send("run both research threads");
    h.wait("both waiting on decision", 20.0, |h| h.state("t-0001") == Some(WaitingOnYou) && h.state("t-0002") == Some(WaitingOnYou));
    let n1 = h.transcript("t-0001").into_iter().rev().find(|i| i.kind() == "report").unwrap().n;
    let n2 = h.transcript("t-0002").into_iter().rev().find(|i| i.kind() == "report").unwrap().n;

    // 1. StageInline resolves t-0001 to Done with 0 threads spawned yet.
    h.cmd(Command::Decision { slug: h.project().slug, tid: "t-0001".into(), n: n1, op: DecisionOp::Resolve { picks: vec![0, 1], launch: DecisionLaunchMode::StageInline } });
    h.wait("t-0001 resolved staged", 20.0, |h| h.state("t-0001") == Some(Resolved));
    assert_eq!(h.threads().len(), 2, "staging spawns zero threads until explicit Start");
    assert_eq!(h.thread("t-0001").unwrap().turns, 1);

    // Back out of option 1 via DismissStaged, then start option 0 via StartStaged.
    h.cmd(Command::Decision { slug: h.project().slug, tid: "t-0001".into(), n: n1, op: DecisionOp::DismissStaged { option: 1 } });
    h.cmd(Command::Decision { slug: h.project().slug, tid: "t-0001".into(), n: n1, op: DecisionOp::StartStaged { option: None } });
    h.wait("only non-dismissed staged thread spawned", 20.0, |h| h.threads().len() == 3);
    assert_eq!(h.thread("t-0003").unwrap().title, "Draft Pro + Team");
    assert_eq!(h.thread("t-0003").unwrap().spawned_from.as_deref(), Some("t-0001"));
    // Repeating StartStaged when nothing remains toasts instead of failing silently.
    h.cmd(Command::Decision { slug: h.project().slug, tid: "t-0001".into(), n: n1, op: DecisionOp::StartStaged { option: None } });
    h.wait("no longer pending toast", 10.0, |h| h.toasts().iter().any(|m| m.contains("no longer pending")));

    // 2. CloseNone escape hatch resolves t-0002 to Done with 0 spawned threads and 0 extra turns.
    h.cmd(Command::Decision { slug: h.project().slug, tid: "t-0002".into(), n: n2, op: DecisionOp::CloseNone });
    h.wait("t-0002 closed without follow-up", 20.0, |h| h.state("t-0002") == Some(Resolved));
    assert_eq!(h.threads().len(), 3);
    assert_eq!(h.thread("t-0002").unwrap().turns, 1);
    let closed_item = h.transcript("t-0002").into_iter().find(|i| i.n == n2).unwrap();
    assert!(matches!(closed_item.body, loom_core::model::Item::Report(ref r) if r.decision == Some(DecisionResolution::ClosedNone)));
    assert!(h.conv().iter().any(|e| e.kind() == "decision_receipt" && e.thread() == Some("t-0002") && e.text() == "None · Closed without follow-up"));
}

#[test]
fn code_thread_with_unlanded_changes_returns_to_ready_for_review_after_decision() {
    use loom_core::hub::DecisionOp;
    use loom_core::model::DecisionLaunchMode;
    let card_follow = json!({
        "status": "done",
        "summary": "Landed core patch, pick follow-up",
        "question": "Which follow-up to run?",
        "options": [
            {"label": "Docs pass", "description": "Write docs", "follow_up": {"title": "Write docs", "prompt": "write docs", "kind": "research"}},
            {"label": "Perf pass", "description": "Benchmark", "follow_up": {"title": "Run perf", "prompt": "run perf", "kind": "research"}}
        ]
    });
    let card_clean = json!({
        "status": "done",
        "summary": "No code edits needed",
        "question": "Next step?",
        "options": [
            {"label": "Follow-up", "description": "Spawn research", "follow_up": {"title": "Extra research", "prompt": "extra research", "kind": "research"}},
            {"label": "Stop", "description": "Nothing else"}
        ]
    });
    let rules = json!([
        coord("two code", "Started.", json!([start("Code with diff", "dirty code"), start("Clean code", "clean code")])),
        quiet_reports(),
        thread_rule("dirty code", json!([{"fs": {"write": "change.txt", "content": "hi\n"}}, {"git_commit": "feat: add change"}, {"report": card_follow}])),
        thread_rule("clean code", json!([{"report": card_clean}])),
        thread_rule("write docs", json!([{"report": {"status": "done", "summary": "Docs done"}}]))
    ]);
    let mut h = H::new("code_decision_ready", rules);
    h.send("two code threads");
    h.wait("both waiting on decision", 20.0, |h| h.state("t-0001") == Some(WaitingOnYou) && h.state("t-0002") == Some(WaitingOnYou));
    let n1 = h.transcript("t-0001").into_iter().rev().find(|i| i.kind() == "report").unwrap().n;
    let n2 = h.transcript("t-0002").into_iter().rev().find(|i| i.kind() == "report").unwrap().n;

    // Code thread with unlanded commit must return to ReadyForReview (never Resolved/Done), while still spawning follow-up.
    h.cmd(Command::Decision { slug: h.project().slug, tid: "t-0001".into(), n: n1, op: DecisionOp::Resolve { picks: vec![0], launch: DecisionLaunchMode::AutoStart } });
    h.wait("unlanded code thread returns to ReadyForReview and spawns follow-up", 20.0, |h| {
        h.state("t-0001") == Some(ReadyForReview) && h.threads().len() == 3
    });
    assert_eq!(h.thread("t-0001").unwrap().git.ahead, 1);

    // Clean code thread with 0 unlanded changes resolves straight to Resolved (Done).
    h.cmd(Command::Decision { slug: h.project().slug, tid: "t-0002".into(), n: n2, op: DecisionOp::CloseNone });
    h.wait("clean code thread resolves to Done", 20.0, |h| h.state("t-0002") == Some(Resolved));
}

#[test]
fn research_needs_input_decision_steers_answer_to_worker_instead_of_closing() {
    use loom_core::hub::DecisionOp;
    use loom_core::model::DecisionLaunchMode;
    let card = json!({
        "status": "needs_input",
        "summary": "Need data sources before finishing",
        "question": "Which data sources should I analyze?",
        "multi_select": true,
        "options": [
            {"label": "Billing logs", "description": "Last 30 days"},
            {"label": "Support tickets", "description": "Tagged checkout"}
        ]
    });
    let start_research = json!({"type": "start_thread", "title": "Analyze churn", "prompt": "analyze churn", "repo": null, "kind": "research"});
    let rules = json!([
        coord("analyze", "Started.", json!([start_research])),
        quiet_reports(),
        thread_rule("analyze churn", json!([{"report": card}])),
        thread_rule("Picked options: Billing logs + Support tickets", json!([{"report": {"status": "done", "summary": "Analyzed both sources."}}]))
    ]);
    let mut h = H::new("research_needs_input", rules);
    h.send("analyze churn");
    h.wait("waiting on clarifying question", 20.0, |h| h.state("t-0001") == Some(WaitingOnYou));
    let report = h.transcript("t-0001").into_iter().rev().find(|i| i.kind() == "report").unwrap();
    // Resolving a needs_input research card without follow_ups must steer the pick to the worker (turn 2), NOT mark Done without delivering it.
    h.cmd(Command::Decision { slug: h.project().slug, tid: "t-0001".into(), n: report.n, op: DecisionOp::Resolve { picks: vec![0, 1], launch: DecisionLaunchMode::AutoStart } });
    h.wait("worker received picked options and completed turn 2", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2));
    assert!(h.transcript("t-0001").iter().any(|i| i.kind() == "user" && i.text() == "Picked options: Billing logs + Support tickets"));
}

#[test]
fn a_partial_worktree_folder_is_recovered_without_losing_the_branch() {
    let rules = json!([coord("work", "Started.", json!([start("Job", "do job")])), quiet_reports(), thread_rule("do job", work_script("j.txt", "Job done"))]);
    let mut h = H::new("ensure_wt", rules);
    h.send("some work");
    h.wait("ready", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let t = h.thread("t-0001").unwrap();
    let (wt, branch, oid) = (std::path::PathBuf::from(&t.cwd), t.branch().map(str::to_owned).unwrap(), t.base_oid().map(str::to_owned).unwrap());
    // A valid worktree is reused as is.
    assert_eq!(loom_core::git::ensure_worktree(&h.repo, &branch, &wt, &oid).unwrap(), loom_core::git::WorktreeReady::Reused);
    // A crash left only a broken `.git` file in the folder: it is cleared and recreated on the same branch.
    for e in std::fs::read_dir(&wt).unwrap() {
        let p = e.unwrap().path();
        if p.file_name().unwrap() != ".git" {
            if p.is_dir() { std::fs::remove_dir_all(&p).unwrap() } else { std::fs::remove_file(&p).unwrap() }
        }
    }
    std::fs::write(wt.join(".git"), "gitdir: /nonexistent\n").unwrap();
    assert_eq!(loom_core::git::ensure_worktree(&h.repo, &branch, &wt, &oid).unwrap(), loom_core::git::WorktreeReady::Created);
    assert!(wt.join("j.txt").exists(), "the branch's committed work is checked out again");
    assert_eq!(git(&wt, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(), branch);
    // Unrelated files are refused with the path and the next step.
    let other = h.home.join("not-a-worktree");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("mine.txt"), "keep").unwrap();
    let err = loom_core::git::ensure_worktree(&h.repo, "loom/other", &other, &oid).unwrap_err().to_string();
    assert!(err.contains("not-a-worktree") && err.contains("Next step"), "{err}");
    assert!(other.join("mine.txt").exists());
}

#[test]
fn raw_cli_stdout_is_archived_per_thread_and_appended_after_a_restart() {
    let rules = json!([
        coord("start both", "Started.", json!([
            {"type": "start_thread", "title": "Raw one", "prompt": "first job", "repo": "demo"},
            {"type": "start_thread", "title": "Raw two", "prompt": "second job", "repo": "demo"}
        ])),
        quiet_reports(),
        thread_rule("first job", json!([{"text": "RAW_PI_ONE"}, {"report": {"summary": "Done one", "status": "done"}}])),
        thread_rule("first again", json!([{"text": "RAW_PI_AGAIN"}, {"report": {"summary": "Done again", "status": "done"}}])),
        thread_rule("second job", json!([{"text": "RAW_PI_TWO"}, {"report": {"summary": "Done two", "status": "done"}}])),
    ]);
    let mut h = H::new("raw_archive", rules);
    h.send("start both");
    h.wait("both threads ran", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1) && h.thread("t-0002").is_some_and(|t| t.turns == 1));

    let raw1 = h.store.raw_log_path("demo", "t-0001");
    let raw2 = h.store.raw_log_path("demo", "t-0002");
    let c1 = std::fs::read_to_string(&raw1).expect("t-0001 raw.jsonl exists");
    let p1 = std::fs::read_to_string(&raw2).expect("t-0002 raw.jsonl exists");
    assert!(c1.contains("RAW_PI_ONE") && c1.contains("\"type\":\"agent_end\"") && !c1.contains("RAW_PI_TWO"), "{c1}");
    assert!(p1.contains("RAW_PI_TWO") && p1.contains("\"type\":\"agent_end\"") && !p1.contains("RAW_PI_ONE"), "{p1}");
    for line in c1.lines().chain(p1.lines()) {
        assert!(serde_json::from_str::<serde_json::Value>(line).is_ok(), "raw line is valid JSON: {line}");
    }

    // Resuming after a hub restart appends to the same raw.jsonl instead of overwriting it.
    let before_lines = c1.lines().count();
    h.restart();
    h.send_thread("t-0001", "first again");
    h.wait("second turn done", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2));
    let c2 = std::fs::read_to_string(&raw1).unwrap();
    assert!(c2.lines().count() > before_lines);
    assert!(c2.contains("RAW_PI_ONE") && c2.contains("RAW_PI_AGAIN"), "{c2}");
}

#[test]
fn raw_cli_logs_are_removed_thirty_days_after_done() {
    let rules = json!([
        coord("build", "Started.", json!([start("Build it", "turn one")])),
        quiet_reports(),
        thread_rule("turn one", work_script("a.txt", "Did turn one")),
    ]);
    let mut h = H::new("raw_gc", rules);
    h.send("build it");
    h.wait("ready", 30.0, |h| h.state("t-0001") == Some(ReadyForReview));
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("merged", 15.0, |h| h.state("t-0001") == Some(Resolved));

    let raw = h.store.raw_log_path("demo", "t-0001");
    let backup = loom_engine::archive::RawArchive::backup_path(&raw);
    assert!(raw.exists(), "raw.jsonl exists after the thread runs");
    std::fs::write(&backup, "{\"rotated\":true}\n").unwrap();

    // 29 days Done: hourly sweep keeps the raw logs.
    h.advance(29 * 86_400);
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(raw.exists() && backup.exists(), "kept until 30 days after Done");

    // Past 30 days Done: hourly sweep removes raw.jsonl and raw.jsonl.1, keeping transcript.jsonl.
    h.advance(2 * 86_400);
    h.wait("raw logs collected", 10.0, |_| !raw.exists() && !backup.exists());
    assert!(h.store.transcript_path("demo", "t-0001").exists(), "normalized transcript is kept");
}

#[cfg(test)]
/// A Cargo 1.100 style build in `worktree/target`: one crate whose metadata names `rustc`, and
/// Cargo's lock files.
fn fake_cargo_build(worktree: &std::path::Path, rustc: &str) {
    let out = worktree.join("target/debug/build/serde/0123456789abcdef/out");
    std::fs::create_dir_all(&out).expect("create fake cargo build out dir");
    let mut rmeta = b"rust\0\0\0\x0b".to_vec();
    rmeta.extend_from_slice(&[0u8; 32]);
    rmeta.push(rustc.len() as u8);
    rmeta.extend_from_slice(rustc.as_bytes());
    rmeta.extend_from_slice(&[0xc1, 0x02]);
    std::fs::write(out.join("libserde-0123456789abcdef.rmeta"), rmeta).expect("write fake .rmeta");
    std::fs::write(out.join("libserde-0123456789abcdef.rlib"), vec![7u8; 64 * 1024]).expect("write fake .rlib");
    for lock in [".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"] {
        std::fs::write(worktree.join("target/debug").join(lock), "").expect("write fake cargo lockfile");
    }
}

#[test]
fn done_threads_lose_their_build_output_and_new_worktrees_reuse_the_newest_build() {
    let rules = json!([
        coord("build it", "Started.", json!([start("Build it", "turn one")])),
        coord("next one", "Started.", json!([start("Next", "turn two")])),
        quiet_reports(),
        thread_rule("turn one", work_script("a.txt", "Did turn one")),
        thread_rule("turn two", work_script("b.txt", "Did turn two")),
    ]);
    let mut h = H::new("build-folders", rules);
    // A Rust repository that ignores its build folder.
    std::fs::write(h.repo.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
    std::fs::write(h.repo.join(".gitignore"), "/target\n").unwrap();
    git(&h.repo, &["add", "-A"]);
    git(&h.repo, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "rust"]);
    // The project keeps its worktrees in its own folder: its seeds go there too, not in the Loom folder.
    let own = h.home.parent().unwrap().join("project-worktrees");
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::WorktreeRoot(Some(own.to_string_lossy().into_owned())) });
    h.wait("the project's own worktree folder", 5.0, |h| h.project().worktree_root.is_some());
    let seeds = own.join(".loom/seeds/demo/demo");
    let log = h.home.join("run/builds.jsonl");
    let rustc = loom_core::builds::current_rustc(&h.repo, &[]);
    // Clones need APFS and a rustc to compare with.
    let reuse = cfg!(target_os = "macos") && rustc.is_some();

    h.send("build it");
    h.wait("ready", 30.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let wt1 = std::path::PathBuf::from(h.thread("t-0001").unwrap().cwd);
    assert!(wt1.starts_with(own.join("demo")), "worktree at {}", wt1.display());
    fake_cargo_build(&wt1, rustc.as_deref().unwrap_or("rustc 1.0.0 (abc 2020-01-01)"));
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("merged", 15.0, |h| h.state("t-0001") == Some(Resolved));

    // An hour on, the done thread's build becomes the seed; it is not due for clean-up yet.
    h.advance(3_700);
    if reuse {
        h.wait("the seed", 10.0, |_| seeds.join("seed.json").exists());
        assert!(seeds.join("target/debug/build/serde/0123456789abcdef/out/libserde-0123456789abcdef.rlib").is_file());
    }
    assert!(wt1.join("target/debug").is_dir(), "not due for a day");

    // A new thread's worktree starts from a clone of it, and says so.
    h.send("next one");
    h.wait("second ready", 30.0, |h| h.state("t-0002") == Some(ReadyForReview));
    let wt2 = std::path::PathBuf::from(h.thread("t-0002").unwrap().cwd);
    if reuse {
        assert_eq!(std::fs::read(wt2.join("target/debug/build/serde/0123456789abcdef/out/libserde-0123456789abcdef.rlib")).unwrap().len(), 64 * 1024);
        assert!(h.transcript("t-0002").iter().any(|i| i.kind() == "system" && i.text().starts_with("Reused the build of Build it:")), "{:?}", h.transcript("t-0002"));
    }

    // A day after the merge, the first thread's build output goes; its work stays.
    h.advance(86_400);
    h.wait("cleaned up", 10.0, |_| !wt1.join("target").exists());
    assert!(wt1.join("a.txt").is_file() && wt1.join("Cargo.toml").is_file(), "tracked files stay");
    assert!(git(&h.repo, &["branch", "--list", "loom/demo/*"]).contains("t-0001"), "the branch stays");
    h.wait("the receipt", 5.0, |h| h.toasts().iter().any(|t| t.to_lowercase().contains("removed build output from 1 done thread")));
    assert!(wt2.join("target").is_dir() == reuse, "a thread that is not done keeps its build");
    assert!(!h.home.parent().unwrap().join("worktrees/.loom/seeds/demo").exists(), "no seed in the Loom folder");
    let logged = std::fs::read_to_string(&log).unwrap();
    assert!(logged.contains("\"t-0001\"") && logged.contains("\"target\""), "{logged}");

    // Never: a done thread keeps its build output.
    // Bump `.cargo-lock` mtime (as in `builds.rs`) so fast runs do not tie `wt1`'s whole-second freshness.
    fake_cargo_build(&wt2, rustc.as_deref().unwrap_or("rustc 1.0.0 (abc 2020-01-01)"));
    let newer = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
    std::fs::File::options().write(true).open(wt2.join("target/debug/.cargo-lock")).unwrap().set_modified(newer).unwrap();
    h.cmd(Command::UpdateConfig(loom_core::hub::ConfigEdit::BuildCleanup(BuildCleanup::Never)));
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0002".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("second merged", 15.0, |h| h.state("t-0002") == Some(Resolved));
    h.advance(8 * 86_400);
    if reuse {
        // The sweep ran: the newer build became the seed.
        h.wait("the newer seed", 10.0, |_| loom_core::builds::read_seed(&seeds).is_some_and(|s| s.from == "t-0002"));
    } else {
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    assert!(wt2.join("target/debug").is_dir(), "kept with clean-up set to Never");
}

#[test]
fn a_turn_that_skips_existing_tests_is_flagged_once_to_the_thread_and_the_coordinator() {
    let rules = json!([
        coord("skip it", "Started.", json!([start("Flaky", "job skip test")])),
        quiet_reports(),
        thread_rule("job skip test", json!([
            {"fs": {"write": "tests/api.rs", "content": "#[test]\n#[ignore]\nfn works() {}\n"}},
            {"git_commit": "skip the flaky test"},
            {"report": {"status": "done", "summary": "Fixed the build"}}
        ])),
        thread_rule("one more thing", json!([
            {"fs": {"write": "notes.txt", "content": "more\n"}},
            {"report": {"status": "done", "summary": "Added notes"}}
        ])),
    ]);
    let mut h = H::new("silenced-tests", rules);
    // A test that exists at the thread's base.
    std::fs::create_dir_all(h.repo.join("tests")).unwrap();
    std::fs::write(h.repo.join("tests/api.rs"), "#[test]\nfn works() {}\n").unwrap();
    git(&h.repo, &["add", "-A"]);
    git(&h.repo, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "tests"]);
    h.send("skip it");
    h.wait("turn done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state.kind() == ReadyForReview));
    let t = h.thread("t-0001").unwrap();
    assert_eq!(t.silenced_tests, vec!["tests/api.rs: #[ignore]".to_owned()]);
    let notes: Vec<_> = h.transcript("t-0001").into_iter().filter(|i| i.detail() == "silenced_tests").collect();
    assert_eq!(notes.len(), 1, "one note in the thread");
    assert!(notes[0].text().contains("`tests/api.rs: #[ignore]`"), "{}", notes[0].text());
    h.wait("coordinator told", 15.0, |h| h.coordinator_prompts().iter().any(|p| p.contains("skipped tests that already existed") && p.contains("tests/api.rs: #[ignore]")));

    // A later turn that adds no new skip does not repeat the note.
    h.send_thread("t-0001", "one more thing");
    h.wait("second turn done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state.kind() == ReadyForReview));
    assert_eq!(h.transcript("t-0001").iter().filter(|i| i.detail() == "silenced_tests").count(), 1, "not repeated");
    assert_eq!(h.thread("t-0001").unwrap().silenced_tests.len(), 1, "still remembered");
}

#[test]
fn thread_report_memories_auto_populate_source_for_explicit_and_accepted_candidates() {
    let rules = json!([
        coord("run mem job", "Started.", json!([start("Mem job", "job populate provenance")])),
        coord("Memory candidates proposed by threads", "", json!([{
            "type": "remember",
            "file": "pitfalls.md",
            "title": "Candidate pitfall",
            "hook": "accepted from thread report",
            "content": "Watch out for candidate pitfalls.",
            "kind": "pitfall"
        }])),
        quiet_reports(),
        thread_rule("job populate provenance", json!([
            {"report": {
                "status": "done",
                "summary": "Recorded memories",
                "remember": [
                    {
                        "title": "Explicit decision",
                        "kind": "decision",
                        "content": "Recorded immediately with thread provenance.",
                        "explicit": true
                    },
                    {
                        "title": "Candidate pitfall",
                        "kind": "pitfall",
                        "content": "Watch out for candidate pitfalls.",
                        "verified": "2026-04-12",
                        "explicit": false
                    }
                ]
            }}
        ])),
    ]);
    let mut h = H::new("memory-provenance", rules);
    h.send("run mem job");
    h.wait("both memories saved", 20.0, |h| {
        let m = h.memory();
        m.sections("decisions.md").iter().any(|s| s.title == "Explicit decision")
            && m.sections("pitfalls.md").iter().any(|s| s.title == "Candidate pitfall")
    });
    let m = h.memory();
    let explicit = m.sections("decisions.md").into_iter().find(|s| s.title == "Explicit decision").unwrap();
    assert_eq!(explicit.source.as_deref(), Some("t-0001"));
    let accepted = m.sections("pitfalls.md").into_iter().find(|s| s.title == "Candidate pitfall").unwrap();
    assert_eq!(accepted.source.as_deref(), Some("t-0001"));
    assert_eq!(accepted.verified.as_deref(), Some("2026-04-12"));
}

#[test]
fn dreaming_routine_candidate_acceptance_preserves_source_and_verified() {
    let rules = json!([
        coord("run routine mem job", "Started.", json!([start("Routine job", "job routine candidate")])),
        quiet_reports(),
        thread_rule("job routine candidate", json!([
            {"report": {
                "status": "done",
                "summary": "Proposed routine decision",
                "remember": [
                    {
                        "title": "Routine dreamed decision",
                        "kind": "decision",
                        "content": "Consolidated by offline dreaming.",
                        "verified": "2026-04-12",
                        "explicit": false
                    }
                ]
            }}
        ])),
        {"when": {"role": "curator", "contains": "Routine dreamed decision"}, "envelope": {"remember": [
            {"title": "Routine dreamed decision", "kind": "decision", "content": "Consolidated by offline dreaming."}
        ]}},
    ]);
    let mut h = H::new("dream-routine-provenance", rules);
    h.send("run routine mem job");
    h.wait("worker done", 20.0, |h| h.state("t-0001") == Some(Idle));
    // Trigger offline dreaming for the routine candidate.
    h.advance(3600);
    h.wait("routine candidate dreamed", 20.0, |h| {
        h.memory().sections("decisions.md").iter().any(|s| s.title == "Routine dreamed decision")
    });
    h.wait("inbox drained", 5.0, |h| h.memory().peek_inbox(10).is_empty());
    let sec = h.memory().sections("decisions.md").into_iter().find(|s| s.title == "Routine dreamed decision").unwrap();
    assert_eq!(sec.source.as_deref(), Some("t-0001"));
    assert_eq!(sec.verified.as_deref(), Some("2026-04-12"));
}

#[cfg(target_os = "macos")]
#[test]
fn worktree_process_inspection_finds_listening_port_and_cwd_holder() {
    use loom_core::procs::{ProcessTable, holder_sentence, listening_tcp_ports};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let my_ports = listening_tcp_ports(std::process::id() as i32);
    assert!(my_ports.contains(&port), "expected bound port {port} in {my_ports:?}");
    drop(listener);

    let dir = temp_dir("proc-inspect-holder");
    let sub = dir.join("crates/demo");
    std::fs::create_dir_all(&sub).unwrap();
    let mut child = std::process::Command::new("/bin/sleep").arg("30").current_dir(&sub).spawn().unwrap();
    let child_pid = child.id() as i32;
    let table = ProcessTable::capture().expect("proc_listallpids available");
    let holders = table.holders_of(&dir);
    let _ = child.kill();
    let _ = child.wait();

    let found = holders.iter().find(|h| h.pid == child_pid).expect("sleep child should hold dir");
    assert_eq!(found.name, "sleep");
    assert!(!found.idle_shell);
    assert_eq!(found.relative_cwd.as_deref(), Some(std::path::Path::new("crates/demo")));
    let sentence = holder_sentence("this worktree", std::slice::from_ref(found)).unwrap();
    assert!(sentence.contains("sleep") && sentence.contains("crates/demo") && sentence.ends_with("is using this worktree."), "{sentence}");
}

#[cfg(target_os = "macos")]
#[test]
fn delete_refuses_worktree_removal_with_holder_sentence_when_process_holds_it() {
    let rules = json!([coord("work", "Started.", json!([start("Held job", "do held job")])), quiet_reports(), thread_rule("do held job", work_script("h.txt", "Held done"))]);
    let mut h = H::new("delete-held", rules);
    h.send("some work");
    h.wait("ready", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let wt = std::path::PathBuf::from(h.thread("t-0001").unwrap().cwd);
    let mut child = std::process::Command::new("/bin/sleep").arg("30").current_dir(&wt).spawn().unwrap();

    h.cmd(Command::Delete { slug: "demo".into(), remove_worktrees: true, skip_teardown: false });
    h.wait("deleted", 5.0, |h| !h.home.join("projects/demo").exists());

    let _ = child.kill();
    let _ = child.wait();

    assert!(wt.exists(), "held worktree must not be removed");
    let manifest_path = std::fs::read_dir(h.home.join("deleted")).unwrap().next().unwrap().unwrap().path();
    let manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(manifest_path).unwrap()).unwrap();
    let entry = &manifest["threads"][0];
    assert_eq!(entry["worktree_kept"], serde_json::Value::Bool(true));
    let reason = entry["kept_reason"].as_str().expect("kept_reason recorded");
    assert!(reason.contains("sleep") && reason.contains("is using this worktree."), "{reason}");
}

#[test]
fn idle_prompt_helpers_do_not_mark_shell_as_busy() {
    use loom_core::procs::{ProcEntry, ProcessTable};
    use std::path::{Path, PathBuf};

    let e = |pid, ppid, pgid, tpgid, name: &str, exe: &str, cwd: &str, ports: &[u16]| ProcEntry {
        pid,
        ppid,
        pgid,
        tpgid,
        start_time: None,
        name: name.into(),
        exe: Some(PathBuf::from(exe)),
        cwd: Some(PathBuf::from(cwd)),
        listening_ports: Some(ports.to_vec()),
    };

    let table = ProcessTable::from_entries(vec![
        e(10, 1, 10, 0, "loom", "/Applications/Loom.app/Contents/MacOS/loom", "/", &[]),
        // Idle interactive zsh with powerlevel10k gitstatusd, ssh-agent, and a zsh-async worker subshell.
        e(100, 10, 100, 100, "-zsh", "/bin/zsh", "/w/t-0001", &[]),
        e(101, 100, 101, 100, "gitstatusd-darwin-arm64", "/Users/u/.cache/gitstatus/gitstatusd-darwin-arm64", "/", &[]),
        e(102, 100, 102, 100, "ssh-agent", "/usr/bin/ssh-agent", "/", &[]),
        e(103, 100, 103, 100, "zsh", "/bin/zsh", "/", &[]),
        // Second shell with gitstatusd AND a real background dev server listening on port 5173.
        e(200, 10, 200, 200, "-zsh", "/bin/zsh", "/w/t-0002", &[]),
        e(201, 200, 201, 200, "gitstatusd-darwin-arm64", "/Users/u/.cache/gitstatus/gitstatusd-darwin-arm64", "/", &[]),
        e(202, 200, 202, 200, "node", "/opt/homebrew/bin/node", "/w/t-0002", &[5173]),
    ]);

    assert_eq!(table.active_command(100), None, "prompt helpers must not mark idle shell busy");
    let h1 = table.holders_of(Path::new("/w/t-0001"));
    assert_eq!(h1.len(), 1);
    assert!(h1[0].idle_shell, "zsh with only prompt helpers is an idle shell");
    assert!(table.is_descendant_of(100, 10));
    assert!(!table.is_descendant_of(100, 999));

    let cmd = table.active_command(200).expect("real background node server must still be detected");
    assert_eq!(cmd.label(), "node (port 5173)");
    let h2 = table.holders_of(Path::new("/w/t-0002"));
    let zsh2 = h2.iter().find(|h| h.pid == 200).unwrap();
    assert!(!zsh2.idle_shell);
}

#[cfg(target_os = "macos")]
#[test]
fn delete_removes_worktree_held_only_by_looms_own_idle_shell() {
    let rules = json!([coord("work", "Started.", json!([start("Own shell job", "do own shell job")])), quiet_reports(), thread_rule("do own shell job", work_script("s.txt", "Shell done"))]);
    let mut h = H::new("delete-own-idle-shell", rules);
    h.send("some work");
    h.wait("ready", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let wt = std::path::PathBuf::from(h.thread("t-0001").unwrap().cwd);
    // Spawn an idle shell as a direct child of this (Loom) process, mimicking a Loom terminal pane.
    let mut shell = std::process::Command::new("/bin/sh")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .current_dir(&wt)
        .spawn()
        .unwrap();

    h.cmd(Command::Delete { slug: "demo".into(), remove_worktrees: true, skip_teardown: false });
    h.wait("deleted", 5.0, |h| !h.home.join("projects/demo").exists());

    let _ = shell.kill();
    let _ = shell.wait();

    assert!(!wt.exists(), "worktree held only by Loom's own idle shell must still be removed");
}

#[test]
fn shutdown_waits_for_in_flight_project_delete() {
    let rules = json!([coord("work", "Started.", json!([start("Shutdown delete", "do shutdown delete")])), quiet_reports(), thread_rule("do shutdown delete", work_script("sd.txt", "Done"))]);
    let mut h = H::new("delete-shutdown-join", rules);
    h.send("some work");
    h.wait("ready", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let wt = std::path::PathBuf::from(h.thread("t-0001").unwrap().cwd);
    let home = h.home.clone();

    // Send Delete and immediately shut down the hub without waiting: stop_everything() must join
    // the in-flight loom-delete thread so no partial delete is left behind.
    h.cmd(Command::Delete { slug: "demo".into(), remove_worktrees: true, skip_teardown: false });
    drop(h);

    assert!(!home.join("projects/demo").exists(), "project folder must be fully removed before shutdown returns");
    assert!(!wt.exists(), "clean worktree must be removed before shutdown returns");
    assert!(std::fs::read_dir(home.join("deleted")).unwrap().next().is_some(), "recovery manifest must be written before shutdown returns");
}

#[test]
fn btw_runs_read_only_isolated_from_conversation_dispatch_and_active_coordinator() {
    let rules = json!([
        {"when": {"role": "btw"}, "envelope": {"answer": "The project cap is 2 threads; no actions were run."}},
        {"when": {"role": "coordinator", "contains": "slow main turn"}, "delta_ms": 60, "envelope": {"say": "Main coordinator turn finished.", "actions": []}},
    ]);
    let mut h = H::new("p5b-btw", rules);
    // Clear project goal to prove /btw NEVER calls adopt_goal.
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Goal(String::new()) });
    h.wait("goal cleared", 5.0, |h| h.project().goal.is_empty());

    // 1. Run /btw while project goal is empty and conversation is empty.
    h.cmd(Command::Btw { slug: "demo".into(), op: BtwOp::Ask("What is the thread cap?".into()) });
    h.wait("btw answered", 15.0, |h| {
        h.events.iter().any(|e| matches!(e, UiEvent::BtwState { slug, busy: false, answer, error: None, .. } if slug == "demo" && answer.contains("cap is 2")))
    });
    assert!(h.project().goal.is_empty(), "/btw must never call adopt_goal");
    assert!(h.store.conversation("demo").is_empty(), "/btw must never write conversation.jsonl");
    assert!(!h.store.project_dir("demo").join("dispatch.jsonl").exists(), "/btw must never write dispatch.jsonl");

    // Usage booked with scope == "btw".
    let usage = h.store.usage("demo");
    assert!(usage.iter().any(|u| u.scope == "btw"), "usage.jsonl must record scope=\"btw\": {usage:?}");

    // Verify engine spec: read-only tools, structured schema, and LOOM_ROLE=btw.
    let btw_calls: Vec<_> = h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "btw").collect();
    assert_eq!(btw_calls.len(), 1);
    assert_eq!(btw_calls[0]["structured"].as_bool(), Some(true));
    let tools = btw_calls[0]["tools"].as_str().unwrap_or("");
    assert!(tools.contains("read") && tools.contains("grep") && tools.contains("find"), "btw gets read-only tools: {tools}");
    assert!(!tools.contains("bash") && !tools.contains("edit") && !tools.contains("write"), "btw must not get mutating tools: {tools}");

    // 2. Run /btw while a main Coordinator turn (`p.coord`) is active: must NOT preempt `p.coord`.
    let mark = h.events.len();
    h.send("slow main turn");
    h.wait("coordinator busy", 10.0, |h| {
        h.events[mark..].iter().any(|e| matches!(e, UiEvent::CoordState { busy: true, .. }))
    });
    let btw_mark = h.events.len();
    h.cmd(Command::Btw { slug: "demo".into(), op: BtwOp::Ask("Quick side check while busy?".into()) });
    h.wait("both btw and main coordinator finished cleanly", 20.0, |h| {
        let btw_done = h.events[btw_mark..].iter().any(|e| matches!(e, UiEvent::BtwState { busy: false, answer, error: None, .. } if answer.contains("cap is 2")));
        let main_done = h.conv_has("coordinator", "Main coordinator turn finished.");
        btw_done && main_done
    });
    // Only the main user message and main coordinator reply exist in conversation.jsonl (zero /btw text).
    let conv = h.store.conversation("demo");
    assert_eq!(conv.len(), 2, "only main turn entries in conversation.jsonl: {conv:?}");
    assert!(conv.iter().all(|e| !e.text().contains("Quick side check") && !e.text().contains("What is the thread cap")));
}

fn improve_rules() -> serde_json::Value {
    json!([
        {"when": {"role": "improve", "contains": "cancel me"}, "delta_ms": 200, "envelope": {"findings": ["slow"], "improved_prompt": "too late"}},
        {"when": {"role": "improve"}, "envelope": {
            "findings": ["Top-pro gap: inspect runtime failures.", "Rawest material: compose.rs.", "Method: headless tests.", "External proof: cargo test passes."],
            "improved_prompt": "Inspect compose.rs failure paths, add headless tests, and verify with cargo test -p loom-app."
        }},
        coord("start thread", "Started.", json!([start("Composer work", "initial task")])),
        quiet_reports(),
        thread_rule("initial task", json!([{"report": {"status": "done", "summary": "Initial turn done"}}])),
    ])
}

#[test]
fn prompt_improvement_coordinator_runs_read_only_and_cancels() {
    use loom_core::improve::ImprovePhase;
    let mut h = H::new("p5c-improve-coord", improve_rules());
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Goal(String::new()) });
    h.wait("goal cleared", 5.0, |h| h.project().goal.is_empty());

    let err_mark = h.events.len();
    h.cmd(Command::ImprovePrompt { slug: "demo".into(), op: ImproveOp::Run { target: Target::Coordinator, draft: String::new() } });
    h.wait("empty improve fails gracefully", 5.0, |h| {
        h.events[err_mark..].iter().any(|e| matches!(e, UiEvent::ImproveState { target: Target::Coordinator, state: ImprovePhase::Failed { error }, .. } if error.contains("Give me a prompt")))
    });
    assert!(h.calls().is_empty(), "empty improve must not spawn a child process");

    let coord_mark = h.events.len();
    h.cmd(Command::ImprovePrompt { slug: "demo".into(), op: ImproveOp::Run { target: Target::Coordinator, draft: "make composer errors clearer".into() } });
    h.wait("coordinator improve ready", 15.0, |h| {
        h.events[coord_mark..].iter().any(|e| matches!(e, UiEvent::ImproveState { target: Target::Coordinator, state: ImprovePhase::Ready { improved, findings, .. }, .. } if findings.len() == 4 && improved.contains("compose.rs")))
    });
    assert!(h.project().goal.is_empty() && h.store.conversation("demo").is_empty() && !h.store.project_dir("demo").join("dispatch.jsonl").exists());
    assert!(h.store.usage("demo").iter().any(|u| u.scope == "improve"));
    let call = h.calls().into_iter().find(|c| c["env"]["LOOM_ROLE"] == "improve").expect("improve call logged");
    assert_eq!(call["structured"].as_bool(), Some(true));
    let tools = call["tools"].as_str().unwrap_or("");
    assert!(tools.contains("read") && tools.contains("grep") && tools.contains("find") && !tools.contains("bash") && !tools.contains("edit") && !tools.contains("write"), "{tools}");

    let cancel_mark = h.events.len();
    h.cmd(Command::ImprovePrompt { slug: "demo".into(), op: ImproveOp::Run { target: Target::Coordinator, draft: "cancel me please".into() } });
    h.wait("improve running", 5.0, |h| h.events[cancel_mark..].iter().any(|e| matches!(e, UiEvent::ImproveState { state: ImprovePhase::Running { .. }, .. })));
    h.cmd(Command::ImprovePrompt { slug: "demo".into(), op: ImproveOp::Cancel { target: Target::Coordinator } });
    h.wait("improve cleared", 5.0, |h| h.events[cancel_mark..].iter().any(|e| matches!(e, UiEvent::ImproveState { state: ImprovePhase::Cleared, .. })));
}

#[test]
fn prompt_improvement_pause_halts_running_helper_and_emits_cleared() {
    use loom_core::improve::ImprovePhase;
    let mut h = H::new("p5c-improve-pause", improve_rules());
    let mark = h.events.len();
    h.cmd(Command::ImprovePrompt { slug: "demo".into(), op: ImproveOp::Run { target: Target::Coordinator, draft: "cancel me on pause".into() } });
    h.wait("improve running before pause", 5.0, |h| {
        h.events[mark..].iter().any(|e| matches!(e, UiEvent::ImproveState { target: Target::Coordinator, state: ImprovePhase::Running { .. }, .. }))
    });
    h.cmd(Command::Pause { slug: "demo".into() });
    h.wait("pause clears running Depth Slip", 10.0, |h| {
        h.events[mark..].iter().any(|e| matches!(e, UiEvent::ImproveState { target: Target::Coordinator, state: ImprovePhase::Cleared, .. }))
    });
}

#[test]
fn prompt_improvement_thread_inherits_model_and_effort_without_mutating_transcript() {
    use loom_core::improve::ImprovePhase;
    let mut h = H::new("p5c-improve-thread", improve_rules());
    h.send("start thread");
    h.wait("thread finished turn 1", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1));
    h.cmd(Command::SetThreadModel { slug: "demo".into(), tid: "t-0001".into(), model: "anthropic/claude-haiku-5-5".into(), effort: "medium".into() });
    h.wait("thread model updated", 5.0, |h| h.thread("t-0001").is_some_and(|t| t.model == "anthropic/claude-haiku-5-5" && t.effort == "medium"));
    let before_len = h.store.transcript("demo", "t-0001").len();

    let mark = h.events.len();
    h.cmd(Command::ImprovePrompt { slug: "demo".into(), op: ImproveOp::Run { target: Target::Thread("t-0001".into()), draft: "tighten tests".into() } });
    h.wait("thread improve ready", 15.0, |h| {
        h.events[mark..].iter().any(|e| matches!(e, UiEvent::ImproveState { target: Target::Thread(tid), state: ImprovePhase::Ready { findings, .. }, .. } if tid == "t-0001" && findings.len() == 4))
    });
    assert_eq!(h.store.transcript("demo", "t-0001").len(), before_len, "thread improve must never write transcript");
    let call = h.calls().into_iter().find(|c| c["env"]["LOOM_THREAD"] == "t-0001" && c["env"]["LOOM_ROLE"] == "improve").expect("thread improve call");
    assert!(call["argv"].to_string().contains("claude-haiku-5-5") && call["argv"].to_string().contains("medium"), "{:?}", call["argv"]);
}

#[test]
fn opt_in_prompt_snapshots_write_bounded_ring_outside_transcripts_and_context_usage_persists() {
    let rules = json!([
        coord("work", "Started.", json!([start("Snapshot job", "turn 1")])),
        quiet_reports(),
        thread_rule("turn 1", work_script("s1.txt", "Turn 1 done")),
        thread_rule("follow", json!([{"report": {"status": "done", "summary": "Follow-up done"}}])),
    ]);
    let mut h = H::new("prompt-snapshots", rules);
    // 1. Off by default: sending coordinator + worker turn creates zero snapshots/ folders.
    h.send("please work");
    h.wait("turn 1 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1));
    let coord_snaps = h.home.join("projects/demo/coordinator/snapshots");
    let thread_snaps = h.home.join("projects/demo/threads/t-0001/snapshots");
    assert!(!coord_snaps.exists(), "coordinator snapshots must stay off by default");
    assert!(!thread_snaps.exists(), "worker snapshots must stay off by default");

    // Context usage fields (`context_tokens`, `context_window`) are persisted on UsageRow.
    let rows: Vec<_> = h.usage().into_iter().filter(|r| r.scope == "thread" && r.thread.as_deref() == Some("t-0001")).collect();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].context_window.is_some(), "context_window must persist across PiParser::begin(): {:?}", rows[0]);
    assert!(rows[0].context_tokens.is_some(), "context_tokens must be populated from last_context_tokens: {:?}", rows[0]);

    // 2. Opt-in via ProjectEdit::PromptSnapshots(true): snapshots write atomically and emit UiEvent::PromptSnapshot.
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PromptSnapshots(true) });
    h.wait("prompt_snapshots enabled", 5.0, |h| h.project().prompt_snapshots);

    h.send_thread("t-0001", "follow up one");
    h.wait("turn 2 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2));
    assert!(thread_snaps.join("latest.json").exists(), "worker latest.json must be written when opted in");
    assert!(thread_snaps.join("turn-00001.json").exists(), "worker ring file must be written");
    let snap: loom_core::coordinator::prompt::PromptSnapshot =
        serde_json::from_str(&std::fs::read_to_string(thread_snaps.join("latest.json")).unwrap()).unwrap();
    assert_eq!(snap.role, "worker");
    assert!(snap.brief_hash.as_deref().is_some_and(|s| !s.is_empty()));
    assert!(snap.message_body.as_deref().is_some_and(|s| s.contains("follow up one")));
    assert!(h.events.iter().any(|e| matches!(e, UiEvent::PromptSnapshot { tid, snapshot: Some(_), .. } if tid == "t-0001")));

    // Never written into transcript.jsonl or conversation.jsonl.
    let tr_raw = std::fs::read_to_string(h.home.join("projects/demo/threads/t-0001/transcript.jsonl")).unwrap_or_default();
    assert!(!tr_raw.contains("brief_hash"), "snapshot metadata must never leak into transcript.jsonl");
    let conv_raw = std::fs::read_to_string(h.home.join("projects/demo/conversation.jsonl")).unwrap_or_default();
    assert!(!conv_raw.contains("brief_hash"), "snapshot metadata must never leak into conversation.jsonl");

    // 3. OpenThread emits UiEvent::PromptSnapshot when enabled.
    let before_count = h.events.iter().filter(|e| matches!(e, UiEvent::PromptSnapshot { .. })).count();
    h.cmd(Command::OpenThread { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("open_thread emits snapshot", 5.0, |h| {
        h.events.iter().filter(|e| matches!(e, UiEvent::PromptSnapshot { tid, snapshot: Some(_), .. } if tid == "t-0001")).count() > before_count
    });

    // 4. Bounded 10-file ring: writing 12 snapshots retains exactly 10 `turn-*.json` files + `latest.json`.
    let store = loom_core::store::Store::new(&h.home);
    for n in 2..=13 {
        let mut s = snap.clone();
        s.turn = Some(n);
        loom_core::coordinator::prompt::write_prompt_snapshot(&store, &thread_snaps, n, &s).unwrap();
    }
    let mut ring: Vec<String> = std::fs::read_dir(&thread_snaps)
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with("turn-") && n.ends_with(".json"))
        .collect();
    ring.sort();
    assert_eq!(ring.len(), 10, "ring must cap at 10 files: {ring:?}");
    assert_eq!(ring.first().map(String::as_str), Some("turn-00004.json"));
    assert_eq!(ring.last().map(String::as_str), Some("turn-00013.json"));
    assert!(thread_snaps.join("latest.json").exists());
}

#[test]
fn fork_thread_duplicates_committed_head_without_disturbing_working_source_and_carries_open_safeguards() {
    let rules = json!([
        coord("start", "Started.", json!([start("Auth work", "job auth")])),
        quiet_reports(),
        thread_rule("fork prompt", work_script("forked.txt", "Added forked.txt")),
        thread_rule("slow turn", json!([{"text": "working ", "repeat": 20, "delay_ms": 20}, {"report": {"status": "done", "summary": "Slow turn done"}}])),
        thread_rule("job auth", work_script("auth.txt", "Added auth.txt")),
    ]);
    let mut h = H::new("fork-thread-live", rules);
    h.send("start");
    h.wait("source ready", 25.0, |h| h.state("t-0001") == Some(ReadyForReview));

    // Add a safeguard on t-0001 and mark it verified with evidence.
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Run auth tests".into() });
    h.wait("check added", 5.0, |h| h.store.checks("demo", "t-0001").len() == 1);
    let src_head = h.thread("t-0001").unwrap().git.head.clone();
    let mut checks = h.store.checks("demo", "t-0001");
    checks[0].status = loom_core::checks::Status::Verified;
    checks[0].evidence = Some(loom_core::checks::Evidence { text: "auth tests 12/12 passed".into(), turn: 1, head: src_head.clone(), ..Default::default() });
    h.store.save_checks("demo", "t-0001", &checks).unwrap();

    // Put an uncommitted edit into t-0001's worktree and start a slow working turn on t-0001.
    let wt1 = std::path::PathBuf::from(h.thread("t-0001").unwrap().cwd);
    std::fs::write(wt1.join("dirty.txt"), "uncommitted").unwrap();
    h.cmd(Command::Send { slug: "demo".into(), target: loom_core::model::Target::Thread("t-0001".into()), text: "slow turn".into(), mode: loom_core::hub::SendMode::Steer });
    h.wait("source working", 10.0, |h| h.state("t-0001") == Some(Working));

    // Fork with prompt: None while t-0001 is Working (even at parallel cap = 1!).
    h.cmd(Command::ForkThread { slug: "demo".into(), tid: "t-0001".into(), prompt: None });
    h.wait("idle fork prepared", 20.0, |h| {
        h.thread("t-0002").is_some_and(|t| t.prepared && t.start_oid.is_none())
    });

    let t2 = h.thread("t-0002").unwrap();
    assert_eq!(t2.origin, ThreadOrigin::Fork);
    assert_eq!(t2.forked_from.as_deref(), Some("t-0001"));
    assert_eq!(t2.state.kind(), Idle);
    assert_eq!(t2.git.ahead, 1, "base_oid stays pinned to source base so Review sees commits ahead");
    assert!(t2.seed_packet.is_some(), "zero-token seed packet must be armed");
    let wt2 = std::path::PathBuf::from(&t2.cwd);
    assert!(wt2.join("auth.txt").is_file(), "committed file must exist in fork");
    assert!(!wt2.join("dirty.txt").exists(), "uncommitted edits must stay in source");
    assert!(wt1.join("dirty.txt").is_file(), "source worktree must be untouched");
    assert_eq!(git(&wt2, &["rev-parse", "HEAD"]), git(&wt1, &["rev-parse", "HEAD"]));
    assert!(h.transcript("t-0002").iter().any(|i| i.text().contains("uncommitted edits stayed")), "{:?}", h.transcript("t-0002"));

    // Safeguard text carried as Status::Open with zero copied verified evidence.
    let fork_checks = h.store.checks("demo", "t-0002");
    assert_eq!(fork_checks.len(), 1);
    assert_eq!(fork_checks[0].text, "Run auth tests");
    assert_eq!(fork_checks[0].status, loom_core::checks::Status::Open);
    assert!(fork_checks[0].evidence.is_none(), "never copy verified evidence across threads");

    // Source working turn finishes undisturbed.
    h.wait("source finishes turn", 25.0, |h| h.state("t-0001") == Some(ReadyForReview));

    // Fork with an explicit prompt enqueues and runs on the new worktree.
    h.cmd(Command::ForkThread { slug: "demo".into(), tid: "t-0001".into(), prompt: Some("fork prompt".into()) });
    h.wait("prompted fork ready", 25.0, |h| h.state("t-0003") == Some(ReadyForReview));
    let wt3 = std::path::PathBuf::from(h.thread("t-0003").unwrap().cwd);
    assert!(wt3.join("auth.txt").is_file() && wt3.join("forked.txt").is_file());
}

#[test]
fn fork_thread_respects_release_freeze_and_daily_fuse() {
    let rules = json!([
        coord("start", "Started.", json!([start("Base thread", "job base")])),
        quiet_reports(),
        thread_rule("job base", work_script("b.txt", "Added b.txt")),
    ]);
    let mut h = H::new("fork-thread-gates", rules);
    h.send("start");
    h.wait("source ready", 25.0, |h| h.state("t-0001") == Some(ReadyForReview));

    // Release freeze refuses ForkThread.
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::FreezeNewThreads(true) });
    h.wait("frozen", 5.0, |h| h.project().freeze_new_threads);
    h.cmd(Command::ForkThread { slug: "demo".into(), tid: "t-0001".into(), prompt: None });
    h.wait("freeze toast", 5.0, |h| h.toasts().iter().any(|t| t.contains("release freeze")));
    assert!(h.thread("t-0002").is_none());

    // Unfreeze, trip daily fuse, and confirm ForkThread refuses.
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::FreezeNewThreads(false) });
    h.wait("unfrozen", 5.0, |h| !h.project().freeze_new_threads);
    let mut p = h.project();
    p.fuse_day = h.clock.load(std::sync::atomic::Ordering::Relaxed).div_euclid(86_400);
    p.fuse_count = 1_000;
    h.store.save_project(&p).unwrap();
    h.restart();
    h.cmd(Command::ForkThread { slug: "demo".into(), tid: "t-0001".into(), prompt: None });
    h.wait("fuse toast", 5.0, |h| h.toasts().iter().any(|t| t.contains("already started")));
    assert!(h.thread("t-0002").is_none());
}

#[test]
fn scheduled_job_sleep_wake_resumes_with_single_nudge_and_routes_clean_run_quietly() {
    use loom_core::schedule::{CatchUpPolicy, ScheduleOp, SchedulePreset, ScheduleScope, ScheduledJobDraft};
    let rules = json!([
        quiet_reports(),
        thread_rule("nightly dep audit", json!([{"text": "scanning crates ", "repeat": 400, "delay_ms": 15}])),
        thread_rule("The Mac woke from sleep", json!([{"report": {"status": "done", "summary": "All 48 crates clean"}}])),
    ]);
    let mut h = H::new("sched-e2e-sleep", rules);
    h.cmd(Command::Schedule {
        slug: "demo".into(),
        op: ScheduleOp::Upsert(ScheduledJobDraft {
            id: None,
            name: "Nightly audit".into(),
            prompt: "nightly dep audit".into(),
            preset: SchedulePreset::Hourly { minute: 0 },
            scope: ScheduleScope::Research,
            catch_up: CatchUpPolicy::Coalesce,
        }),
    });
    h.wait("schedule saved", 5.0, |h| !h.store.load_schedules("demo").jobs.is_empty());
    let job_id = h.store.load_schedules("demo").jobs[0].id.clone();

    // Start the scheduled job and wait until the real fakeagent pi session is working.
    h.cmd(Command::Schedule { slug: "demo".into(), op: ScheduleOp::RunNow { job_id: job_id.clone() } });
    h.wait("scheduled thread working", 20.0, |h| h.state("t-0001") == Some(Working) && h.thread("t-0001").is_some_and(|t| t.started));
    let before_events = h.events.len();

    // Mac lid closes -> graceful interrupt + SleepCheckpoint persisted.
    h.cmd(Command::SystemWillSleep);
    h.wait("paused on sleep", 10.0, |h| h.state("t-0001") == Some(Stopped) && h.store.load_sleep_checkpoint().is_some());

    // Jump wall clock +8 hours (simulating overnight lid-close sleep) and wake.
    h.advance(8 * 3600);
    h.cmd(Command::SystemDidWake);
    h.wait("resumed and finished clean", 20.0, |h| h.state("t-0001") == Some(Resolved));

    // Verify 0 false stalls, 0 OS notifications, single resume nudge (never re-sent prompt), and quiet away digest.
    let after = &h.events[before_events..];
    assert!(!after.iter().any(|e| matches!(e, UiEvent::Stalls { items, .. } if !items.is_empty())), "expected 0 false stalls across +8h sleep");
    assert!(!after.iter().any(|e| matches!(e, UiEvent::Notify { .. })), "expected 0 OS alerts on clean scheduled run");
    let user_msgs: Vec<String> = h.transcript("t-0001").into_iter().filter(|i| i.kind() == "user").map(|i| i.text().to_owned()).collect();
    assert_eq!(user_msgs.len(), 2, "original prompt + exactly 1 wake nudge: {user_msgs:?}");
    assert!(user_msgs[1].contains("The Mac woke from sleep"), "second message must be wake nudge: {user_msgs:?}");
    let conv = h.store.conversation("demo");
    assert!(conv.iter().any(|e| matches!(&e.body, ConvBody::Coordinator { event, .. } if event == "catch_up")), "clean run folded into away digest");
    assert!(conv.iter().any(|e| matches!(&e.body, ConvBody::Outcome(o) if o.status == OutcomeStatus::Done && o.text.contains("All 48 crates clean"))));
    let sched = h.store.load_schedules("demo");
    assert!(sched.attention_jobs().is_empty(), "0 attention jobs after clean run");
}

#[test]
fn remember_and_forget_push_accurate_memory_diff_conversation_entries() {
    let rules = json!([
        coord("save1", "Saved.", json!([{"type": "remember", "file": "pitfalls.md", "title": "TZ rule", "content": "Require TZ=UTC.", "kind": "pitfall"}])),
        coord("save2", "Updated.", json!([{"type": "remember", "file": "pitfalls.md", "title": "TZ rule", "content": "Require TZ=UTC in CI.", "kind": "pitfall"}])),
        coord("noop", "Same.", json!([{"type": "remember", "file": "pitfalls.md", "title": "TZ rule", "content": "Require TZ=UTC in CI.", "kind": "pitfall"}])),
        coord("dup", "Second.", json!([{"type": "remember", "file": "decisions.md", "title": "TZ rule", "content": "Decision copy line.", "kind": "decision"}])),
        coord("drop", "Forgot.", json!([{"type": "forget", "title": "TZ rule"}])),
    ]);
    let mut h = H::new("memory-diff-conv", rules);
    let diffs = |h: &H| -> Vec<loom_core::model::MemoryDiff> {
        h.conv().into_iter().filter_map(|e| {
            if let loom_core::model::ConvBody::System { memory_diff: Some(d), .. } = e.body { Some(d) } else { None }
        }).collect()
    };
    for (msg, want_n) in [("save1", 1), ("save2", 2), ("noop", 3), ("dup", 4), ("drop", 5)] {
        h.send(msg);
        h.wait(msg, 15.0, |h| diffs(h).len() >= want_n);
    }
    let all = diffs(&h);
    assert_eq!((&all[0].added, &all[0].removed), (&vec!["Require TZ=UTC.".into()], &vec![]));
    assert_eq!((&all[1].added, &all[1].removed), (&vec!["Require TZ=UTC in CI.".into()], &vec!["Require TZ=UTC.".into()]));
    assert!(all[2].added.is_empty() && all[2].removed.is_empty(), "no-op re-save must not fabricate lines: {:?}", all[2]);
    assert!(all[4].added.is_empty(), "forget must have no added lines: {:?}", all[4]);
    assert!(all[4].removed.contains(&"Require TZ=UTC in CI.".into()) && all[4].removed.contains(&"Decision copy line.".into()), "multi-file forget must capture every removed section: {:?}", all[4]);
    assert!(all[4].file.contains("pitfalls.md") && all[4].file.contains("decisions.md"), "{:?}", all[4]);
}

#[test]
fn remember_and_forget_include_deleted_archive_sections_in_memory_diff() {
    let rules = json!([
        coord("revive", "Revived.", json!([{"type": "remember", "file": "pitfalls.md", "title": "Archived TZ", "content": "Active TZ rule.", "kind": "pitfall"}])),
        coord("purge", "Purged.", json!([{"type": "forget", "title": "Legacy Rule"}])),
    ]);
    let mut h = H::new("memory-diff-archive", rules);
    let mem = loom_core::memory::Memory::new(h.store.project_dir("demo").join("memory"));
    mem.write_file("archive/pitfalls.md", "# Pitfalls\n\n## Archived TZ\n\nOld archived TZ line.\n", 1).unwrap();
    mem.write_file("archive/decisions.md", "# Decisions\n\n## Legacy Rule\n\nRetired archive line.\n", 2).unwrap();
    let diffs = |h: &H| -> Vec<loom_core::model::MemoryDiff> {
        h.conv().into_iter().filter_map(|e| {
            if let loom_core::model::ConvBody::System { memory_diff: Some(d), .. } = e.body { Some(d) } else { None }
        }).collect()
    };
    for (msg, want_n) in [("revive", 1), ("purge", 2)] {
        h.send(msg);
        h.wait(msg, 15.0, |h| diffs(h).len() >= want_n);
    }
    let all = diffs(&h);
    assert_eq!(all[0].added, vec!["Active TZ rule."]);
    assert_eq!(all[0].removed, vec!["[archived] Old archived TZ line."], "remember unarchiving must record deleted archive section: {:?}", all[0]);
    assert!(all[1].added.is_empty());
    assert_eq!(all[1].removed, vec!["[archived] Retired archive line."], "forget must record deleted archive section: {:?}", all[1]);
    assert!(all[1].file.contains("archive/decisions.md"), "{:?}", all[1]);
}
