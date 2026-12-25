//! Phase 3 lane B (Q4) hub behaviour, against the fake CLI: each thread's merge checks, the
//! merge guard they hold, "Add as merge check" from a diff comment, the move of the old
//! project-wide todo list, and the coordinator's suggested checks.

mod common;
use common::*;
use loom_core::hub::{Command, SendMode, Target, UiEvent};
use loom_core::model::StateKind::*;
use loom_core::checks::{Check, CheckPatch, Origin, Status};
use serde_json::json;

/// t-0001's merge checks, as on disk.
fn checks(h: &H) -> Vec<Check> {
    h.store.checks("demo", "t-0001")
}

fn comments_on(h: &H, tid: &str) -> Vec<loom_core::comments::DiffComment> {
    loom_core::store::read_json(&h.store.thread_dir("demo", tid).join("comments.json")).unwrap_or_default()
}

// ---- merge checks ----------------------------------------------------------------------------

fn merge_rules() -> serde_json::Value {
    json!([
        coord("build", "Started.", json!([start("Add file", "job add")])),
        quiet_reports(),
        thread_rule("job add", work_script("new.txt", "Added new.txt")),
    ])
}

#[cfg(test)]
/// A thread with one commit ready for review, so it can be merged.
fn ready(name: &str, extra: serde_json::Value) -> H {
    let mut rules = merge_rules();
    rules.as_array_mut().expect("merge rules JSON array").extend(extra.as_array().cloned().unwrap_or_default());
    let mut h = H::new(name, rules);
    h.send("build the file");
    h.wait("ready for review", 30.0, |h| h.state("t-0001") == Some(ReadyForReview));
    h
}

#[test]
fn checks_are_added_checked_edited_and_deleted_per_thread_and_survive_a_restart() {
    let mut h = ready("q4-checks", json!([]));
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "  Update the\nchangelog ".into() });
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Add a regression test".into() });
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "   ".into() });
    // A thread that does not exist has no list.
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0099".into(), text: "Nowhere".into() });
    h.wait("two checks", 5.0, |h| checks(h).len() == 2);
    assert!(h.store.thread_dir("demo", "t-0001").join("checks.json").exists(), "a thread's checks live with the thread");
    assert!(!h.store.project_dir("demo").join("todos.json").exists(), "there is no project-wide list");
    assert!(!h.store.thread_dir("demo", "t-0099").join("checks.json").exists());
    let t = checks(&h);
    assert_eq!((t[0].id, t[0].text.as_str(), t[0].done()), (1, "Update the changelog", false));
    assert_eq!((t[1].id, t[1].created), (2, T0));

    h.cmd(Command::UpdateCheck { slug: "demo".into(), tid: "t-0001".into(), id: 1, patch: CheckPatch { done: Some(true), ..CheckPatch::default() } });
    h.cmd(Command::UpdateCheck { slug: "demo".into(), tid: "t-0001".into(), id: 1, patch: CheckPatch { text: Some("Update CHANGELOG.md".into()), ..CheckPatch::default() } });
    h.wait("checked and edited", 5.0, |h| {
        let t = checks(h);
        t[0].done() && t[0].text == "Update CHANGELOG.md" && !t[1].done()
    });
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Third".into() });
    h.cmd(Command::DeleteCheck { slug: "demo".into(), tid: "t-0001".into(), id: 2 });
    h.wait("deleted", 5.0, |h| checks(h).iter().map(|t| t.id).collect::<Vec<_>>() == [1, 3]);
    h.wait("the event the UI is sent", 5.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::Checks { tid, items, .. } if tid == "t-0001" && items.len() == 2 && items[1].text == "Third")));

    // Undo puts a deleted check back in its place, as it was; a taken id moves to the next free one.
    let gone = { let mut c = Check::new(2, "Back again", loom_core::checks::Origin::User, T0); c.set_done(true); c };
    h.cmd(Command::RestoreCheck { slug: "demo".into(), tid: "t-0001".into(), check: Box::new(gone.clone()) });
    h.wait("restored in its place", 5.0, |h| checks(h).iter().map(|t| (t.id, t.done())).collect::<Vec<_>>() == [(1, true), (2, true), (3, false)]);
    // Restoring a check that is still there makes no duplicate.
    h.cmd(Command::RestoreCheck { slug: "demo".into(), tid: "t-0001".into(), check: Box::new(gone.clone()) });
    let other = Check { text: "Another deleted one".into(), ..gone };
    h.cmd(Command::RestoreCheck { slug: "demo".into(), tid: "t-0001".into(), check: Box::new(other) });
    h.wait("a taken id moves on", 5.0, |h| checks(h).iter().map(|t| t.id).collect::<Vec<_>>() == [1, 2, 3, 4]);
    assert_eq!(checks(&h).iter().filter(|t| t.text == "Back again").count(), 1, "a check still there is not restored twice");
    h.cmd(Command::DeleteCheck { slug: "demo".into(), tid: "t-0001".into(), id: 2 });
    h.cmd(Command::DeleteCheck { slug: "demo".into(), tid: "t-0001".into(), id: 4 });
    h.wait("deleted again", 5.0, |h| checks(h).iter().map(|t| t.id).collect::<Vec<_>>() == [1, 3]);

    h.restart();
    h.cmd(Command::OpenProject { slug: "demo".into() });
    h.wait("the list after a restart", 10.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::Checks { tid, items, .. } if tid == "t-0001" && items.iter().map(|t| t.id).collect::<Vec<_>>() == [1, 3] && items[0].done())));
}

#[test]
fn a_damaged_safeguards_file_refuses_the_merge_instead_of_reading_as_no_safeguards() {
    let mut h = ready("q4-unreadable", json!([]));
    let base_before = git(&h.repo, &["rev-parse", "main"]);
    let path = h.store.checks_path("demo", "t-0001");
    std::fs::write(&path, "[{\"id\":1,\"text\":").unwrap();
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("the refusal", 10.0, |h| h.toasts().iter().any(|t| t.starts_with("Merge waits") && t.contains("could not be read")));
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(h.state("t-0001"), Some(ReadyForReview), "the merge never started");
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), base_before);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "[{\"id\":1,\"text\":", "the damaged file is left for the person to repair");
    // Known good: with the file gone (no safeguards at all) the same merge goes through.
    std::fs::remove_file(&path).unwrap();
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("merged", 15.0, |h| h.state("t-0001") == Some(Resolved));
}

#[test]
fn an_open_check_refuses_its_threads_merge_by_name_and_checking_it_lets_the_same_merge_through() {
    let mut h = ready("q4-guard", json!([]));
    let base_before = git(&h.repo, &["rev-parse", "main"]);
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Add a regression test".into() });
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Update the changelog".into() });
    h.cmd(Command::UpdateCheck { slug: "demo".into(), tid: "t-0001".into(), id: 2, patch: CheckPatch { done: Some(true), ..CheckPatch::default() } });
    h.wait("two checks, one done", 5.0, |h| checks(h).len() == 2 && checks(h)[1].done());

    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("the refusal", 10.0, |h| h.toasts().iter().any(|t| t.starts_with("Merge waits")));
    let refusal = h.toasts().into_iter().find(|t| t.starts_with("Merge waits")).unwrap();
    assert_eq!(refusal, "Merge waits for 1 safeguard: \"Add a regression test\".", "names the unsettled safeguard, and only it");
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(h.state("t-0001"), Some(ReadyForReview), "the merge never started");
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), base_before, "the base branch is untouched");
    assert!(!h.repo.join("new.txt").exists());

    // Check the last one off: the same merge goes through.
    h.cmd(Command::UpdateCheck { slug: "demo".into(), tid: "t-0001".into(), id: 1, patch: CheckPatch { done: Some(true), ..CheckPatch::default() } });
    h.wait("checked", 5.0, |h| checks(h)[0].done());
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("merged", 15.0, |h| h.state("t-0001") == Some(Resolved));
    assert!(h.repo.join("new.txt").exists(), "the work is on main");
    assert_ne!(git(&h.repo, &["rev-parse", "main"]), base_before);
    assert_eq!(h.toasts().iter().filter(|t| t.starts_with("Merge waits")).count(), 1);
}

#[test]
fn another_threads_open_check_refuses_nothing() {
    let mut h = ready("q4-other", json!([]));
    // A check on another thread's list (written as the hub would) does not hold this merge.
    let other = loom_core::checks::Check::new(1, "Only for t-0002", loom_core::checks::Origin::User, 0);
    h.store.save_checks("demo", "t-0002", &[other]).unwrap();
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("merged", 15.0, |h| h.state("t-0001") == Some(Resolved));
    assert!(h.repo.join("new.txt").exists());
    assert!(!h.toasts().iter().any(|t| t.starts_with("Merge waits")));
}

// ---- a merge check from a diff comment ---------------------------------------------------------

