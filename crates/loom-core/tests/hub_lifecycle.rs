//! L2 lifecycle: permissions, stop, crash recovery, pause, limits, merge, resolve, memory,
//! library, schedules. Everything here runs the real adapter against `fakeagent`.

mod common;
use common::*;
use loom_core::hub::{Command, PermChoice, ProjectPatch, UiEvent};
use loom_core::model::ThreadState::*;
use loom_core::model::*;
use serde_json::json;

fn perm_rules() -> serde_json::Value {
    json!([
        coord("needs permission", "Started.", json!([start("Risky", "job with permission")])),
        quiet_reports(),
        thread_rule("job with permission", json!([
            {"tool": "Bash", "input": {"command": "touch fix.txt", "description": "Create fix.txt"}, "ask_permission": true, "result": "ok"},
            {"fs": {"write": "fix.txt", "content": "ok\n"}},
            {"git_commit": "fix"},
            {"report": {"status": "done", "summary": "Done after permission"}}
        ])),
        thread_rule("again", json!([
            {"tool": "Bash", "input": {"command": "ls"}, "ask_permission": true, "result": "ok"},
            {"report": {"status": "done", "summary": "Second run"}}
        ])),
    ])
}

fn open_request(h: &H, tid: &str) -> Option<String> {
    h.transcript(tid).into_iter().find(|i| i.kind == "permission" && i.status == "open").map(|i| i.id)
}

#[test]
fn a_permission_prompt_parks_the_thread_until_the_user_answers() {
    let mut h = H::new("perm", perm_rules());
    h.send("this needs permission");
    h.wait("waiting on you", 20.0, |h| h.state("t-0001") == Some(WaitingOnYou) && open_request(h, "t-0001").is_some());
    let t = h.thread("t-0001").unwrap();
    assert!(t.reason.contains("Bash"), "{}", t.reason);
    assert!(!std::path::Path::new(&t.cwd).join("fix.txt").exists(), "nothing ran before the answer");
    let req = open_request(&h, "t-0001").unwrap();
    h.cmd(Command::AnswerPermission { slug: "demo".into(), tid: "t-0001".into(), req: req.clone(), choice: PermChoice::AllowOnce });
    h.wait("done", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let item = h.transcript("t-0001").into_iter().find(|i| i.id == req).unwrap();
    assert_eq!(item.status, "allowed");
    assert!(item.detail.contains("touch fix.txt"));
    // Answering twice is refused, not double-sent.
    h.cmd(Command::AnswerPermission { slug: "demo".into(), tid: "t-0001".into(), req, choice: PermChoice::Deny });
    h.wait("refusal toast", 5.0, |h| h.toasts().iter().any(|t| t.contains("already answered") || t.contains("no longer open")));
}

#[test]
fn a_denied_permission_lets_the_turn_continue_and_is_recorded() {
    let mut h = H::new("deny", perm_rules());
    h.send("this needs permission");
    h.wait("waiting", 20.0, |h| open_request(h, "t-0001").is_some());
    let req = open_request(&h, "t-0001").unwrap();
    h.cmd(Command::AnswerPermission { slug: "demo".into(), tid: "t-0001".into(), req: req.clone(), choice: PermChoice::Deny });
    h.wait("turn finished", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1));
    assert_eq!(h.transcript("t-0001").into_iter().find(|i| i.id == req).unwrap().status, "denied");
    assert!(h.transcript("t-0001").iter().any(|i| i.kind == "tool" && i.status == "error"), "the denied tool shows as an error");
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
    assert_eq!(h.thread("t-0001").unwrap().allowed_tools, vec!["Bash"]);
    h.wait("process closed", 10.0, |h| h.thread_calls("t-0001").len() == 1);
    std::thread::sleep(std::time::Duration::from_millis(300));
    h.send_thread("t-0001", "again please");
    h.wait("second turn done without asking", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2));
    assert_eq!(h.thread_calls("t-0001").len(), 2, "a new process handled the second turn");
    assert!(open_request(&h, "t-0001").is_none());
    let perms: Vec<String> = h.transcript("t-0001").into_iter().filter(|i| i.kind == "permission").map(|i| i.status).collect();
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
    assert_eq!(h.thread("t-0001").unwrap().reason, "Stopped by you");
    h.send_thread("t-0001", "carry on");
    h.wait("resumed and finished", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let sid = h.thread("t-0001").unwrap().native_session_id;
    assert!(h.thread_calls("t-0001").iter().all(|c| c["session_id"] == sid.as_str()), "same native session throughout");
}

