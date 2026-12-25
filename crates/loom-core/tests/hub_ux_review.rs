//! End-to-end regression tests for UX Review PR A (F1, F2, F3, F4, F7).

mod common;
use common::*;
use loom_core::hub::{Command, SendMode, Target, UiEvent};
use loom_core::model::StateKind::*;
use serde_json::json;
use std::time::Instant;

#[test]
fn f1_resolved_manually_keeps_landed_false_while_real_and_external_merges_mark_landed() {
    let rules = json!([
        coord("two tasks", "Started.", json!([
            start("Manual close", "do manual"),
            start("Real merge", "do merge")
        ])),
        quiet_reports(),
        thread_rule("do manual", work_script("manual.txt", "manual done")),
        thread_rule("do merge", work_script("merged.txt", "merge done")),
    ]);
    let mut h = H::new("ux-f1", rules);
    h.send("two tasks");
    h.wait("both ready for review", 20.0, |h| {
        h.state("t-0001") == Some(ReadyForReview) && h.state("t-0002") == Some(ReadyForReview)
    });

    // Manually closing an unmerged thread must keep git.landed = false and reason = "Marked done".
    h.cmd(Command::ResolveThread { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("t-0001 marked done", 10.0, |h| h.state("t-0001") == Some(Resolved));
    let t1 = h.thread("t-0001").unwrap();
    assert!(!t1.git.landed, "manually closed unmerged thread must not claim landed");
    assert_eq!(t1.reason(), "Marked done");

    // Merging via Hub must mark git.landed = true and reason = "Merged".
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0002".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("t-0002 merged", 15.0, |h| h.state("t-0002") == Some(Resolved));
    let t2 = h.thread("t-0002").unwrap();
    assert!(t2.git.landed, "locally merged thread must set git.landed = true");
    assert_eq!(t2.reason(), "Merged");

    // If t-0001's branch is later merged externally and reviewed, LoadReview upgrades it to landed.
    let b1 = t1.branch().map(str::to_owned).unwrap();
    git(&h.repo, &["merge", "--no-ff", "-q", &b1, "-m", "external merge"]);
    h.cmd(Command::LoadReview { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("t-0001 upgraded to landed", 10.0, |h| h.thread("t-0001").is_some_and(|t| t.git.landed));
    assert_eq!(h.thread("t-0001").unwrap().reason(), "Merged");
}

#[test]
fn f2_enter_preempts_background_thread_reports_without_dropping_them() {
    let rules = json!([
        coord("start worker", "Started.", json!([start("Worker", "do work")])),
        // Slow background report turn (8s) that would otherwise stall the user.
        {"when": {"role": "coordinator", "event": "thread_reports"}, "delay_ms": 8000, "envelope": {"say": "Report processed.", "actions": []}},
        coord("urgent question", "Immediate answer.", json!([])),
        thread_rule("do work", json!([{"report": {"status": "done", "summary": "finished"}}])),
    ]);
    let mut h = H::with_config("ux-f2", rules, |c| c.report_batch_secs = 0);
    h.send("start worker");
    h.wait("worker finished and report turn running", 20.0, |h| {
        let busy = h.events.iter().rev().find_map(|e| if let UiEvent::CoordState { busy, .. } = e { Some(*busy) } else { None }).unwrap_or(false);
        h.state("t-0001") == Some(Idle) && busy
    });

    // Send a user message with default SendMode::Steer (Enter): must preempt the 8s background
    // report turn rather than waiting 8s behind it.
    let t0 = Instant::now();
    h.cmd(Command::Send { slug: "demo".into(), target: Target::Coordinator, text: "urgent question".into(), mode: SendMode::Steer });
    h.wait("immediate answer lands", 6.0, |h| {
        h.conv().iter().any(|e| e.kind() == "coordinator" && e.text().contains("Immediate answer."))
    });
    assert!(t0.elapsed().as_secs_f64() < 5.0, "user message waited behind background report turn ({:?})", t0.elapsed());

    // And the preempted thread_reports turn must be re-queued and still complete afterwards.
    h.wait("re-queued report still finishes", 20.0, |h| {
        let idle = h.events.iter().rev().find_map(|e| if let UiEvent::CoordState { busy, .. } = e { Some(!*busy) } else { None }).unwrap_or(false);
        idle && h.conv().iter().any(|e| e.kind() == "coordinator" && e.text().contains("Report processed."))
    });

    // Restarting after a preemption must NOT mistake the preempted turn for a crash.
    let turns_dir = h.home.join("projects/demo/coordinator/turns");
    for e in std::fs::read_dir(&turns_dir).unwrap().flatten() {
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(e.path()).unwrap()).unwrap();
        assert_ne!(v["state"], "running", "turn journal left running: {}", e.path().display());
    }
    h.restart();
    h.wait("restarted cleanly", 10.0, |h| h.conv().iter().any(|e| e.text().contains("Report processed.")));
    assert!(!h.conv().iter().any(|e| e.kind() == "system" && e.text().contains("Loom quit while")), "preempted turn left stale running journal");
}

#[test]
fn f2_queue_then_steer_during_background_turn_preserves_message_order() {
    let rules = json!([
        coord("start worker", "Started.", json!([start("Worker", "do work")])),
        {"when": {"role": "coordinator", "event": "thread_reports"}, "delay_ms": 8000, "envelope": {"say": "Report processed.", "actions": []}},
        coord("first queued", "Reply 1.", json!([])),
        coord("second steered", "Reply 2.", json!([])),
        thread_rule("do work", json!([{"report": {"status": "done", "summary": "finished"}}])),
    ]);
    let mut h = H::with_config("ux-f2-order", rules, |c| c.report_batch_secs = 0);
    h.send("start worker");
    h.wait("background report turn running", 20.0, |h| {
        let busy = h.events.iter().rev().find_map(|e| if let UiEvent::CoordState { busy, .. } = e { Some(*busy) } else { None }).unwrap_or(false);
        h.state("t-0001") == Some(Idle) && busy
    });

    // Queue message 1 first, then Steer message 2 while the background turn is running.
    h.cmd(Command::Send { slug: "demo".into(), target: Target::Coordinator, text: "first queued".into(), mode: SendMode::Queue });
    h.wait("held message 1 recorded", 5.0, |h| {
        h.events.iter().rev().find_map(|e| if let UiEvent::CoordQueue { items, .. } = e { Some(items.len()) } else { None }) == Some(1)
    });
    h.cmd(Command::Send { slug: "demo".into(), target: Target::Coordinator, text: "second steered".into(), mode: SendMode::Steer });
    h.wait("both replies landed", 15.0, |h| {
        h.conv().iter().any(|e| e.kind() == "coordinator" && e.text().contains("Reply 1."))
            && h.conv().iter().any(|e| e.kind() == "coordinator" && e.text().contains("Reply 2."))
    });
    let conv = h.conv();
    let u1 = conv.iter().find(|e| e.kind() == "user" && e.text() == "first queued").unwrap().n;
    let u2 = conv.iter().find(|e| e.kind() == "user" && e.text() == "second steered").unwrap().n;
    let r1 = conv.iter().find(|e| e.kind() == "coordinator" && e.text().contains("Reply 1.")).unwrap().n;
    let r2 = conv.iter().find(|e| e.kind() == "coordinator" && e.text().contains("Reply 2.")).unwrap().n;
    assert!(u1 < u2, "queued message 1 (n={u1}) must precede steered message 2 (n={u2})");
    assert!(r1 < r2, "reply 1 (n={r1}) must land before reply 2 (n={r2})");
}

#[test]
fn f3_interrupt_and_background_quit_never_offer_send_again_for_replaced_message() {
    let rules = json!([
        {"when": {"role": "coordinator", "event_contains": "replaced msg"}, "delay_ms": 8000, "envelope": {"say": "Old.", "actions": []}},
        coord("replacement msg", "New.", json!([])),
        quiet_reports(),
    ]);
    let mut h = H::new("ux-f3-interrupt", rules);
    h.send("replaced msg");
    h.wait("first turn running", 10.0, |h| {
        h.events.iter().rev().find_map(|e| if let UiEvent::CoordState { busy, .. } = e { Some(*busy) } else { None }).unwrap_or(false)
    });
    // User explicitly replaces message A with message B via Interrupt (Cmd+Enter).
    h.cmd(Command::Send { slug: "demo".into(), target: Target::Coordinator, text: "replacement msg".into(), mode: SendMode::Interrupt });
    h.wait("replacement reply landed", 10.0, |h| {
        h.conv().iter().any(|e| e.kind() == "coordinator" && e.text().contains("New."))
    });

    // Simulate Loom quitting during a later background thread_reports turn.
    let turns_dir = h.home.join("projects/demo/coordinator/turns");
    std::fs::write(
        turns_dir.join("00099.json"),
        serde_json::to_string(&json!({"n": 99, "event": "thread_reports", "event_id": "r-99", "state": "running", "started": 1_700_000_001})).unwrap(),
    )
    .unwrap();
    h.restart();
    h.wait("recovery note recorded", 10.0, |h| {
        h.conv().iter().any(|e| e.kind() == "system" && e.text().contains("Loom quit while"))
    });
    assert!(
        !h.conv().iter().any(|e| e.status() == "interrupted_user"),
        "replaced message A or background report quit must not emit interrupted_user: {:?}",
        h.conv()
    );
}

#[test]
fn f1_landed_survives_load_review_on_squash_merged_pr_with_prs_off() {
    let rules = json!([
        coord("make branch", "Started.", json!([start("Squash PR", "do squash")])),
        quiet_reports(),
        thread_rule("do squash", work_script("squash.txt", "done")),
    ]);
    let mut h = H::new("ux-f1-squash", rules);
    h.send("make branch");
    h.wait("ready for review", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));

    // Shut down the hub first so shutdown doesn't overwrite our on-disk squash-merged state.
    h.hub.shutdown();
    // Simulate a PR squash-merged on GitHub (local main is NOT fast-forwarded so local git_facts
    // reports landed=false) and Pull requests turned off.
    let tpath = h.home.join("projects/demo/threads/t-0001/thread.json");
    let mut meta: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&tpath).unwrap()).unwrap();
    meta["state"] = json!("resolved");
    meta["reason"] = json!("Merged PR #42 on GitHub");
    meta["git"]["landed"] = json!(true);
    meta["pr"] = json!({"number": 42, "url": "https://example.invalid/pr/42", "state": "merged", "checked": 100});
    std::fs::write(&tpath, serde_json::to_string_pretty(&meta).unwrap()).unwrap();

    h.restart();
    h.wait("thread loaded", 10.0, |h| h.thread("t-0001").is_some_and(|t| t.git.landed));
    let mark = h.events.len();
    h.cmd(Command::LoadReview { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("review loaded", 10.0, |h| h.events[mark..].iter().any(|e| matches!(e, UiEvent::Review { .. })));
    let t = h.thread("t-0001").unwrap();
    assert!(t.git.landed, "LoadReview must not clear git.landed on a squash-merged PR");
    assert_eq!(t.reason(), "Merged PR #42 on GitHub");
}

#[test]
fn f3_interrupted_coordinator_user_message_records_asked_for_send_again() {
    let rules = json!([
        coord("hello", "Hi.", json!([])),
        quiet_reports(),
    ]);
    let mut h = H::new("ux-f3", rules);
    h.send("hello");
    h.wait("first reply", 10.0, |h| h.conv().iter().any(|e| e.kind() == "coordinator"));

    // Simulate Loom quitting mid-turn on user message #3.
    let orig = "also don't know what to do with PRs 156 and 158";
    let conv_path = h.home.join("projects/demo/conversation.jsonl");
    let mut entries: Vec<serde_json::Value> = std::fs::read_to_string(&conv_path)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let user_n = entries.iter().filter_map(|e| e["n"].as_u64()).max().unwrap_or(0) + 1;
    entries.push(json!({"n": user_n, "ts": 1_700_000_000, "kind": "user", "text": orig}));
    let body = entries.iter().map(|e| serde_json::to_string(e).unwrap()).collect::<Vec<_>>().join("\n") + "\n";
    std::fs::write(&conv_path, body).unwrap();

    let turns_dir = h.home.join("projects/demo/coordinator/turns");
    std::fs::create_dir_all(&turns_dir).unwrap();
    std::fs::write(
        turns_dir.join("00099.json"),
        serde_json::to_string(&json!({
            "n": 99,
            "event": "user_message",
            "event_id": format!("m-{user_n}"),
            "state": "running",
            "started": 1_700_000_001
        }))
        .unwrap(),
    )
    .unwrap();

    // Restart Hub on the same home: recovery must emit a system entry carrying the cut-off
    // message in `interrupted`, without automatically re-sending it.
    h.restart();
    h.wait("recovery note recorded", 10.0, |h| {
        h.conv().iter().any(|e| e.kind() == "system" && !e.field::<String>("interrupted").is_empty())
    });
    let note = h.conv().into_iter().find(|e| e.kind() == "system" && !e.field::<String>("interrupted").is_empty()).unwrap();
    assert_eq!(note.field::<String>("interrupted"), orig);
    assert!(note.text().contains("not re-sent"), "{}", note.text());
}

#[test]
fn f4_suggested_code_threads_inherit_repo_and_never_demote_to_research() {
    let rules = json!([
        coord("start audit", "Started.", json!([start("Audit", "run audit")])),
        quiet_reports(),
        thread_rule("run audit", json!([
            {"report": {
                "status": "done",
                "summary": "Found a fix to make.",
                "suggest_threads": [
                    {"title": "Fix log cards", "prompt": "Compact the log cards.", "repo": null, "kind": "code"}
                ]
            }}
        ])),
        thread_rule("Compact the log cards", work_script("fixed.txt", "done")),
    ]);
    let mut h = H::new("ux-f4", rules);
    h.send("start audit");
    h.wait("suggestion card shown", 20.0, |h| {
        h.conv().iter().any(|e| e.kind() == "suggestions" && !e.items().is_empty())
    });
    let sugg_entry = h.conv().into_iter().find(|e| e.kind() == "suggestions").unwrap();
    assert_eq!(sugg_entry.items()[0].repo.as_deref(), Some("demo"), "suggested code thread must inherit repo");

    h.cmd(Command::StartSuggestion { slug: "demo".into(), entry: sugg_entry.n, index: Some(0) });
    h.wait("suggested code thread started and ready", 20.0, |h| {
        h.threads().iter().any(|t| t.title == "Fix log cards" && t.state.kind() == ReadyForReview)
    });
    let t = h.threads().into_iter().find(|t| t.title == "Fix log cards").unwrap();
    assert_eq!(t.kind(), loom_core::model::ThreadKind::Code);
    assert_eq!(t.repo(), Some("demo"));
    assert!(t.branch().is_some(), "code thread must have a worktree branch");
}

#[test]
fn f7_coordinator_errors_and_invalid_remember_never_leak_engine_words() {
    let rules = json!([
        coord("bad remember", "Noted.", json!([
            {"type": "remember", "title": "Incomplete"}
        ])),
        {"when": {"role": "coordinator", "event": "thread_reports"}, "fail": "fetch failed: connect ECONNREFUSED 127.0.0.1:59903"},
        coord("start one", "Started.", json!([start("One", "do one")])),
        thread_rule("do one", json!([{"report": {"status": "done", "summary": "done"}}])),
    ]);
    let mut h = H::new("ux-f7", rules);
    h.send("bad remember");
    h.wait("reply landed", 10.0, |h| h.conv().iter().any(|e| e.kind() == "coordinator" && e.text().contains("Noted.")));
    for e in h.conv() {
        assert!(!e.text().contains("missing field"), "raw serde error leaked into chat: {:?}", e.text());
        assert!(!e.text().contains("Invalid `remember`"), "raw action error leaked: {:?}", e.text());
    }

    h.send("start one");
    h.wait("report error note posted", 20.0, |h| {
        h.conv().iter().any(|e| e.kind() == "system" && e.text().contains("thread updates"))
    });
    let sys = h.conv().into_iter().find(|e| e.kind() == "system" && e.text().contains("thread updates")).unwrap();
    assert!(!sys.text().contains("thread_reports"), "raw event name leaked: {}", sys.text());
    assert!(!sys.text().contains("127.0.0.1"), "raw socket addr leaked: {}", sys.text());
    assert!(sys.text().contains("could not connect"), "expected plain connection reason: {}", sys.text());
}

#[cfg(test)]
fn assert_faultfs_frecency_atomic(home: &std::path::Path) {
    use loom_core::model::UiPrefs;
    use loom_core::search::FrecencyEntry;
    use loom_core::store::{FaultFs, FaultKind, FsOp, Store};
    use std::sync::Arc;

    let dir = home.join("fault-frecency");
    std::fs::create_dir_all(&dir).expect("create dir");
    let state_path = dir.join("state.json");
    let mut initial = UiPrefs::default();
    initial.palette_frecency.insert("cmd:open_settings".into(), FrecencyEntry { score: 2.0, last_ts: 1_700_000_000 });
    Store::new(&dir).write_json(&state_path, &initial).expect("write initial state");

    let fault = Arc::new(FaultFs::os());
    fault.fail_next(FsOp::WriteTmp, Some("state.json"), FaultKind::Eio);
    let faulty_store = Store::with_fs(&dir, fault);
    let mut next = initial.clone();
    next.palette_frecency.insert("cmd:new_project".into(), FrecencyEntry { score: 5.0, last_ts: 1_700_000_100 });
    assert!(faulty_store.write_json(&state_path, &next).is_err(), "injected EIO must fail atomic save");
    let surviving: UiPrefs = Store::new(&dir).read_json(&state_path).expect("read surviving state");
    assert_eq!(surviving.palette_frecency, initial.palette_frecency);
}

#[test]
fn palette_search_messages_fences_stale_seq_faultfs_keeps_state_atomic_and_friction_op_works() {
    use loom_core::hub::{Command, FrictionOp, PaletteOp, UiEvent};
    use loom_core::model::FrictionEntry;

    let rules = json!([
        coord("alpha needle", "Coordinator answered about checkout rate-limit.", json!([])),
        coord("beta needle", "Coordinator answered about token expiry.", json!([])),
    ]);
    let mut h = H::new("ux-search-palette", rules);
    h.send("alpha needle");
    h.wait("first reply", 10.0, |h| h.conv().iter().any(|e| e.text().contains("rate-limit")));
    h.send("beta needle");
    h.wait("second reply", 10.0, |h| h.conv().iter().any(|e| e.text().contains("token expiry")));

    h.cmd(Command::Palette(PaletteOp::SearchMessages { slug: "demo".into(), seq: 1, query: "rate-limit".into() }));
    h.cmd(Command::Palette(PaletteOp::SearchMessages { slug: "demo".into(), seq: 2, query: "alpha".into() }));
    h.cmd(Command::Palette(PaletteOp::SearchMessages { slug: "demo".into(), seq: 3, query: "token expiry".into() }));
    h.wait("seq 3 message search result", 10.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::MessageSearch { slug, seq: 3, hits, .. } if slug == "demo" && !hits.is_empty())));
    let last = h.events.iter().rev().find_map(|e| if let UiEvent::MessageSearch { seq, query, hits, .. } = e { Some((*seq, query.clone(), hits.clone())) } else { None }).unwrap();
    assert_eq!((last.0, last.1.as_str()), (3, "token expiry"));
    assert!(last.2.iter().any(|hit| hit.snippet.to_lowercase().contains("token expiry")));

    let f1 = FrictionEntry { ts: 100, thread: "t-0001".into(), turn: 1, what: "first".into(), evidence: "exit 1".into() };
    let f2 = FrictionEntry { ts: 200, thread: "t-0002".into(), turn: 2, what: "second".into(), evidence: "exit 2".into() };
    let friction_len = |h: &H| h.events.iter().rev().find_map(|e| if let UiEvent::Friction { slug, entries } = e && slug == "demo" { Some(entries.len()) } else { None });
    h.cmd(Command::Friction { slug: "demo".into(), op: FrictionOp::Restore(vec![f1.clone(), f2]) });
    h.wait("2 friction entries restored", 5.0, |h| friction_len(h) == Some(2));
    h.cmd(Command::Friction { slug: "demo".into(), op: FrictionOp::Dismiss(f1) });
    h.wait("1 friction entry left", 5.0, |h| friction_len(h) == Some(1));
    h.cmd(Command::Friction { slug: "demo".into(), op: FrictionOp::DismissAll });
    h.wait("0 friction entries left", 5.0, |h| friction_len(h) == Some(0));

    assert_faultfs_frecency_atomic(&h.home);
}