#[test]
fn a_diff_comment_becomes_a_check_that_links_to_it_and_the_comment_stays() {
    let mut h = ready("q4-comment", json!([]));
    let add = |path: &str, side: loom_core::comments::Side, line: u32, end_line: u32, text: &str| Command::Comment { slug: "demo".into(), tid: "t-0001".into(), op: loom_core::comments::CommentOp::Add { path: path.into(), side, line, end_line, line_text: "ok".into(), text: text.into() } };
    h.cmd(add("new.txt", loom_core::comments::Side::New, 1, 1, "Explain why this file exists."));
    h.cmd(add("src/a.rs", loom_core::comments::Side::New, 12, 15, "Split this function."));
    h.cmd(add("README.md", loom_core::comments::Side::Old, 1, 1, "Keep the greeting."));
    h.cmd(add("README.md", loom_core::comments::Side::Old, 3, 5, "These lines were useful."));
    h.wait("four comments", 5.0, |h| comments_on(h, "t-0001").len() == 4);

    for comment in 1..=4 {
        h.cmd(Command::CheckFromComment { slug: "demo".into(), tid: "t-0001".into(), comment });
    }
    // The same comment twice makes one check.
    h.cmd(Command::CheckFromComment { slug: "demo".into(), tid: "t-0001".into(), comment: 1 });
    h.wait("four checks", 5.0, |h| checks(h).len() == 4);
    h.wait("the duplicate is said", 5.0, |h| h.toasts().iter().any(|t| t == "The comment on new.txt:1 is already a merge check."));
    let t = checks(&h);
    let refs: Vec<String> = t.iter().map(|t| t.source.as_ref().unwrap().reference()).collect();
    assert_eq!(refs, ["new.txt:1", "src/a.rs:12-15", "README.md:1 (removed line)", "README.md:3-5 (removed lines)"]);
    assert_eq!(t[0].text, "Explain why this file exists.");
    let src = t[0].source.as_ref().unwrap();
    assert_eq!((src.thread.as_str(), src.comment, src.line_text.as_str()), ("t-0001", 1, "ok"));
    // The comment stays on its thread, open, so it can still be sent.
    assert_eq!(comments_on(&h, "t-0001").len(), 4);
    assert!(comments_on(&h, "t-0001").iter().all(|c| c.is_open()));
    assert!(h.toasts().iter().any(|t| t == "Added a merge check from the comment on new.txt:1."));
    // The new check guards the merge like any other.
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("refused", 10.0, |h| h.toasts().iter().any(|t| t.contains("\"Explain why this file exists.\"")));
    // Survives a restart with its reference.
    h.restart();
    h.wait("project back", 10.0, |h| h.thread("t-0001").is_some());
    assert_eq!(checks(&h)[1].source.as_ref().unwrap().reference(), "src/a.rs:12-15");
}

#[test]
fn undoing_a_comment_checks_delete_after_the_comment_became_a_check_again_keeps_one_check() {
    let mut h = ready("q4-comment-undo", json!([]));
    h.cmd(Command::Comment { slug: "demo".into(), tid: "t-0001".into(), op: loom_core::comments::CommentOp::Add { path: "new.txt".into(), side: loom_core::comments::Side::New, line: 1, end_line: 1, line_text: "ok".into(), text: "Explain this.".into() } });
    h.wait("the comment", 5.0, |h| comments_on(h, "t-0001").len() == 1);
    let cid = comments_on(&h, "t-0001")[0].id;
    h.cmd(Command::CheckFromComment { slug: "demo".into(), tid: "t-0001".into(), comment: cid });
    h.wait("the check", 5.0, |h| checks(h).len() == 1);
    let gone = checks(&h)[0].clone();
    h.cmd(Command::DeleteCheck { slug: "demo".into(), tid: "t-0001".into(), id: gone.id });
    h.wait("deleted", 5.0, |h| checks(h).is_empty());
    h.cmd(Command::CheckFromComment { slug: "demo".into(), tid: "t-0001".into(), comment: cid });
    h.wait("a check from the comment again", 5.0, |h| checks(h).len() == 1);
    // The Undo toast of the first delete is still up; pressing it restores nothing.
    h.cmd(Command::RestoreCheck { slug: "demo".into(), tid: "t-0001".into(), check: Box::new(gone) });
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Barrier".into() });
    h.wait("the barrier", 5.0, |h| checks(h).iter().any(|t| t.text == "Barrier"));
    let linked = checks(&h).into_iter().filter(|t| t.source.as_ref().is_some_and(|s| s.comment == cid)).count();
    assert_eq!(linked, 1, "one check per comment");
    assert_eq!(checks(&h).len(), 2);
}

// ---- the coordinator's direct safeguards (`add_safeguards`, `suggest_checks` alias, `done_when`)