#[test]
fn a_worker_crash_mid_turn_fails_the_thread_with_the_error() {
    let rules = json!([coord("crash", "Started.", json!([start("Crashy", "crash now")])), quiet_reports(), thread_rule("crash now", json!([{"text": "about to die"}, {"exit": 3}])), thread_rule("recover", work_script("r.txt", "Recovered"))]);
    let mut h = H::new("crash", rules);
    h.send("please crash");
    h.wait("failed state", 20.0, |h| h.state("t-0001") == Some(Failed));
    assert!(h.events.iter().any(|e| matches!(e, UiEvent::Notify { kind: "thread_error", .. })), "a failure notifies");
    assert!(h.thread("t-0001").unwrap().reason.starts_with("Error:"));
    assert!(h.transcript("t-0001").iter().any(|i| i.kind == "system" && i.text.contains("failed")));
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
    assert!(h.thread("t-0001").unwrap().reason.contains("Loom quit"));
    // The worker process is really gone (no orphan keeps editing).
    h.wait("worker process gone", 10.0, |_| unsafe { libc::kill(pid, 0) } != 0);
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(h.thread_calls("t-0001").len(), 1, "nothing was re-sent automatically");
    assert!(h.transcript("t-0001").iter().any(|i| i.kind == "system" && i.text.contains("Nothing was re-sent")));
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
    assert_eq!(h.conv().iter().filter(|e| e.kind == "system").count(), 1);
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
    assert_eq!(t.reason, "Usage limit reached");
    assert!(t.limit_resets_at.is_some(), "the reported reset time was kept");
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert_eq!(h.thread("t-0001").unwrap().turns, 1, "it waits before the reset");
    // Jump the clock past the reset: the thread continues by itself, once.
    h.advance(3_700);
    h.wait("continued after reset", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    assert_eq!(h.thread("t-0001").unwrap().turns, 2);
    assert!(h.thread("t-0001").unwrap().limit_resets_at.is_none());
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
    h.wait("both ready", 30.0, |h| h.threads().len() == 2 && h.threads().iter().all(|t| t.state == ReadyForReview));
    // Review shows the diff, including what changed.
    h.cmd(Command::LoadReview { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("review loaded", 5.0, |h| h.events.iter().any(|e| matches!(e, loom_core::hub::UiEvent::Review { diff, blocker: None, .. } if diff.contains("new.txt"))));
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("merged and resolved", 10.0, |h| h.state("t-0001") == Some(Resolved));
    assert!(h.repo.join("new.txt").exists(), "the work is on main");
    assert!(git(&h.repo, &["branch", "--list", "loom/demo/t-0001-add-file"]).contains("t-0001"), "the branch is kept");
    // A conflicting change lands on main; merging the second thread aborts cleanly.
    std::fs::write(h.repo.join("README.md"), "from main\n").unwrap();
    git(&h.repo, &["commit", "-qam", "main edit"]);
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0002".into() });
    h.wait("conflict", 10.0, |h| h.state("t-0002") == Some(WaitingOnYou));
    assert!(h.thread("t-0002").unwrap().reason.contains("README.md"));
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
    assert_eq!((t.kind.as_str(), t.repo.is_none(), t.branch.is_none()), ("research", true, true));
    h.cmd(Command::ResolveThread { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("resolved", 5.0, |h| h.state("t-0001") == Some(Resolved));
    h.cmd(Command::ReopenThread { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("reopened", 5.0, |h| h.state("t-0001") == Some(Idle));
    // Seven days without activity resolves an idle thread.
    h.advance(7 * 86_400 + 3_700);
    h.wait("swept", 10.0, |h| h.state("t-0001") == Some(Resolved));
    assert!(h.thread("t-0001").unwrap().reason.contains("7 days"));
    // A message to a resolved thread reopens it.
    h.send_thread("t-0001", "write notes again");
    h.wait("woken", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state == Idle));
}

#[test]
fn needs_input_parks_the_thread_with_its_question() {
    let rules = json!([coord("audit", "Started.", json!([start("Audit", "audit job")])), quiet_reports(), thread_rule("audit job", json!([{"report": {"status": "needs_input", "summary": "Collected strings", "question": "Which locales?"}}]))]);
    let mut h = H::new("needsinput", rules);
    h.send("audit the copy");
    h.wait("waiting on you", 20.0, |h| h.state("t-0001") == Some(WaitingOnYou));
    assert_eq!(h.thread("t-0001").unwrap().reason, "Which locales?");
    h.wait("the question reached the coordinator", 10.0, |h| h.coordinator_prompts().iter().any(|p| p.contains("It asks: Which locales?")));
    h.drain();
    assert!(h.events.iter().any(|e| matches!(e, loom_core::hub::UiEvent::Notify { kind: "thread_needs_input", .. })));
}

#[test]
fn deliverables_flow_from_the_outbox_into_the_library() {
    let rules = json!([
        coord("write up", "Started.", json!([{"type": "start_thread", "title": "Write-up", "prompt": "write it", "repo": null, "kind": "research"}])),
        quiet_reports(),
        thread_rule("write it", json!([{"outbox": {"name": "notes.md", "content": "# Notes\n"}}, {"outbox": {"name": "undeclared.md", "content": "x"}}, {"report": {"status": "done", "summary": "Wrote notes", "files": ["notes.md", "../../../project.json"]}}])),
    ]);
    let mut h = H::new("outbox", rules);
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
    // The worker was given the library to read.
    let argv: Vec<String> = h.thread_calls("t-0001")[0]["argv"].as_array().unwrap().iter().filter_map(|v| v.as_str().map(str::to_owned)).collect();
    assert!(argv.windows(2).any(|w| w[0] == "--add-dir" && w[1].ends_with("projects/demo/library")));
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
    h.cmd(Command::UndoMemory { slug: "demo".into() });
    h.wait("undo", 5.0, |h| h.memory().index().contains("Release moved to Friday"));

    // Memory off: nothing is read or captured.
    h.cmd(Command::UpdateProject { slug: "demo".into(), patch: ProjectPatch { memory_enabled: Some(false), ..Default::default() } });
    h.wait("memory off", 5.0, |h| !h.project().memory_enabled);
    h.send("say hello");
    h.wait("turn ran", 10.0, |h| h.coordinator_prompts().last().is_some_and(|p| p.contains("say hello")));
    assert!(h.coordinator_prompts().last().unwrap().contains("<memory_index disabled=\"true\"/>"));
}

#[test]
fn instructions_proposals_need_a_click_and_the_limit_holds() {
    let rules = json!([coord("tighten", "Here is a proposal.", json!([{"type": "propose_instructions", "content": "Use pnpm. Keep updates short."}]))]);
    let mut h = H::new("proposal", rules);
    h.send("tighten the instructions");
    h.wait("proposal card", 10.0, |h| h.conv().iter().any(|e| e.kind == "proposal" && e.status == "open"));
    assert_eq!(h.store.instructions("demo"), "", "a proposal is never applied silently");
    let n = h.conv().iter().find(|e| e.kind == "proposal").unwrap().n;
    h.cmd(Command::ApplyProposal { slug: "demo".into(), entry: n, apply: true });
    h.wait("applied", 5.0, |h| h.store.instructions("demo") == "Use pnpm. Keep updates short." && h.conv().iter().any(|e| e.n == n && e.status == "applied"));
    h.cmd(Command::SaveInstructions { slug: "demo".into(), text: "x".repeat(INSTRUCTIONS_LIMIT + 1) });
    h.wait("limit toast", 5.0, |h| h.toasts().iter().any(|t| t.contains("16000")));
    assert_eq!(h.store.instructions("demo"), "Use pnpm. Keep updates short.");
}

#[test]
fn a_schedule_fires_once_under_the_clock_and_routes_like_a_request() {
    let rules = json!([
        {"when": {"role": "coordinator", "event": "schedule_fired"}, "envelope": {"say": "Running the weekly report.", "actions": [{"type": "start_thread", "title": "Weekly report", "prompt": "write the report", "repo": null, "kind": "research"}]}},
        coord("every monday", "Scheduled.", json!([{"type": "schedule", "title": "Weekly report", "prompt": "List outdated dependencies", "cron": "0 9 * * 1"}, {"type": "schedule", "title": "Broken", "prompt": "x", "cron": "not a cron"}])),
        quiet_reports(),
        thread_rule("write the report", json!([{"report": {"status": "done", "summary": "Report written"}}])),
    ]);
    let mut h = H::new("schedule", rules);
    h.send("every monday at nine, report outdated dependencies");
    h.wait("schedule saved, bad cron refused with a note", 10.0, |h| h.store.schedules("demo").len() == 1 && h.conv_has("system", "A schedule was not added"));
    let s = h.store.schedules("demo")[0].clone();
    assert!(s.next_run.unwrap() > T0);
    assert!(h.threads().is_empty());
    // Sleep through two windows: it fires once, never a backlog.
    h.advance(15 * 86_400);
    h.wait("the scheduled thread ran", 20.0, |h| h.state("t-0001") == Some(Idle));
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert_eq!(h.threads().len(), 1, "one tick, one routed event");
    let after = h.store.schedules("demo")[0].clone();
    assert!(after.last_run.is_some() && after.next_run.unwrap() > T0 + 15 * 86_400);
    assert!(h.coordinator_prompts().iter().any(|p| p.contains("<event type=\"schedule_fired\">") && p.contains("List outdated dependencies")));
    // A paused project skips schedules.
    h.cmd(Command::Pause { slug: "demo".into() });
    h.wait("paused", 5.0, |h| h.project().status == ProjectStatus::Paused);
    h.advance(8 * 86_400);
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(h.threads().len(), 1);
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
    h.cmd(Command::Delete { slug: "demo".into(), remove_worktrees: true });
    h.wait("deleted", 5.0, |h| !h.home.join("projects/demo").exists());
    assert!(git(&h.repo, &["branch", "--list", "loom/demo/t-0001-job"]).contains("t-0001"), "the branch survives deletion");
    assert!(!wt.exists(), "a clean worktree was removed on request");
    let manifest = std::fs::read_dir(h.home.join("deleted")).unwrap().next().unwrap().unwrap().path();
    assert!(std::fs::read_to_string(manifest).unwrap().contains("loom/demo/t-0001-job"));
}

#[test]
fn a_keep_awake_assertion_is_held_only_while_a_thread_works() {
    let rules = json!([coord("slow", "Started.", json!([start("Slow job", "slow work")])), quiet_reports(), thread_rule("slow work", json!([{"text": "tick ", "repeat": 150, "delay_ms": 10}, {"report": {"status": "done", "summary": "done"}}]))]);
    let mut h = H::with_config("awake", rules, |c| c.keep_awake = true);
    let mine = format!("caffeinate -i -w {}", std::process::id());
    let held = || loom_engine::proc::output_locked(std::process::Command::new("pgrep").args(["-f", &mine])).map(|o| !o.stdout.is_empty()).unwrap_or(false);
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
        coord("explicit claude", "Started on claude.", json!([{"type": "start_thread", "title": "Claude job", "prompt": "do the claude work", "repo": "demo", "provider": "claude"}])),
        quiet_reports(),
        thread_rule("do the pi work", work_script("pi.txt", "Pi finished")),
        thread_rule("more pi", json!([{"report": {"status": "done", "summary": "More pi done"}}])),
        thread_rule("do the claude work", work_script("claude.txt", "Claude finished")),
    ]);
    let mut h = H::with_config("pi", rules, |c| c.idle_grace_secs = 0);
    // Threads on pi, and the coordinator on pi too (no schema output: fenced JSON envelope).
    let pi = |model: &str| AgentChoice { provider: "pi".into(), model: model.into(), effort: "low".into() };
    h.cmd(Command::UpdateProject { slug: "demo".into(), patch: ProjectPatch { threads: Some(pi("haiku")), coordinator: Some(pi("haiku")), ..Default::default() } });
    h.wait("providers switched", 5.0, |h| h.project().threads.provider == "pi" && h.project().coordinator.provider == "pi");
    h.send("a pi job please");
    h.wait("pi thread ready for review", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let t = h.thread("t-0001").unwrap();
    assert_eq!(t.provider, "pi");
    assert_eq!((t.git.ahead, t.last_report.as_str()), (1, "Pi finished"));
    // The coordinator turn went through pi's JSON mode and its fenced envelope was parsed.
    let coord_call = h.calls().into_iter().find(|c| c["role"] == "coordinator").unwrap();
    assert_eq!(coord_call["provider"], "pi");
    assert!(coord_call["prompt"].as_str().unwrap().contains("fenced block"), "the prompt asks for a fenced envelope when there is no schema output");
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
    // A per-task provider override still routes to claude.
    h.send("an explicit claude job");
    h.wait("claude thread done", 20.0, |h| h.state("t-0002") == Some(ReadyForReview));
    assert_eq!(h.thread("t-0002").unwrap().provider, "claude");
    assert!(h.thread_calls("t-0002")[0]["provider"].is_null(), "claude invocations are not pi invocations");
}

#[test]
fn a_per_thread_model_change_applies_at_the_next_spawn() {
    let rules = json!([coord("job", "Started.", json!([start("Job", "do job")])), quiet_reports(), thread_rule("do job", work_script("a.txt", "done")), thread_rule("again", json!([{"report": {"status": "done", "summary": "again done"}}]))]);
    let mut h = H::new("model", rules);
    h.send("a job please");
    h.wait("first turn", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1));
    h.cmd(Command::SetThreadModel { slug: "demo".into(), tid: "t-0001".into(), model: "sonnet".into(), effort: "high".into() });
    h.wait("model saved", 5.0, |h| h.thread("t-0001").unwrap().model == "sonnet");
    // The idle process is closed so the very next message starts one with the new model.
    h.send_thread("t-0001", "again please");
    h.wait("second turn", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2));
    let calls = h.thread_calls("t-0001");
    assert_eq!(calls.len(), 2);
    let argv = |i: usize| -> Vec<String> { calls[i]["argv"].as_array().unwrap().iter().filter_map(|v| v.as_str().map(str::to_owned)).collect() };
    assert!(argv(0).windows(2).any(|w| w[0] == "--model" && w[1] == "haiku"));
    assert!(argv(1).windows(2).any(|w| w[0] == "--model" && w[1] == "sonnet") && argv(1).windows(2).any(|w| w[0] == "--effort" && w[1] == "high"));
    assert!(argv(1).iter().any(|a| a == "--resume"), "same session, new model");
}

#[test]
fn memory_past_its_budget_is_tidied_once_and_can_be_undone() {
    let tidy = "# Pitfalls\n\n## Use UTC in tests\n<!-- loom: kind=pitfall; hook=tests assume UTC -->\n\nRun the test suite with TZ=UTC.\n";
    let rules = json!([
        {"when": {"role": "curator"}, "envelope": {"files": [{"file": "pitfalls.md", "content": tidy}, {"file": "../../project.json", "content": "{}"}, {"file": "decisions.md", "content": "   "}]}},
        coord("remember one more", "Saved.", json!([{"type": "remember", "file": "decisions.md", "title": "One more", "content": "Another decision.", "kind": "decision"}])),
    ]);
    let mut h = H::new("curate", rules);
    // 200 near-duplicate entries put the index over its 150-line budget.
    let mut big = String::from("# Pitfalls\n");
    for i in 0..200 {
        big.push_str(&format!("\n## UTC note {i}\n<!-- loom: kind=pitfall; hook=utc {i} -->\n\nTests need TZ=UTC ({i}).\n"));
    }
    h.cmd(Command::SaveMemoryFile { slug: "demo".into(), file: "pitfalls.md".into(), text: big.clone() });
    h.wait("the big file", 5.0, |h| h.memory().over_budget());
    h.send("remember one more thing");
    h.wait("tidied and re-indexed", 15.0, |h| h.memory().read("pitfalls.md") == tidy && !h.memory().over_budget());
    assert!(h.memory().read("decisions.md").contains("Another decision."), "an empty rewrite is refused");
    assert!(h.store.load_project("demo").unwrap().name == "Demo", "a file name outside memory is confined, not followed");
    h.wait("the toast", 5.0, |h| h.toasts().iter().any(|t| t.contains("Memory was tidied")));
    let curator_calls = h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "curator").count();
    assert_eq!(curator_calls, 1);
    // Another write inside the hour does not tidy again, and Undo restores the previous file.
    h.cmd(Command::UndoMemory { slug: "demo".into() });
    h.wait("undone", 5.0, |h| h.memory().read("pitfalls.md") == big);
    h.send("remember one more thing");
    h.settle();
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "curator").count(), 1, "at most once an hour");
}