#[test]
fn nit_edit_writes_single_line_checkpoints_without_clobbering_turn_ref_and_reverts_cleanly() {
    use loom_core::checkpoint::{Checkpoint, CheckpointKind, RevertWhat};
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    let rules = json!([
        coord("build", "Started.", json!([start("Build it", "turn one")])),
        quiet_reports(),
        thread_rule(
            "turn one",
            json!([
                {"fs": {"write": "a.txt", "content": "one\ntwo\nthree\n"}},
                {"git_commit": "one"},
                {"report": {"status": "done", "summary": "Did turn one"}}
            ]),
        ),
    ]);
    let mut h = H::new("nit-edit-ok", rules);
    h.send("build it");
    let cp_path = h.store.thread_dir("demo", "t-0001").join("checkpoints.jsonl");
    let read_cps = || loom_core::store::read_jsonl::<Checkpoint>(&cp_path);
    h.wait("turn 1 checkpoint persisted", 25.0, |h| {
        h.state("t-0001") == Some(ReadyForReview)
            && read_cps().iter().any(|c| c.kind == CheckpointKind::Turn && c.turn == 1 && c.oid.is_some())
    });

    let wt = std::path::PathBuf::from(&h.thread("t-0001").unwrap().cwd);
    let target = wt.join("a.txt");
    #[cfg(unix)]
    {
        // Set executable bit and capture a known mode before the inline nit edit.
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let turn1 = read_cps().into_iter().find(|c| c.kind == CheckpointKind::Turn && c.turn == 1).unwrap();
    let turn1_ref = turn1.refname.clone().unwrap();
    let turn1_oid = turn1.oid.clone().unwrap();
    assert_eq!(turn1_ref, "refs/loom/checkpoints/demo/t-0001/0001");

    // Edit line 2 via Command::EditDiffLine.
    h.cmd(Command::EditDiffLine {
        slug: "demo".into(),
        tid: "t-0001".into(),
        path: "a.txt".into(),
        line: 2,
        expected: "two".into(),
        replacement: "TWO".into(),
    });
    h.wait("nit edit saved and review refreshed", 15.0, |h| {
        h.events.iter().any(|e| matches!(e, UiEvent::WriteOk { key } if key == "nit-edit"))
            && h.events.iter().any(|e| matches!(e, UiEvent::Review { diff, .. } if diff.contains("+TWO")))
            && read_cps().iter().any(|c| c.kind == CheckpointKind::ReviewEdit && c.oid.is_some())
    });

    assert_eq!(std::fs::read_to_string(&target).unwrap(), "one\nTWO\nthree\n");
    #[cfg(unix)]
    assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o755, "file mode preserved");

    // Critical invariant: ReviewEdit uses a unique ref and never overwrites the prior turn ref.
    let edit_cp = read_cps().into_iter().find(|c| c.kind == CheckpointKind::ReviewEdit).unwrap();
    let edit_ref = edit_cp.refname.clone().unwrap();
    assert!(edit_ref.starts_with("refs/loom/checkpoints/demo/t-0001/0001-edit-"), "unexpected edit ref: {edit_ref}");
    assert_eq!(git(&h.repo, &["rev-parse", &turn1_ref]), turn1_oid, "turn 1 ref must remain intact");
    assert_ne!(git(&h.repo, &["rev-parse", &edit_ref]), turn1_oid);

    // Reverting files to turn 1 succeeds cleanly without a "changed outside the thread" conflict.
    h.cmd(Command::Revert { slug: "demo".into(), tid: "t-0001".into(), id: turn1.id, what: RevertWhat::Files });
    h.wait("reverted to turn 1", 15.0, |h| h.toasts().iter().any(|t| t.starts_with("Reverted files to turn 1")));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "one\ntwo\nthree\n");
}