#[test]
fn add_safeguards_adds_directly_with_receipt_undo_and_legacy_alias() {
    let extra = json!([
        coord("before merging", "Added three safeguards.", json!([{"type": "add_safeguards", "thread": "t-0001", "safeguards": [
            {"text": "Add a regression test"},
            {"text": "Update the changelog"},
            {"text": "Ask design about the empty state"}
        ]}])),
        coord("second batch", "Added two more via alias.", json!([{"type": "suggest_checks", "thread": "t-0001", "checks": [
            {"text": "Add a regression test"},
            {"text": "One"},
            {"text": "Two"}
        ]}])),
    ]);
    let mut h = ready("q4-suggest", extra);
    h.send("what should we do before merging?");
    h.wait("the receipt", 15.0, |h| h.conv().iter().any(|e| e.kind() == "safeguards_receipt"));
    h.settle();
    assert!(!h.conv().iter().any(|e| e.kind() == "check_suggestions"), "no check_suggestions card is ever emitted");
    let receipt = h.conv().into_iter().find(|e| e.kind() == "safeguards_receipt").unwrap();
    assert_eq!((receipt.status().as_str(), receipt.items().len(), receipt.thread()), ("applied", 3, Some("t-0001")));
    assert_eq!(receipt.items()[0].title, "Add a regression test");
    let list = checks(&h);
    assert_eq!(list.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(), ["Add a regression test", "Update the changelog", "Ask design about the empty state"]);
    assert!(list.iter().all(|c| c.origin == Origin::Coordinator && c.status == Status::Open));
    let dispatch = std::fs::read_to_string(h.store.project_dir("demo").join("dispatch.jsonl")).unwrap_or_default();
    assert!(dispatch.contains("3 safeguard(s) added to t-0001"), "{dispatch}");

    // The coordinator sees the thread's safeguard states in `<threads>` on its next turn, and the
    // legacy `suggest_checks` alias deduplicates against existing checks and adds the new ones.
    h.send("a second batch please");
    h.wait("the second receipt", 15.0, |h| h.conv().iter().filter(|e| e.kind() == "safeguards_receipt").count() == 2);
    let turns = h.store.project_dir("demo").join("coordinator/turns");
    let mut files: Vec<_> = std::fs::read_dir(&turns).unwrap().flatten().map(|e| e.path()).collect();
    files.sort();
    // A thread report can start a later coordinator turn, so take the turn that carries the message.
    let last = files.iter().map(|f| std::fs::read_to_string(f).unwrap()).rfind(|t| t.contains("a second batch please")).expect("a coordinator turn carries the message");
    assert!(last.contains(r#"safeguards (0 of 3 settled; Land blocked by 3 unsettled): [Open] \"Add a regression test\", [Open] \"Update the changelog\", [Open] \"Ask design about the empty state\""#), "{last}");
    assert_eq!(checks(&h).iter().map(|t| t.text.as_str()).collect::<Vec<_>>(), ["Add a regression test", "Update the changelog", "Ask design about the empty state", "One", "Two"]);

    // Undo on the second receipt removes only the two safeguards it added, and is idempotent.
    let second = h.conv().into_iter().filter(|e| e.kind() == "safeguards_receipt").nth(1).unwrap();
    assert_eq!(second.items().len(), 2, "duplicate was skipped");
    h.cmd(Command::UndoSafeguards { slug: "demo".into(), entry: second.n });
    h.wait("undone", 5.0, |h| checks(h).len() == 3 && h.conv().iter().any(|e| e.n == second.n && e.status() == "undone"));
    h.cmd(Command::UndoSafeguards { slug: "demo".into(), entry: second.n });
    std::thread::sleep(std::time::Duration::from_millis(150));
    assert_eq!(checks(&h).len(), 3, "re-running undo removes nothing else");

    // Legacy `check_suggestions` entries stored before S5 still decode cleanly into `ConvEntry`.
    let legacy = <loom_core::model::ConvEntry as loom_core::store::Line>::parse(
        &json!({
            "n": 99, "ts": 1000, "kind": "check_suggestions", "text": "", "thread": "t-0001", "status": "open",
            "items": [{"title": "Old check", "prompt": "", "kind": "check"}]
        })
        .to_string(),
    );
    assert_eq!((legacy.kind().as_str(), legacy.items().len(), legacy.items()[0].title.as_str()), ("check_suggestions", 1, "Old check"));
}

#[test]
fn done_when_on_a_started_or_suggested_thread_adds_safeguards_directly() {
    let mut start = common::start("Fix login", "job login. Done when: the test passes");
    start["done_when"] = json!(["The login test passes 20 runs in a row", "  ", "CHANGELOG.md has an entry"]);
    let sug = json!({"type": "suggest_threads", "items": [{"title": "Audit dates", "prompt": "job audit", "repo": "demo", "done_when": ["Every Date.now() test is listed"]}, {"title": "No criteria", "prompt": "job plain", "repo": "demo", "done_when": null}]});
    let rules = json!([coord("fix login", "Started.", json!([start])), coord("propose", "Two ideas.", json!([sug])), quiet_reports(), thread_rule("job", work_script("x.txt", "ok"))]);
    let mut h = H::new("done-when", rules);
    h.send("fix login");
    h.wait("t-0001 finished", 15.0, |h| h.state("t-0001") == Some(ReadyForReview));
    h.settle();
    assert!(!h.conv().iter().any(|e| e.kind() == "check_suggestions"), "done_when emits no suggestion card");
    let list = checks(&h);
    assert_eq!(list.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), ["The login test passes 20 runs in a row", "CHANGELOG.md has an entry"]);
    assert!(list.iter().all(|c| c.origin == Origin::Coordinator && c.status == Status::Open));
    let brief = std::fs::read_to_string(h.store.thread_dir("demo", "t-0001").join("brief.md")).unwrap();
    assert!(brief.contains("The login test passes 20 runs in a row") && brief.contains("CHANGELOG.md has an entry"), "brief.md carries done_when safeguards on turn 1:\n{brief}");

    // A suggestion carries its criteria; pressing Start adds them directly on the thread it became,
    // and a null list adds nothing without dropping the item.
    h.send("propose more");
    h.wait("the suggestions", 15.0, |h| h.conv().iter().any(|e| e.kind() == "suggestions"));
    let s = h.conv().into_iter().find(|e| e.kind() == "suggestions").unwrap();
    assert_eq!(s.items().len(), 2);
    assert_eq!(s.items()[0].done_when, ["Every Date.now() test is listed"]);
    h.cmd(Command::StartSuggestion { slug: "demo".into(), entry: s.n, index: None });
    h.wait("both started", 15.0, |h| h.threads().len() == 3 && !h.store.checks("demo", "t-0002").is_empty());
    h.settle();
    assert!(!h.conv().iter().any(|e| e.kind() == "check_suggestions"), "no check_suggestions card is ever created");
    let t2 = h.store.checks("demo", "t-0002");
    assert_eq!(t2.len(), 1);
    assert_eq!((t2[0].text.as_str(), t2[0].origin, t2[0].status), ("Every Date.now() test is listed", Origin::Coordinator, Status::Open));
    assert!(h.store.checks("demo", "t-0003").is_empty(), "the thread with no criteria gets no safeguards");
}

#[test]
fn a_thread_is_shown_its_own_merge_checks_in_brief_and_on_updates() {
    let mut h = ready(
        "q4-thread-sees-checks",
        json!([
            thread_rule("follow up", json!([{"report": {"summary": "Handled.", "status": "done"}}])),
        ]),
    );
    // Disable auto-nudge here so each follow-up turn is driven explicitly by the test.
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: loom_core::hub::ProjectEdit::SafeguardNudge(false) });
    h.wait("nudge off", 5.0, |h| !h.eff().safeguard_nudge);
    // No safeguards at start: the brief still carries the rules, and says there are none.
    let brief_path = h.store.thread_dir("demo", "t-0001").join("brief.md");
    let brief = std::fs::read_to_string(&brief_path).unwrap();
    assert!(brief.contains("## Safeguards") && brief.contains("This thread has no safeguards yet."), "{brief}");

    // Add two merge checks (one plain, one from a diff comment) and check one off.
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Run the migration".into() });
    h.cmd(Command::Comment { slug: "demo".into(), tid: "t-0001".into(), op: loom_core::comments::CommentOp::Add { path: "new.txt".into(), side: loom_core::comments::Side::New, line: 1, end_line: 1, line_text: "hi".into(), text: "Explain the constant".into() } });
    h.wait("comment stored", 5.0, |h| comments_on(h, "t-0001").len() == 1);
    let cid = comments_on(&h, "t-0001")[0].id;
    h.cmd(Command::CheckFromComment { slug: "demo".into(), tid: "t-0001".into(), comment: cid });
    h.wait("two checks", 5.0, |h| checks(h).len() == 2);
    let second_id = checks(&h)[1].id;
    h.cmd(Command::UpdateCheck { slug: "demo".into(), tid: "t-0001".into(), id: second_id, patch: CheckPatch { done: Some(true), ..Default::default() } });
    h.wait("second check done", 5.0, |h| checks(h).iter().any(|c| c.id == second_id && c.done()));

    // Next message to the thread prepends <safeguards> with both, their ids and states, and the
    // diff reference. The tick is Confirmed.
    h.send_thread("t-0001", "follow up one");
    h.wait("turn 2 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2));
    let stdin = serde_json::to_string(&h.thread_calls("t-0001").last().unwrap()["stdin"]).unwrap();
    assert!(stdin.contains("<safeguards>"), "{stdin}");
    assert!(stdin.contains("- [1] Open · added by the user · Run the migration"), "{stdin}");
    assert!(stdin.contains(&format!("- [{second_id}] Confirmed by the user · from a diff comment · Explain the constant (new.txt:1)")), "{stdin}");

    // When checks have not changed, the next message does not repeat <safeguards>.
    let prev_blocks = stdin.matches("<safeguards>").count();
    h.send_thread("t-0001", "follow up two");
    h.wait("turn 3 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 3));
    let stdin2 = serde_json::to_string(&h.thread_calls("t-0001").last().unwrap()["stdin"]).unwrap();
    assert_eq!(stdin2.matches("<safeguards>").count(), prev_blocks, "unchanged checks are not repeated: {stdin2}");

    // Clearing all checks tells the thread they were cleared.
    for c in checks(&h) {
        h.cmd(Command::DeleteCheck { slug: "demo".into(), tid: "t-0001".into(), id: c.id });
    }
    h.wait("checks cleared", 5.0, |h| checks(h).is_empty());
    h.send_thread("t-0001", "follow up three");
    h.wait("turn 4 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 4));
    let stdin3 = serde_json::to_string(&h.thread_calls("t-0001").last().unwrap()["stdin"]).unwrap();
    assert!(stdin3.contains("All safeguards for this thread were removed."), "{stdin3}");

    // When a thread's brief is composed while checks already exist (e.g. after a restart/handoff
    // regenerates brief.md), brief.md lists them under `## Safeguards` and the next turn does not
    // duplicate it.
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Verify rollback".into() });
    h.wait("rollback check", 5.0, |h| checks(h).len() == 1);
    h.restart();
    std::fs::remove_file(&brief_path).unwrap();
    h.send_thread("t-0001", "follow up four");
    h.wait("turn 5 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 5));
    let brief2 = std::fs::read_to_string(&brief_path).unwrap();
    assert!(brief2.contains("## Safeguards") && brief2.contains("Open · added by the user · Verify rollback"), "{brief2}");
    let last_stdin = serde_json::to_string(&h.thread_calls("t-0001").last().unwrap()["stdin"]).unwrap();
    assert!(!last_stdin.contains("<safeguards>"), "already in brief.md, not duplicated: {last_stdin}");
}

#[test]
fn a_turn_adds_and_verifies_safeguards_pinned_to_its_head_and_a_commit_makes_them_stale() {
    use loom_core::checks::{Origin, ReceiptKind, Seen, Status};
    let mut h = ready(
        "safeguards-turn",
        json!([
            thread_rule("prove it", json!([
                {"tool": "Bash", "input": {"command": "cargo test -p loom-core checks"}, "result": "test result: ok. 9 passed"},
                {"report": {"status": "done", "summary": "Proved it.", "safeguards": [
                    {"id": 1, "status": "verified", "evidence": "cargo test -p loom-core checks: test result: ok. 9 passed"},
                    {"text": "Old checks.json still loads", "why": "users have lists", "status": "verified", "evidence": "cargo test -p loom-app: ok. 3 passed"},
                    {"text": "Works on a real device", "status": "needs_you", "evidence": "Needs a run on test hardware; no device here"},
                    {"id": 1, "status": "removed"},
                    {"id": 7, "status": "verified", "evidence": "cargo test: ok. 1 passed"}
                ]}}
            ])),
            thread_rule("move on", work_script("more.txt", "Added more.txt")),
            thread_rule("look again", json!([{"report": {"summary": "Looked.", "status": "done"}}])),
        ]),
    );
    // Disable auto-nudge here so the manual turn sequence tests `<safeguards>` staleness updates.
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: loom_core::hub::ProjectEdit::SafeguardNudge(false) });
    h.wait("nudge off", 5.0, |h| !h.eff().safeguard_nudge);
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "The login test passes".into() });
    h.wait("one safeguard", 5.0, |h| checks(h).len() == 1);
    h.send_thread("t-0001", "prove it");
    h.wait("turn 2 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2));
    h.wait("three safeguards", 5.0, |h| checks(h).len() == 3);
    let cwd = h.thread("t-0001").unwrap().cwd;
    let head = git(std::path::Path::new(&cwd), &["rev-parse", "HEAD"]).trim().to_owned();
    let list = checks(&h);
    let ev = list[0].evidence.clone().unwrap();
    assert_eq!((list[0].status, ev.turn, ev.head.as_deref(), ev.seen), (Status::Verified, 2, Some(head.as_str()), Seen::Ran), "pinned to the head, and the turn ran it");
    assert_eq!((list[1].origin, list[1].status, list[1].why.as_deref()), (Origin::Agent, Status::Verified, Some("users have lists")));
    assert_eq!(list[1].evidence.as_ref().unwrap().seen, Seen::NotSeen, "a command this turn did not run is flagged");
    assert_eq!((list[2].status, list[2].evidence.as_ref().unwrap().seen), (Status::NeedsYou, Seen::NotACommand));
    assert!(loom_core::checks::unsettled(&list, Some(&head)).iter().map(|c| c.id).eq([3]), "only Needs you holds at this head");
    let notes: Vec<String> = h.transcript("t-0001").into_iter().filter(|i| i.kind() == "system").map(|i| i.text().to_owned()).collect();
    assert!(notes.iter().any(|n| n == "Loom kept [1]: only the user can remove a safeguard added by the user."), "{notes:?}");
    assert!(notes.iter().any(|n| n == "Loom dropped updates to unknown safeguards: [7]."), "{notes:?}");
    let rep = h.transcript("t-0001").into_iter().rev().find(|i| i.kind() == "report").expect("turn 2 report item");
    assert_eq!(
        rep.safeguards().iter().map(|r| (r.id, r.kind, r.added, r.seen)).collect::<Vec<_>>(),
        [(1, ReceiptKind::Verified, false, Seen::Ran), (2, ReceiptKind::Verified, true, Seen::NotSeen), (3, ReceiptKind::NeedsYou, true, Seen::NotACommand)]
    );
    assert_eq!(rep.safeguards()[1].why.as_deref(), Some("users have lists"));

    // The thread knows what it reported: the next message adds no <safeguards> block.
    let blocks = |h: &H| serde_json::to_string(&h.thread_calls("t-0001").last().unwrap()["stdin"]).unwrap().matches("<safeguards>").count();
    let before = blocks(&h);
    h.send_thread("t-0001", "move on");
    h.wait("turn 3 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 3));
    assert_eq!(blocks(&h), before, "its own report is not echoed back");

    // That turn committed: both verified ones are stale now, and the next message says so.
    let new_head = git(std::path::Path::new(&cwd), &["rev-parse", "HEAD"]).trim().to_owned();
    assert_ne!(new_head, head);
    assert_eq!(loom_core::checks::unsettled(&checks(&h), Some(&new_head)).len(), 3);
    h.send_thread("t-0001", "look again");
    h.wait("turn 4 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 4));
    let stdin = serde_json::to_string(&h.thread_calls("t-0001").last().unwrap()["stdin"]).unwrap();
    assert!(stdin.contains("<safeguards>") && stdin.contains("- [1] Stale (added file: more.txt) · added by the user · The login test passes"), "{stdin}");
    assert!(stdin.contains("- [3] Needs you: Needs a run on test hardware; no device here · added by you · Works on a real device"), "{stdin}");
}

#[test]
fn stale_failed_and_needs_you_safeguards_hard_gate_merge() {
    let mut h = ready(
        "safeguards-hard-gate",
        json!([
            thread_rule("verify one", json!([
                {"tool": "Bash", "input": {"command": "cargo test login"}, "result": "ok. 1 passed"},
                {"report": {"status": "done", "summary": "Checked.", "safeguards": [
                    {"id": 1, "status": "verified", "evidence": "cargo test login: ok. 1 passed"},
                    {"id": 2, "status": "needs_you", "evidence": "Needs a run on test hardware; no device here"}
                ]}}
            ])),
            thread_rule("new commit", work_script("second.txt", "Added second.txt")),
            thread_rule("reverify", json!([
                {"tool": "Bash", "input": {"command": "cargo test login"}, "result": "ok. 1 passed"},
                {"report": {"status": "done", "summary": "Re-verified.", "safeguards": [
                    {"id": 1, "status": "verified", "evidence": "cargo test login: ok. 1 passed"}
                ]}}
            ])),
        ]),
    );
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: loom_core::hub::ProjectEdit::SafeguardNudge(false) });
    h.wait("nudge off", 5.0, |h| !h.eff().safeguard_nudge);
    let base_before = git(&h.repo, &["rev-parse", "main"]);
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Login test passes".into() });
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Works on device".into() });
    h.wait("two checks", 5.0, |h| checks(h).len() == 2);

    // Verify [1] at current head and mark [2] needs_you: [2] still blocks Merge.
    h.send_thread("t-0001", "verify one");
    h.wait("turn 2 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2));
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("needs_you refused", 10.0, |h| h.toasts().iter().any(|t| t == "Merge waits for 1 safeguard: \"Works on device\"."));
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), base_before);

    // User confirms [2]. Now make a new commit: [1] becomes Stale and blocks Merge.
    h.cmd(Command::UpdateCheck { slug: "demo".into(), tid: "t-0001".into(), id: 2, patch: CheckPatch { done: Some(true), ..Default::default() } });
    h.wait("confirmed", 5.0, |h| checks(h)[1].status == loom_core::checks::Status::Confirmed);
    h.send_thread("t-0001", "new commit");
    h.wait("turn 3 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 3));
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("stale refused", 10.0, |h| h.toasts().iter().any(|t| t == "Merge waits for 1 safeguard: \"Login test passes\"."));
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), base_before, "stale safeguard blocks landing");

    // Re-verify [1] at the new head: now both are settled and Merge succeeds.
    h.send_thread("t-0001", "reverify");
    h.wait("turn 4 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 4));
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("merged", 15.0, |h| h.state("t-0001") == Some(Resolved));
    assert!(h.repo.join("second.txt").exists(), "landed once settled at the current head");
}