#[test]
fn window_layout_and_the_open_project_are_remembered_across_launches() {
    let mut h = H::new("prefs", json!([]));
    let prefs = UiPrefs { last_project: Some("demo".into()), sidebar_width: 300.0, sidebar_open: false, inspector_width: 420.0, inspector_open: true, welcomed: false };
    h.cmd(Command::SaveUi(prefs.clone()));
    h.wait("state.json", 5.0, |h| h.home.join("state.json").exists());
    h.restart();
    h.wait("prefs replayed at startup", 5.0, |h| h.events.iter().any(|e| matches!(e, loom_core::hub::UiEvent::UiPrefs(p) if p == &prefs)));
    let first = h.events.iter().position(|e| matches!(e, loom_core::hub::UiEvent::UiPrefs(_))).unwrap();
    let projects = h.events.iter().position(|e| matches!(e, loom_core::hub::UiEvent::Projects { .. })).unwrap();
    assert!(first < projects, "prefs arrive before the project list so the right project opens");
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
    h.wait("all three turns", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 3));
    // While the queued second turn ran, the thread showed as working again, not as finished.
    assert!(h.events.iter().any(|e| matches!(e, loom_core::hub::UiEvent::Threads { threads, .. } if threads.iter().any(|t| t.id == "t-0001" && t.turns == 1 && t.state == Working))), "the thread was Working during its queued second turn");
    let t = h.thread("t-0001").unwrap();
    assert_eq!(t.state, ReadyForReview);
    assert_eq!(t.last_report, "third done");
    assert_eq!(h.thread_calls("t-0001").len(), 1, "one process, one worktree");
    let sent: Vec<(String, String)> = h.transcript("t-0001").into_iter().filter(|i| i.kind == "user").map(|i| (i.text, i.status)).collect();
    assert_eq!(sent.len(), 3);
    assert!(sent.iter().all(|(_, s)| s == "sent"), "{sent:?}");
    assert!(!h.transcript("t-0001").iter().any(|i| i.kind == "system" && i.text.contains("Could not")), "no workspace error from a double preparation");
}