#[cfg(test)]
fn expect_nit_edit_err(h: &mut H, err_count: &mut usize, cmd: Command, needle: &str) {
    let target_n = *err_count + 1;
    h.cmd(cmd);
    h.wait("nit-edit write error", 10.0, |h| h.events.iter().filter(|e| matches!(e, UiEvent::WriteError { key, .. } if key == "nit-edit")).count() >= target_n);
    let msg = h.events.iter().rev().find_map(|e| if let UiEvent::WriteError { key, message } = e && key == "nit-edit" { Some(message.clone()) } else { None }).expect("write error message");
    assert!(msg.to_lowercase().contains(needle), "expected `{needle}` in `{msg}`");
    *err_count = target_n;
}

#[test]
fn nit_edit_refuses_path_traversal_symlink_escape_multiline_and_cas_mismatch() {
    use loom_core::checkpoint::{Checkpoint, CheckpointKind};

    let rules = json!([
        coord("build", "Started.", json!([start("Build it", "turn one")])),
        quiet_reports(),
        thread_rule("turn one", json!([{"fs": {"write": "a.txt", "content": "one\ntwo\nthree\n"}}, {"git_commit": "one"}, {"report": {"status": "done", "summary": "Did turn one"}}])),
    ]);
    let mut h = H::new("nit-edit-guards", rules);
    h.send("build it");
    let cp_path = h.store.thread_dir("demo", "t-0001").join("checkpoints.jsonl");
    h.wait("turn 1 checkpoint persisted", 25.0, |h| {
        h.state("t-0001") == Some(ReadyForReview) && loom_core::store::read_jsonl::<Checkpoint>(&cp_path).iter().any(|c| c.kind == CheckpointKind::Turn && c.oid.is_some())
    });

    let wt = std::path::PathBuf::from(&h.thread("t-0001").unwrap().cwd);
    let outside = h.home.join("outside.txt");
    std::fs::write(&outside, "secret\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, wt.join("escape.txt")).unwrap();

    let mut err_count = 0usize;
    let edit_cmd = |path: String, line, expected: &str, replacement: &str| Command::EditDiffLine {
        slug: "demo".into(), tid: "t-0001".into(), path, line, expected: expected.into(), replacement: replacement.into(),
    };
    expect_nit_edit_err(&mut h, &mut err_count, edit_cmd("../outside.txt".into(), 1, "secret", "pwned"), "outside");
    expect_nit_edit_err(&mut h, &mut err_count, edit_cmd(outside.display().to_string(), 1, "secret", "pwned"), "outside");
    #[cfg(unix)]
    expect_nit_edit_err(&mut h, &mut err_count, edit_cmd("escape.txt".into(), 1, "secret", "pwned"), "outside");
    expect_nit_edit_err(&mut h, &mut err_count, edit_cmd("a.txt".into(), 2, "two", "a\nb"), "single line");
    expect_nit_edit_err(&mut h, &mut err_count, edit_cmd("a.txt".into(), 2, "wrong", "TWO"), "changed on disk");
    assert_eq!(std::fs::read_to_string(wt.join("a.txt")).unwrap(), "one\ntwo\nthree\n");
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "secret\n");
}