#[test]
fn done_with_unsettled_safeguards_nudges_once_per_head_and_respects_setting() {
    let mut h = ready(
        "safeguards-nudge",
        json!([
            thread_rule("ignore first", json!([{"report": {"status": "done", "summary": "Done without checking."}}])),
            thread_rule("You reported done", json!([{"report": {"status": "done", "summary": "Still did not verify."}}])),
            thread_rule("commit again", work_script("again.txt", "Committed again.")),
            thread_rule("commit third", work_script("third.txt", "Committed third.")),
            thread_rule("mark needs you", json!([
                {"text": "Working on it.", "delay_ms": 5},
                {"fs": {"write": "needs_you.txt", "content": "ok\n"}},
                {"git_commit": "add needs_you.txt"},
                {"report": {"status": "done", "summary": "Needs human.", "safeguards": [
                    {"id": 1, "status": "needs_you", "evidence": "Needs a run on test hardware; no device here"}
                ]}}
            ])),
        ]),
    );
    assert!(h.eff().safeguard_nudge, "safeguard_nudge is on by default");
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Run the migration".into() });
    h.wait("one safeguard", 5.0, |h| checks(h).len() == 1);

    // Turn 2 ends `done` with Open safeguard [1]: hub automatically nudges once (Turn 3), and
    // when Turn 3 also ends `done` at the same head without verifying, hub does NOT nudge again.
    h.send_thread("t-0001", "ignore first");
    h.wait("nudge ran as turn 3", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 3 && t.state.kind() == ReadyForReview));
    h.settle();
    assert_eq!(h.thread("t-0001").unwrap().turns, 3, "never nudges a second time at the same head");
    let nudges: Vec<String> = h.transcript("t-0001").into_iter().filter(|i| i.kind() == "user" && i.text().starts_with("You reported done")).map(|i| i.text().to_owned()).collect();
    assert_eq!(nudges, ["You reported done, but 1 safeguard is not verified: [1] Run the migration. Verify it or mark it needs_you."]);

    // A new commit moves the head: reporting done nudges once for the new head (Turn 4 -> Turn 5).
    h.send_thread("t-0001", "commit again");
    h.wait("nudged once for new head", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 5 && t.state.kind() == ReadyForReview));
    h.settle();
    assert_eq!(h.thread("t-0001").unwrap().turns, 5, "at most once for the new head too");
    let nudges_after: Vec<String> = h.transcript("t-0001").into_iter().filter(|i| i.kind() == "user" && i.text().starts_with("You reported done")).map(|i| i.text().to_owned()).collect();
    assert_eq!(nudges_after.len(), 2);

    // Needs you does not nudge, even on a brand-new commit head where no nudge has been sent yet.
    let nudged_h2 = h.thread("t-0001").unwrap().safeguard_nudged_head.clone().expect("nudged at H2");
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Second check".into() });
    h.wait("two checks", 5.0, |h| checks(h).len() == 2);
    h.cmd(Command::UpdateCheck { slug: "demo".into(), tid: "t-0001".into(), id: 2, patch: CheckPatch { done: Some(true), ..Default::default() } });
    h.wait("second confirmed", 5.0, |h| checks(h)[1].status == loom_core::checks::Status::Confirmed);
    h.send_thread("t-0001", "mark needs you");
    h.wait("turn 6 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 6 && t.state.kind() == ReadyForReview));
    h.settle();
    let cwd = h.thread("t-0001").unwrap().cwd;
    let h3 = git(std::path::Path::new(&cwd), &["rev-parse", "HEAD"]);
    assert_ne!(h3, nudged_h2, "turn 6 must move to a fresh unnudged head so the check is not vacuous");
    assert_eq!(h.thread("t-0001").unwrap().safeguard_nudged_head.as_deref(), Some(nudged_h2.as_str()), "H3 was never nudged");
    assert_eq!(h.thread("t-0001").unwrap().turns, 6, "Needs you does not trigger a nudge");

    // Turning safeguard_nudge off stops the nudge even on a new commit with an Open safeguard.
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: loom_core::hub::ProjectEdit::SafeguardNudge(false) });
    h.wait("nudge off", 5.0, |h| !h.eff().safeguard_nudge);
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Third open check".into() });
    h.wait("three checks", 5.0, |h| checks(h).len() == 3);
    h.send_thread("t-0001", "commit third");
    h.wait("turn 7 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 7 && t.state.kind() == ReadyForReview));
    h.settle();
    assert_eq!(h.thread("t-0001").unwrap().turns, 7, "no nudge when safeguard_nudge is off");
}

#[test]
fn undo_safeguards_does_not_delete_unrelated_check_that_reused_id() {
    let extra = json!([
        coord("first batch", "Added coordinator check.", json!([{"type": "add_safeguards", "thread": "t-0001", "safeguards": [
            {"text": "Coordinator check"}
        ]}])),
        coord("second batch", "Added replacement check.", json!([{"type": "add_safeguards", "thread": "t-0001", "safeguards": [
            {"text": "Newer coordinator check"}
        ]}])),
    ]);
    let mut h = ready("safeguards-undo-id-reuse", extra);
    h.send("first batch please");
    h.wait("first receipt", 15.0, |h| h.conv().iter().any(|e| e.kind() == "safeguards_receipt"));
    let first_receipt = h.conv().into_iter().find(|e| e.kind() == "safeguards_receipt").unwrap();
    assert_eq!(checks(&h).len(), 1);
    let reused_id = checks(&h)[0].id;

    // Delete the coordinator check, then add a user check: `next_id` reuses the same numeric id.
    h.cmd(Command::DeleteCheck { slug: "demo".into(), tid: "t-0001".into(), id: reused_id });
    h.wait("deleted", 5.0, |h| checks(h).is_empty());
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "User-owned safeguard".into() });
    h.wait("user check added", 5.0, |h| checks(h).len() == 1);
    assert_eq!((checks(&h)[0].id, checks(&h)[0].origin), (reused_id, Origin::User));

    // Undoing the old coordinator receipt must NOT delete the user's safeguard that reused the id.
    h.cmd(Command::UndoSafeguards { slug: "demo".into(), entry: first_receipt.n });
    h.wait("receipt marked undone", 5.0, |h| h.conv().iter().any(|e| e.n == first_receipt.n && e.status() == "undone"));
    assert_eq!(checks(&h).len(), 1, "user safeguard with reused id must survive Undo");
    assert_eq!((checks(&h)[0].text.as_str(), checks(&h)[0].origin), ("User-owned safeguard", Origin::User));

    // Same if a newer coordinator safeguard reuses the id with different text.
    h.cmd(Command::DeleteCheck { slug: "demo".into(), tid: "t-0001".into(), id: reused_id });
    h.wait("user check deleted", 5.0, |h| checks(h).is_empty());
    h.send("second batch please");
    h.wait("second receipt", 15.0, |h| h.conv().iter().filter(|e| e.kind() == "safeguards_receipt").count() == 2);
    let second_receipt = h.conv().into_iter().filter(|e| e.kind() == "safeguards_receipt").nth(1).unwrap();
    assert_eq!((checks(&h)[0].id, checks(&h)[0].text.as_str()), (reused_id, "Newer coordinator check"));
    // Delete the second coordinator safeguard and replace with another coordinator text before undoing second_receipt.
    h.cmd(Command::UpdateCheck { slug: "demo".into(), tid: "t-0001".into(), id: reused_id, patch: CheckPatch { text: Some("User-edited title".into()), done: None } });
    h.wait("edited", 5.0, |h| checks(h)[0].text == "User-edited title");
    h.cmd(Command::UndoSafeguards { slug: "demo".into(), entry: second_receipt.n });
    h.wait("second receipt undone", 5.0, |h| h.conv().iter().any(|e| e.n == second_receipt.n && e.status() == "undone"));
    assert_eq!(checks(&h).len(), 1, "different safeguard text on same id must survive Undo");
}