#[test]
fn a_decision_card_is_answered_by_picking_an_option() {
    let card = json!({"status": "needs_input", "summary": "Collected strings", "question": "Which locales?", "options": [{"label": "The 12 launch locales", "description": "Ships this week"}, {"label": "All 31", "description": "Needs two more days"}], "recommended": 0});
    let rules = json!([coord("audit", "Started.", json!([start("Audit", "audit job")])), quiet_reports(), thread_rule("audit job", json!([{"report": card}]))]);
    let mut h = H::new("decision", rules);
    h.send("audit the copy");
    h.wait("waiting on you", 20.0, |h| h.state("t-0001") == Some(WaitingOnYou));
    let report = h.transcript("t-0001").into_iter().rev().find(|i| i.kind == "report").unwrap();
    assert_eq!(report.options.len(), 2);
    assert_eq!(report.recommended, Some(0));
    assert_eq!(report.question, "Which locales?");
    assert_eq!(open_decision(&h.transcript("t-0001")).map(|i| i.n), Some(report.n));
    h.wait("the options reached the coordinator", 10.0, |h| h.coordinator_prompts().iter().any(|p| p.contains("1. The 12 launch locales: Ships this week (recommended)")));

    // A pick that names another card is refused; the real one goes to the thread as the user's answer.
    h.cmd(Command::AnswerDecision { slug: h.project().slug, tid: "t-0001".into(), n: report.n + 99, pick: 0 });
    h.cmd(Command::AnswerDecision { slug: h.project().slug, tid: "t-0001".into(), n: report.n, pick: 1 });
    h.wait("the answer was sent", 20.0, |h| h.transcript("t-0001").iter().any(|i| i.kind == "user" && i.text == "Picked option 2: All 31 (Needs two more days)"));
    h.wait("the thread took it", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2));
    let t = h.transcript("t-0001");
    assert_eq!(t.iter().find(|i| i.n == report.n).unwrap().picked, Some(1));
    assert!(h.toasts().iter().any(|m| m.contains("no longer open")));
    // Answered: a second pick is refused, never sent twice.
    h.cmd(Command::AnswerDecision { slug: h.project().slug, tid: "t-0001".into(), n: report.n, pick: 0 });
    h.settle();
    assert_eq!(h.transcript("t-0001").iter().filter(|i| i.kind == "user" && i.text.starts_with("Picked option")).count(), 1);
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