#[test]
fn turn_end_safeguard_report_does_not_hide_newly_stale_or_mid_turn_safeguards() {
    let mut h = ready(
        "safeguards-checks-seen",
        json!([
            thread_rule("verify one", json!([
                {"tool": "Bash", "input": {"command": "cargo test login"}, "result": "ok. 1 passed"},
                {"report": {"status": "done", "summary": "Verified 1.", "safeguards": [
                    {"id": 1, "status": "verified", "evidence": "cargo test login: ok. 1 passed"}
                ]}}
            ])),
            thread_rule("commit and add own", json!([
                {"tool": "Bash", "input": {"command": "sleep 1"}, "run_ms": 600, "result": "ok"},
                {"fs": {"write": "second.txt", "content": "ok\n"}},
                {"git_commit": "add second.txt"},
                {"tool": "Bash", "input": {"command": "cargo test extra"}, "result": "ok. 1 passed"},
                {"report": {"status": "done", "summary": "Added own safeguard.", "safeguards": [
                    {"text": "Extra check passes", "status": "verified", "evidence": "cargo test extra: ok. 1 passed"}
                ]}}
            ])),
            thread_rule("next turn", json!([{"report": {"status": "done", "summary": "Saw them."}}])),
        ]),
    );
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: loom_core::hub::ProjectEdit::SafeguardNudge(false) });
    h.wait("nudge off", 5.0, |h| !h.eff().safeguard_nudge);
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Login test passes".into() });
    h.wait("check 1", 5.0, |h| checks(h).len() == 1);

    // Turn 2 verifies [1] at H1.
    h.send_thread("t-0001", "verify one");
    h.wait("turn 2 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2));

    // Turn 3 runs a slow tool, during which the user adds safeguard [2]; Turn 3 then commits H2
    // (making [1] Stale) and reports only a brand-new agent safeguard [3].
    h.send_thread("t-0001", "commit and add own");
    h.wait("turn 3 running", 15.0, |h| h.state("t-0001") == Some(Working));
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Mid-turn user check".into() });
    h.wait("turn 3 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 3 && t.state.kind() == ReadyForReview));
    assert_eq!(checks(&h).len(), 3);

    // Turn 4 must receive `<safeguards>` naming BOTH newly stale [1] and mid-turn user-added [2].
    h.send_thread("t-0001", "next turn");
    h.wait("turn 4 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 4));
    let stdin = serde_json::to_string(&h.thread_calls("t-0001").last().unwrap()["stdin"]).unwrap();
    assert!(stdin.contains("- [1] Stale (added file: second.txt) · added by the user · Login test passes"), "newly stale safeguard was hidden: {stdin}");
    assert!(stdin.contains("- [2] Open · added by the user · Mid-turn user check"), "mid-turn user safeguard was hidden: {stdin}");
}

#[test]
fn cached_git_head_stays_in_sync_on_load_open_and_merge_refusal() {
    let mut h = ready(
        "safeguards-head-sync",
        json!([
            thread_rule("verify one", json!([
                {"tool": "Bash", "input": {"command": "cargo test login"}, "result": "ok. 1 passed"},
                {"report": {"status": "done", "summary": "Verified.", "safeguards": [
                    {"id": 1, "status": "verified", "evidence": "cargo test login: ok. 1 passed"}
                ]}}
            ])),
        ]),
    );
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: loom_core::hub::ProjectEdit::SafeguardNudge(false) });
    h.wait("nudge off", 5.0, |h| !h.eff().safeguard_nudge);
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Login test passes".into() });
    h.wait("check 1", 5.0, |h| checks(h).len() == 1);

    h.send_thread("t-0001", "verify one");
    h.wait("turn 2 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2));
    let cwd = std::path::PathBuf::from(h.thread("t-0001").unwrap().cwd);
    let h1 = git(&cwd, &["rev-parse", "HEAD"]);
    assert_eq!(h.thread("t-0001").unwrap().git.head.as_deref(), Some(h1.as_str()));

    // 1. Legacy thread.json (`git.head` missing) + external commit while closed: load_project syncs it.
    std::fs::write(cwd.join("ext1.txt"), "one\n").unwrap();
    git(&cwd, &["add", "-A"]);
    git(&cwd, &["commit", "-q", "-m", "external 1"]);
    let h2 = git(&cwd, &["rev-parse", "HEAD"]);
    let tpath = h.store.thread_dir("demo", "t-0001").join("thread.json");
    let mut raw: serde_json::Value = loom_core::store::read_json(&tpath).unwrap();
    raw["git"].as_object_mut().unwrap().remove("head");
    loom_core::store::write_json(&tpath, &raw).unwrap();

    h.restart();
    h.wait("synced head on load", 10.0, |h| h.thread("t-0001").and_then(|t| t.git.head) == Some(h2.clone()));
    assert!(loom_core::checks::refusal(&checks(&h), h.thread("t-0001").unwrap().git.head.as_deref()).is_some(), "UI/readiness sees Stale immediately after restart");

    // 2. Re-verify at H2, then commit externally (H3) and open the thread: t.git.head syncs to H3.
    h.send_thread("t-0001", "verify one");
    h.wait("turn 3 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 3));
    assert_eq!(h.thread("t-0001").unwrap().git.head.as_deref(), Some(h2.as_str()));
    std::fs::write(cwd.join("ext2.txt"), "two\n").unwrap();
    git(&cwd, &["add", "-A"]);
    git(&cwd, &["commit", "-q", "-m", "external 2"]);
    let h3 = git(&cwd, &["rev-parse", "HEAD"]);
    h.cmd(Command::OpenThread { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("synced head on open_thread", 10.0, |h| h.thread("t-0001").and_then(|t| t.git.head) == Some(h3.clone()));

    // 3. Re-verify at H3, then commit externally (H4) and press Merge directly: Hub refuses AND syncs t.git.head to H4.
    h.send_thread("t-0001", "verify one");
    h.wait("turn 4 done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 4));
    assert_eq!(h.thread("t-0001").unwrap().git.head.as_deref(), Some(h3.as_str()));
    std::fs::write(cwd.join("ext3.txt"), "three\n").unwrap();
    git(&cwd, &["add", "-A"]);
    git(&cwd, &["commit", "-q", "-m", "external 3"]);
    let h4 = git(&cwd, &["rev-parse", "HEAD"]);
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("refused and synced head on merge", 10.0, |h| {
        h.toasts().iter().any(|t| t == "Merge waits for 1 safeguard: \"Login test passes\".")
            && h.thread("t-0001").and_then(|t| t.git.head) == Some(h4.clone())
    });
}

// ---- Q5: project icons ---------------------------------------------------------------------

fn set_icon(h: &H, icon: &str) {
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: loom_core::hub::ProjectEdit::Icon(icon.into()) });
}

#[cfg(test)]
fn icon_on_disk(h: &H) -> String {
    let v: serde_json::Value = loom_core::store::read_json(&h.store.project_dir("demo").join("project.json")).expect("read project.json");
    v["icon"].as_str().unwrap_or_default().to_owned()
}

#[test]
fn a_project_icon_is_stored_validated_and_restored_after_a_restart() {
    let mut h = H::new("q5-icon", json!([]));
    // A project that never chose one has none stored: the app draws the default symbol + tint.
    assert_eq!(h.project().icon, "");
    assert_eq!(loom_core::icons::resolve(&h.project().icon).id(), loom_core::icons::DEFAULT);

    set_icon(&h, "glyph-terminal:cobalt");
    h.wait("the symbol icon on disk", 5.0, |h| icon_on_disk(h) == "glyph-terminal:cobalt");
    // The hub saves, then tells the UI: the event can land just after the file does.
    h.wait("the UI is told", 5.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::Project(p) if p.icon == "glyph-terminal:cobalt")));

    // Unknown ids (a typo, a path, a URL) are never stored: they fall back to the default.
    set_icon(&h, "https://example.com/logo.png");
    h.wait("the default again", 5.0, |h| icon_on_disk(h).is_empty());
    // Legacy letter-* ids migrate losslessly to default symbol + matching tint.
    set_icon(&h, " letter-teal ");
    h.wait("a migrated teal symbol", 5.0, |h| icon_on_disk(h) == "glyph-layers:teal");

    // Other edits leave the icon alone.
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: loom_core::hub::ProjectEdit::Goal("New goal".into()) });
    h.wait("the goal", 5.0, |h| h.project().goal == "New goal");
    assert_eq!(icon_on_disk(&h), "glyph-layers:teal");

    h.restart();
    h.cmd(Command::OpenProject { slug: "demo".into() });
    // The restarted hub reports the icon it read back from disk.
    h.wait("the icon after a restart", 10.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::Projects { active, .. } if active.iter().any(|p| p.slug == "demo" && p.icon == "glyph-layers:teal"))));
    assert!(h.calls().is_empty(), "icons never reach the CLI");
}

// ---- Q5: the park notification -------------------------------------------------------------

fn notices(h: &H) -> Vec<(&'static str, String, String)> {
    h.events.iter().filter_map(|e| if let UiEvent::Notify { kind, title, body, .. } = e { Some((kind.as_str(), title.clone(), body.clone())) } else { None }).collect()
}

#[test]
fn a_thread_parked_on_a_usage_limit_notifies_parked_not_needs_input() {
    // Auto-resume on (the default) with a reported reset: says when Loom resumes it.
    let rules = json!([
        coord("limited", "Started.", json!([start("Limited", "hit it")])),
        quiet_reports(),
        thread_rule("hit it", json!([{"rate_limit": {"status": "rejected", "resets_in_secs": 3600}}])),
    ]);
    let mut h = H::new("q5-park-auto", rules.clone());
    h.wall_clock();
    h.send("this will be limited");
    h.wait("parked", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.state.park().is_some()));
    h.wait("the notice", 5.0, |h| notices(h).iter().any(|n| n.0 == "thread_parked"));
    let n = notices(&h).into_iter().find(|n| n.0 == "thread_parked").unwrap();
    assert_eq!(n.1, "Limited");
    assert!(n.2.starts_with("Parked on a usage limit. Loom resumes it after the reset, "), "{}", n.2);
    let reset = h.thread("t-0001").unwrap().state.park().cloned().unwrap().resets_at.unwrap();
    assert!(n.2.contains(&loom_core::clock::format_local(reset)), "it says when: {}", n.2);
    assert!(!notices(&h).iter().any(|n| n.0 == "thread_needs_input"), "a park is not a question: {:?}", notices(&h));
    assert!(!n.2.contains('?'));

    // No reset reported: manual resume only, and it says so.
    let rules = json!([
        coord("limited", "Started.", json!([start("No reset", "hit it")])),
        quiet_reports(),
        thread_rule("hit it", json!([{"rate_limit": {"status": "rejected", "no_reset": true}}])),
    ]);
    let mut h = H::new("q5-park-manual", rules);
    h.wall_clock();
    h.send("this will be limited");
    h.wait("the notice", 20.0, |h| notices(h).iter().any(|n| n.0 == "thread_parked"));
    let n = notices(&h).into_iter().find(|n| n.0 == "thread_parked").unwrap();
    assert_eq!(n.2, "Parked on a usage limit with no reset time reported. Manual resume only: press Resume when you are ready.");

    // Auto-resume off, reset reported: names the reset, still manual only.
    let rules = json!([
        coord("limited", "Started.", json!([start("Off", "hit it")])),
        quiet_reports(),
        thread_rule("hit it", json!([{"rate_limit": {"status": "rejected", "resets_in_secs": 60}}])),
    ]);
    let mut h = H::new("q5-park-off", rules);
    h.wall_clock();
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: loom_core::hub::ProjectEdit::AutoContinueOnLimit(false) });
    h.send("this will be limited");
    h.wait("the notice", 20.0, |h| notices(h).iter().any(|n| n.0 == "thread_parked"));
    let n = notices(&h).into_iter().find(|n| n.0 == "thread_parked").unwrap();
    assert!(n.2.starts_with("Parked on a usage limit (it resets ") && n.2.ends_with("Manual resume only: press Resume when you are ready."), "{}", n.2);
}

fn cross_model_advisor_hub(tag: &str, rules: serde_json::Value, safeguard_nudge: bool) -> H {
    H::with_config(tag, rules, |c| {
        c.default_threads.model = "google/gemini-4-argon".into();
        c.default_advisor.model = "anthropic/claude-opus-5-5".into();
        c.default_advisor.effort = "high".into();
        c.default_advisor_review = loom_core::model::AdvisorReview::CrossModel;
        c.default_safeguard_nudge = safeguard_nudge;
    })
}

#[cfg(test)]
fn commit_on_main(repo: &std::path::Path, file: &str, body: &str, msg: &str) {
    std::fs::write(repo.join(file), body).expect("write file");
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", msg]);
}

#[test]
fn pre_land_advisor_runs_async_unanchored_books_usage_and_escalates_into_safeguards() {
    use loom_core::advisor::{ReviewStatus, Verdict};
    use loom_core::checks::{Origin, Status};
    let rules = json!([
        coord("build feature", "Starting.", json!([{"type": "start_thread", "title": "Build feature", "prompt": "Implement feature X with rollback safety.", "repo": "demo", "done_when": ["Feature X unit tests pass"]}])),
        quiet_reports(),
        {"when": {"role": "thread"}, "script": [{"text": "WORKER_TRANSCRIPT_SHOULD_NOT_LEAK"}, {"fs": {"write": "feature.txt", "content": "feature-x\n"}}, {"git_commit": "add feature x"}, {"report": {"status": "done", "summary": "WORKER_SUMMARY_SHOULD_NOT_LEAK", "verify": "cargo test feature_x: 9 passed", "safeguards": [{"id": 1, "status": "verified", "evidence": "cargo test feature_x: 9 passed"}]}}]},
        {"when": {"role": "advisor"}, "envelope": {"verdict": "findings", "findings": [
            {"severity": "blocker", "category": "irreversible_risk", "location": "feature.txt:1", "title": "Rollback path is untested", "detail": "Feature X writes without verifying rollback behavior.", "escalate": true, "safeguard": "Verify rollback path restores prior state"},
            {"severity": "major", "category": "unproved_safeguard", "location": "feature.txt:1", "title": "Missing retry helper", "detail": "Advisory major finding.", "escalate": true},
            {"severity": "minor", "category": "defect", "location": "feature.txt:1", "title": "Trailing whitespace nit", "detail": "Advisory observation only.", "escalate": false}
        ]}}
    ]);
    let mut h = cross_model_advisor_hub("advisor-auto", rules, false);
    h.send("build feature");
    h.wait("advisor finished", 25.0, |h| h.store.advisor("demo", "t-0001").is_some_and(|r| r.status == ReviewStatus::Done));

    let rec = h.store.advisor("demo", "t-0001").unwrap();
    assert_eq!((rec.verdict, rec.findings.len(), rec.escalated, rec.manual, rec.model.as_str(), rec.effort.as_str()), (Verdict::Findings, 3, 1, false, "anthropic/claude-opus-5-5", "high"));
    assert!(rec.cost_usd.is_some());

    let advisor_calls: Vec<_> = h.calls().into_iter().filter(|c| c["role"] == "advisor").collect();
    assert_eq!((advisor_calls.len(), &advisor_calls[0]["tools"], &advisor_calls[0]["max_tool_turns"], &advisor_calls[0]["structured"]), (1, &json!("read,grep,ls,loom_respond"), &json!(5), &json!(true)));
    let prompt = advisor_calls[0]["prompt"].as_str().unwrap();
    assert!(prompt.contains("Implement feature X with rollback safety.") && prompt.contains("Feature X unit tests pass") && prompt.contains("cargo test feature_x: 9 passed") && prompt.contains("+feature-x"));
    assert!(!prompt.contains("WORKER_TRANSCRIPT_SHOULD_NOT_LEAK") && !prompt.contains("WORKER_SUMMARY_SHOULD_NOT_LEAK") && !prompt.contains("Verified at"));

    let advisor_usage: Vec<_> = h.usage().into_iter().filter(|u| u.scope == "advisor" && u.thread.as_deref() == Some("t-0001")).collect();
    assert!(advisor_usage.len() == 1 && advisor_usage[0].cost_usd.is_some());

    let checks = h.store.checks("demo", "t-0001");
    assert_eq!(checks.len(), 2);
    let adv_check = checks.iter().find(|c| c.origin == Origin::Advisor).expect("advisor safeguard");
    assert_eq!((adv_check.status, adv_check.text.as_str(), rec.findings[0].check_id, rec.findings[1].check_id), (Status::Open, "Verify rollback path restores prior state", Some(adv_check.id), None));
    assert!(adv_check.why.as_deref().is_some_and(|w| w.contains("feature.txt:1")));

    assert_eq!(h.thread("t-0001").unwrap().state.kind(), ReadyForReview);
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("merge refused by advisor safeguard", 5.0, |h| h.toasts().iter().any(|t| t.contains("Verify rollback path restores prior state")));
    h.cmd(Command::UpdateCheck { slug: "demo".into(), tid: "t-0001".into(), id: adv_check.id, patch: loom_core::checks::CheckPatch { text: None, done: Some(true) } });
    h.wait("confirmed", 5.0, |h| h.store.checks("demo", "t-0001").iter().all(|c| c.done()));
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("merged", 15.0, |h| h.thread("t-0001").is_some_and(|t| t.state.kind() == Resolved && t.git.landed));
}

#[test]
fn advisor_respects_cross_model_always_off_and_on_demand_second_opinion() {
    use loom_core::advisor::{ReviewStatus, Verdict};
    use loom_core::model::AdvisorReview;
    let rules = json!([
        coord("start work", "Starting.", json!([start("Same model", "do work")])),
        quiet_reports(),
        {"when": {"role": "thread", "turn": 1}, "script": [{"fs": {"write": "a.txt", "content": "one\n"}}, {"git_commit": "commit one"}, {"report": {"status": "done", "summary": "done one"}}]},
        {"when": {"role": "thread", "turn": 2}, "script": [{"fs": {"write": "b.txt", "content": "two\n"}}, {"git_commit": "commit two"}, {"report": {"status": "done", "summary": "done two"}}]},
        {"when": {"role": "thread", "turn": 3}, "script": [{"fs": {"write": "c.txt", "content": "three\n"}}, {"git_commit": "commit three"}, {"report": {"status": "done", "summary": "done three"}}]},
        {"when": {"role": "advisor"}, "envelope": {"verdict": "clean", "findings": []}}
    ]);
    let mut h = H::with_config("advisor-modes", rules, |c| {
        c.default_threads.model = "opus".into();
        c.default_advisor.model = "anthropic/claude-opus-5-5".into();
        c.default_advisor_review = AdvisorReview::CrossModel;
    });
    h.send("start work");
    h.wait("turn 1 ready", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.state.kind() == ReadyForReview));
    h.settle();
    assert_eq!(h.calls().iter().filter(|c| c["role"] == "advisor").count(), 0);
    assert!(h.store.advisor("demo", "t-0001").is_none());

    h.cmd(Command::RunAdvisor { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("manual advisor done", 15.0, |h| h.store.advisor("demo", "t-0001").is_some_and(|r| r.status == ReviewStatus::Done && r.manual));
    let rec1 = h.store.advisor("demo", "t-0001").unwrap();
    assert_eq!((rec1.verdict, h.calls().iter().filter(|c| c["role"] == "advisor").count()), (Verdict::Clean, 1));

    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: loom_core::hub::ProjectEdit::AdvisorReview(AdvisorReview::Always) });
    h.wait("project override saved", 5.0, |h| h.project().advisor_review == Some(AdvisorReview::Always));
    h.cmd(Command::Send { slug: "demo".into(), target: Target::Thread("t-0001".into()), text: "second commit".into(), mode: SendMode::Now });
    h.wait("turn 2 auto advisor ran", 25.0, |h| h.store.advisor("demo", "t-0001").is_some_and(|r| r.status == ReviewStatus::Done && !r.manual && r.head != rec1.head));
    assert_eq!(h.calls().iter().filter(|c| c["role"] == "advisor").count(), 2);

    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: loom_core::hub::ProjectEdit::AdvisorReview(AdvisorReview::Off) });
    h.wait("off saved", 5.0, |h| h.project().advisor_review == Some(AdvisorReview::Off));
    let head_before = h.store.advisor("demo", "t-0001").unwrap().head;
    h.cmd(Command::Send { slug: "demo".into(), target: Target::Thread("t-0001".into()), text: "third commit".into(), mode: SendMode::Now });
    h.wait("turn 3 ready", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 3 && t.state.kind() == ReadyForReview));
    h.settle();
    assert_eq!((h.calls().iter().filter(|c| c["role"] == "advisor").count(), h.store.advisor("demo", "t-0001").unwrap().head), (2, head_before));
}

#[test]
fn auto_advisor_checks_the_turn_model_not_a_mid_turn_pending_model() {
    use loom_core::advisor::{ReviewStatus, Verdict};
    use loom_core::model::{AdvisorReview, StateKind, ThreadState};
    let rules = json!([
        coord(
            "start work",
            "Starting.",
            json!([{"type": "start_thread", "title": "Work", "prompt": "Make a commit.", "repo": "demo"}]),
        ),
        quiet_reports(),
        {
            "when": {"role": "thread", "turn": 1},
            "script": [
                {"sleep_ms": 600},
                {"fs": {"write": "a.txt", "content": "one\n"}},
                {"git_commit": "commit one"},
                {"report": {"status": "done", "summary": "done one"}}
            ]
        },
        {
            "when": {"role": "advisor"},
            "envelope": {"verdict": "clean", "findings": []}
        }
    ]);
    // Thread runs turn 1 on sonnet (different from opus Advisor under CrossModel). Mid-turn,
    // queue a switch to opus for the next turn: the completed sonnet turn must still auto-review
    // even though `t.model` switches to opus on turn completion.
    let mut h = H::with_config("advisor-pending-model", rules, |c| {
        c.default_threads.model = "anthropic/claude-sonnet-5-5".into();
        c.default_advisor.model = "anthropic/claude-opus-5-5".into();
        c.default_advisor_review = AdvisorReview::CrossModel;
    });
    h.send("start work");
    h.wait("thread working", 15.0, |h| h.thread("t-0001").is_some_and(|t| t.state == ThreadState::Working));
    h.cmd(Command::SetThreadModel {
        slug: "demo".into(),
        tid: "t-0001".into(),
        model: "anthropic/claude-opus-5-5".into(),
        effort: "high".into(),
    });
    h.wait("pending model queued", 5.0, |h| {
        h.thread("t-0001").is_some_and(|t| t.pending_model.as_ref().is_some_and(|pm| pm.model == "anthropic/claude-opus-5-5"))
    });
    h.wait("turn 1 auto advisor ran and pending model applied", 25.0, |h| {
        h.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::ReadyForReview && t.model == "anthropic/claude-opus-5-5" && t.pending_model.is_none())
            && h.store.advisor("demo", "t-0001").is_some_and(|r| r.status == ReviewStatus::Done && !r.manual && r.verdict == Verdict::Clean)
    });
    assert_eq!(h.calls().iter().filter(|c| c["role"] == "advisor").count(), 1);
}

#[test]
fn advisor_and_ahead_refresh_base_oid_after_thread_rebases_onto_newer_main() {
    use loom_core::advisor::{ReviewStatus, Verdict};
    let rules = json!([
        coord("build feature", "Starting.", json!([{"type": "start_thread", "title": "Rebased feature", "prompt": "Add thread_work.txt cleanly.", "repo": "demo"}])),
        quiet_reports(),
        {"when": {"role": "thread"}, "script": [{"fs": {"write": "thread_work.txt", "content": "thread-work\n"}}, {"git_commit": "add thread work"}, {"report": {"status": "done", "summary": "Added thread_work.txt."}}]},
        {"when": {"role": "advisor"}, "envelope": {"verdict": "clean", "findings": []}}
    ]);
    let mut h = cross_model_advisor_hub("advisor-rebase", rules, false);
    h.send("build feature");
    h.wait("initial advisor done", 25.0, |h| h.store.advisor("demo", "t-0001").is_some_and(|r| r.status == ReviewStatus::Done));
    let t1 = h.thread("t-0001").unwrap();
    let (orig_base, cwd) = (t1.base_oid().unwrap().to_owned(), std::path::PathBuf::from(&t1.cwd));
    assert_eq!(t1.git.ahead, 1);

    commit_on_main(&h.repo, "merged_main_1.txt", "MAIN_COMMIT_ONE\n", "merged main 1");
    commit_on_main(&h.repo, "merged_main_2.txt", "MAIN_COMMIT_TWO\n", "merged main 2");
    let new_main = git(&h.repo, &["rev-parse", "main"]).trim().to_owned();
    assert_ne!(new_main, orig_base);

    git(&cwd, &["rebase", "main"]);
    let rebased_head = git(&cwd, &["rev-parse", "HEAD"]).trim().to_owned();
    h.cmd(Command::RunAdvisor { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("rebased advisor done", 25.0, |h| h.store.advisor("demo", "t-0001").is_some_and(|r| r.status == ReviewStatus::Done && r.head == rebased_head));

    let t2 = h.thread("t-0001").unwrap();
    assert_eq!((t2.base_oid(), t2.git.ahead), (Some(new_main.as_str()), 1));
    let advisor_calls: Vec<_> = h.calls().into_iter().filter(|c| c["role"] == "advisor").collect();
    assert_eq!(advisor_calls.len(), 2);
    let rebased_prompt = advisor_calls[1]["prompt"].as_str().unwrap();
    assert!(rebased_prompt.contains("+thread-work") && !rebased_prompt.contains("MAIN_COMMIT_ONE") && !rebased_prompt.contains("MAIN_COMMIT_TWO"));
    assert_eq!(h.store.advisor("demo", "t-0001").unwrap().verdict, Verdict::Clean);

    h.cmd(Command::LoadReview { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("review loaded", 5.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::Review { tid, diff, .. } if tid == "t-0001" && diff.contains("+thread-work") && !diff.contains("MAIN_COMMIT_ONE"))));
}

#[test]
fn clean_rebase_carries_forward_safeguards_and_auto_advisor_without_invalidation() {
    use loom_core::advisor::{ReviewStatus, Verdict};
    use loom_core::checks::Status;
    use loom_core::model::StateKind;
    let rules = json!([
        coord("build feature", "Starting.", json!([{"type": "start_thread", "title": "Carry forward feature", "prompt": "Add feature.txt and verify safeguards.", "repo": "demo", "done_when": ["Feature test passes"]}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "Add feature.txt"}, "script": [{"fs": {"write": "feature.txt", "content": "feature-v1\n"}}, {"git_commit": "add feature"}, {"report": {"status": "done", "summary": "Added feature.txt.", "safeguards": [{"id": 1, "status": "verified", "evidence": "feature.txt:1 verified with unit test"}]}}]},
        {"when": {"role": "thread", "contains": "confirm after rebase"}, "script": [{"report": {"status": "done", "summary": "Rebased cleanly onto main."}}]},
        {"when": {"role": "advisor"}, "envelope": {"verdict": "clean", "findings": []}}
    ]);
    let mut h = cross_model_advisor_hub("patch-id-clean-rebase", rules, true);
    h.send("build feature");
    h.wait("initial advisor done", 25.0, |h| h.store.advisor("demo", "t-0001").is_some_and(|r| r.status == ReviewStatus::Done));
    let t1 = h.thread("t-0001").unwrap();
    let (cwd, head1) = (std::path::PathBuf::from(&t1.cwd), t1.git.head.clone().unwrap());
    let checks1 = h.store.checks("demo", "t-0001");
    assert_eq!((checks1.len(), checks1[0].status), (1, Status::Verified));
    assert!(checks1[0].settled(Some(&head1)) && checks1[0].evidence.as_ref().unwrap().patch_id.is_some() && h.store.advisor("demo", "t-0001").unwrap().patch_id.is_some());

    commit_on_main(&h.repo, "unrelated_main_1.txt", "main-1\n", "unrelated main 1");
    git(&cwd, &["rebase", "main"]);
    let head2 = git(&cwd, &["rev-parse", "HEAD"]).trim().to_owned();
    assert_ne!(head2, head1);
    h.cmd(Command::LoadReview { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("review refreshed", 10.0, |h| h.thread("t-0001").and_then(|t| t.git.head).as_deref() == Some(head2.as_str()));
    let checks2 = h.store.checks("demo", "t-0001");
    assert!(checks2[0].settled(Some(&head2)) && !checks2[0].stale(Some(&head2)));
    let adv2 = h.store.advisor("demo", "t-0001").unwrap();
    assert_eq!((adv2.head.as_str(), adv2.is_stale(Some(&head2)), adv2.verdict), (head2.as_str(), false, Verdict::Clean));

    commit_on_main(&h.repo, "unrelated_main_2.txt", "main-2\n", "unrelated main 2");
    git(&cwd, &["rebase", "main"]);
    let head3 = git(&cwd, &["rev-parse", "HEAD"]).trim().to_owned();
    assert_ne!(head3, head2);
    h.send_thread("t-0001", "confirm after rebase");
    h.wait("post-rebase turn settled", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2 && t.git.head.as_deref() == Some(head3.as_str())));
    h.settle();
    assert_eq!((h.thread("t-0001").unwrap().turns, h.calls().into_iter().filter(|c| c["role"] == "advisor").count()), (2, 1));
    assert!(h.store.checks("demo", "t-0001")[0].settled(Some(&head3)) && h.store.advisor("demo", "t-0001").unwrap().head == head3);

    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("merged cleanly", 10.0, |h| h.state("t-0001") == Some(StateKind::Resolved));
}

#[test]
fn content_changing_rebase_and_sensitive_base_move_invalidate_safeguards_and_rerun_advisor() {
    use loom_core::advisor::ReviewStatus;
    use loom_core::model::StateKind;
    let rules = json!([
        coord("build feature", "Starting.", json!([{"type": "start_thread", "title": "Content change invalidation", "prompt": "Add feature.txt and verify safeguards.", "repo": "demo", "done_when": ["Feature test passes"]}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "Add feature.txt"}, "script": [{"fs": {"write": "feature.txt", "content": "feature-v1\n"}}, {"git_commit": "add feature"}, {"report": {"status": "done", "summary": "Added feature.txt.", "safeguards": [{"id": 1, "status": "verified", "evidence": "feature.txt:1 verified with unit test"}]}}]},
        {"when": {"role": "thread", "contains": "change diff after rebase"}, "script": [{"fs": {"write": "feature.txt", "content": "feature-v2-changed\n"}}, {"git_commit": "modify feature after rebase"}, {"report": {"status": "done", "summary": "Updated feature.txt after rebase."}}]},
        {"when": {"role": "advisor"}, "envelope": {"verdict": "clean", "findings": []}}
    ]);
    let mut h = cross_model_advisor_hub("patch-id-content-change", rules, false);
    h.send("build feature");
    h.wait("initial advisor done", 25.0, |h| h.store.advisor("demo", "t-0001").is_some_and(|r| r.status == ReviewStatus::Done));
    let cwd = std::path::PathBuf::from(&h.thread("t-0001").unwrap().cwd);

    commit_on_main(&h.repo, "Cargo.toml", "[workspace]\nmembers = []\n", "update Cargo.toml");
    git(&cwd, &["rebase", "main"]);
    let head_cargo = git(&cwd, &["rev-parse", "HEAD"]).trim().to_owned();
    h.cmd(Command::LoadReview { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("review refreshed after Cargo.toml rebase", 10.0, |h| h.thread("t-0001").and_then(|t| t.git.head).as_deref() == Some(head_cargo.as_str()));
    assert!(h.store.checks("demo", "t-0001")[0].stale(Some(&head_cargo)) && h.store.advisor("demo", "t-0001").unwrap().is_stale(Some(&head_cargo)));

    h.send_thread("t-0001", "change diff after rebase");
    h.wait("fresh advisor done for changed diff", 25.0, |h| {
        let head = h.thread("t-0001").and_then(|t| t.git.head);
        let adv = h.store.advisor("demo", "t-0001");
        head.as_deref().is_some_and(|hd| hd != head_cargo && adv.is_some_and(|r| r.status == ReviewStatus::Done && r.head == hd))
    });
    let head_changed = h.thread("t-0001").unwrap().git.head.unwrap();
    assert!(h.store.checks("demo", "t-0001")[0].stale(Some(&head_changed)));
    assert_eq!(h.calls().into_iter().filter(|c| c["role"] == "advisor").count(), 2);

    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("merge refused for stale safeguard", 5.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::Toast(msg) if msg.contains("Merge waits for 1 safeguard"))));
    assert_eq!(h.state("t-0001"), Some(StateKind::ReadyForReview));
}

#[test]
fn whitespace_only_change_invalidates_safeguards_and_reruns_auto_advisor() {
    use loom_core::advisor::ReviewStatus;
    use loom_core::model::StateKind;
    let rules = json!([
        coord("build py", "Starting.", json!([{"type": "start_thread", "title": "Whitespace sensitivity", "prompt": "Add calc.py and verify safeguards.", "repo": "demo", "done_when": ["Python indentation check passes"]}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "Add calc.py"}, "script": [{"fs": {"write": "calc.py", "content": "def calc():\n    return 1\n"}}, {"git_commit": "add calc.py"}, {"report": {"status": "done", "summary": "Added calc.py.", "safeguards": [{"id": 1, "status": "verified", "evidence": "calc.py:2 verified indentation"}]}}]},
        {"when": {"role": "thread", "contains": "reindent calc.py"}, "script": [{"fs": {"write": "calc.py", "content": "def calc():\n        return 1\n"}}, {"git_commit": "reindent calc.py"}, {"report": {"status": "done", "summary": "Re-indented calc.py."}}]},
        {"when": {"role": "advisor"}, "envelope": {"verdict": "clean", "findings": []}}
    ]);
    let mut h = cross_model_advisor_hub("patch-id-whitespace", rules, false);
    h.send("build py");
    h.wait("initial advisor done", 25.0, |h| h.store.advisor("demo", "t-0001").is_some_and(|r| r.status == ReviewStatus::Done));
    let head1 = h.thread("t-0001").unwrap().git.head.unwrap();
    assert!(h.store.checks("demo", "t-0001")[0].settled(Some(&head1)));

    h.send_thread("t-0001", "reindent calc.py");
    h.wait("fresh advisor done after whitespace change", 25.0, |h| {
        let head = h.thread("t-0001").and_then(|t| t.git.head);
        let adv = h.store.advisor("demo", "t-0001");
        head.as_deref().is_some_and(|hd| hd != head1 && adv.is_some_and(|r| r.status == ReviewStatus::Done && r.head == hd))
    });
    let head2 = h.thread("t-0001").unwrap().git.head.unwrap();
    assert!(h.store.checks("demo", "t-0001")[0].stale(Some(&head2)));
    assert_eq!(h.calls().into_iter().filter(|c| c["role"] == "advisor").count(), 2);

    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("merge refused for stale safeguard", 5.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::Toast(msg) if msg.contains("Merge waits for 1 safeguard"))));
    assert_eq!(h.state("t-0001"), Some(StateKind::ReadyForReview));
}

#[test]
fn modified_existing_tests_surface_in_pre_land_advisor_packet_and_review_event() {
    use loom_core::advisor::ReviewStatus;
    use loom_core::model::AdvisorReview;

    let rules = json!([
        coord("edit tests", "Starting.", json!([{
            "type": "start_thread",
            "title": "Weakened test check",
            "prompt": "Update parser and tests.",
            "repo": "demo"
        }])),
        quiet_reports(),
        {
            "when": {"role": "thread", "contains": "Update parser and tests."},
            "script": [
                {"fs": {"write": "tests/parser_test.rs", "content": "#[test]\nfn parses() {\n    assert!(true);\n}\n"}},
                {"git_commit": "relax existing test assertion"},
                {"report": {"status": "done", "summary": "Updated parser test."}}
            ]
        },
        {
            "when": {"role": "advisor"},
            "envelope": {"verdict": "clean", "findings": []}
        }
    ]);

    let mut h = H::with_config("advisor-modified-tests", rules, |c| {
        c.default_threads.model = "google/gemini-4-argon".into();
        c.default_advisor.model = "anthropic/claude-opus-5-5".into();
        c.default_advisor_review = AdvisorReview::CrossModel;
    });
    // Seed an existing test file on main before starting the thread.
    std::fs::create_dir_all(h.repo.join("tests")).unwrap();
    std::fs::write(h.repo.join("tests/parser_test.rs"), "#[test]\nfn parses() {\n    assert_eq!(2 + 2, 4);\n}\n").unwrap();
    git(&h.repo, &["add", "-A"]);
    git(&h.repo, &["commit", "-q", "-m", "seed existing test"]);

    h.send("edit tests");
    h.wait("advisor finished", 25.0, |h| {
        h.store.advisor("demo", "t-0001").is_some_and(|r| r.status == ReviewStatus::Done)
    });

    // 1. Pre-Land Advisor packet includes the Modified existing tests section.
    let advisor_calls: Vec<_> = h.calls().into_iter().filter(|c| c["role"] == "advisor").collect();
    assert_eq!(advisor_calls.len(), 1);
    let prompt = advisor_calls[0]["prompt"].as_str().unwrap();
    assert!(prompt.contains("## Modified existing tests"), "advisor packet should highlight modified existing tests:\n{prompt}");
    assert!(prompt.contains("- tests/parser_test.rs:3 (-1/+1)"), "advisor packet should list exact file and counts:\n{prompt}");

    // 2. LoadReview emits the same summary in UiEvent::Review.
    let mark = h.events.len();
    h.cmd(Command::LoadReview { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("review loaded with modified_tests", 10.0, |h| {
        h.events[mark..].iter().any(|e| matches!(
            e,
            UiEvent::Review { tid, modified_tests, .. }
                if tid == "t-0001" && modified_tests.iter().any(|m| m.starts_with("tests/parser_test.rs:3 (-1/+1)"))
        ))
    });
}
