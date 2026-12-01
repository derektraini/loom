//! Full worker lifecycle with the real hub, Codex adapter, subprocess pipes and git worktree.
mod common;
use common::*;
use loom_core::hub::{Command, PermChoice, UiEvent};
use loom_core::model::ThreadState::{ReadyForReview, Stopped, WaitingOnYou};
use serde_json::json;
use std::path::Path;

fn worker_awaiting_approval(tag: &str) -> (H, String) {
    let mut h = H::with_config(tag, json!([quiet_reports()]), |config| {
        config.default_threads.provider = "codex".into();
        config.default_threads.model = "gpt-test".into();
    });
    h.wait("Codex ChatGPT account discovered", 12.0, |h| {
        h.events.iter().any(|event| matches!(event, UiEvent::Providers(providers) if providers.iter().any(|p|
            p.provider == "codex" && p.usable() && p.signed_in == Some(true) && p.account.as_deref() == Some("ChatGPT (Plus)")
        )))
    });
    let tid = "t-0001";
    h.cmd(Command::StartThread {
        slug: h.slug.clone(),
        title: "Codex edit".into(),
        prompt: "Write the worktree file.".into(),
        repo: Some("demo".into()),
    });
    h.wait("Codex command approval", 12.0, |h| {
        h.state(tid) == Some(WaitingOnYou) && h.transcript(tid).iter().any(|i| i.kind == "permission" && i.status == "open")
    });
    let permission = h
        .transcript(tid)
        .into_iter()
        .find(|i| i.kind == "permission" && i.status == "open")
        .unwrap();
    (h, permission.id)
}

#[test]
fn codex_approval_worktree_and_native_resume_survive_restart() {
    let (mut h, req) = worker_awaiting_approval("codex-resume");
    let tid = "t-0001";
    let thread = h.thread(tid).unwrap();
    assert_eq!(thread.provider, "codex");
    assert_ne!(Path::new(&thread.cwd), h.repo);
    let edit = Path::new(&thread.cwd).join("codex-work.txt");
    assert!(!edit.exists());
    h.send_thread(tid, "Keep the change small.");
    h.wait("steer joined the turn waiting for approval", 12.0, |h| {
        h.transcript(tid).iter().any(|i| i.text == "Keep the change small." && i.detail == "steered")
    });
    h.cmd(Command::AnswerPermission {
        slug: h.slug.clone(),
        tid: tid.into(),
        req,
        choice: PermChoice::AllowOnce,
    });
    h.wait("Codex edit ready for review", 12.0, |h| h.state(tid) == Some(ReadyForReview));
    assert_eq!(std::fs::read_to_string(edit).unwrap(), "from Codex\n");
    assert!(!h.repo.join("codex-work.txt").exists());
    let completed = h.thread(tid).unwrap();
    assert_eq!(completed.last_report, "Created the Codex worktree file");
    assert_eq!(completed.native_session_id, "01928210-0000-7000-8000-000000000001");

    h.restart();
    h.send_thread(tid, "Confirm the same session can continue.");
    h.wait("second Codex report", 12.0, |h| {
        h.thread(tid)
            .is_some_and(|t| t.turns == 2 && t.state == ReadyForReview && t.last_report == "Resumed the same Codex session")
    });
    assert_eq!(h.thread(tid).unwrap().native_session_id, completed.native_session_id);
}

#[test]
fn denying_a_codex_approval_finishes_the_turn_without_the_edit() {
    let (mut h, req) = worker_awaiting_approval("codex-deny");
    let tid = "t-0001";
    h.cmd(Command::AnswerPermission {
        slug: h.slug.clone(),
        tid: tid.into(),
        req: req.clone(),
        choice: PermChoice::Deny,
    });
    h.wait("Codex received the refusal", 12.0, |h| {
        h.thread(tid)
            .is_some_and(|t| t.turns == 1 && t.last_report == "Left the worktree untouched")
    });
    assert!(h.transcript(tid).iter().any(|i| i.id == req && i.status == "denied"));
    assert!(!Path::new(&h.thread(tid).unwrap().cwd).join("codex-work.txt").exists());
}

#[test]
fn stopping_a_codex_turn_expires_its_outstanding_approval() {
    let (mut h, req) = worker_awaiting_approval("codex-stop");
    let tid = "t-0001";
    h.cmd(Command::StopThread {
        slug: h.slug.clone(),
        tid: tid.into(),
    });
    h.wait("Codex interrupted", 12.0, |h| {
        h.state(tid) == Some(Stopped) && h.transcript(tid).iter().any(|i| i.id == req && i.status == "expired")
    });
    assert!(!Path::new(&h.thread(tid).unwrap().cwd).join("codex-work.txt").exists());
}

#[test]
fn existing_claude_work_continues_in_place_on_codex() {
    let mut action = start("First pass", "Write the first change.");
    action["provider"] = "claude".into();
    let rules = json!([
        coord("start on Claude", "Started.", json!([action])),
        thread_rule(
            "Write the first change.",
            work_script("first.txt", "First change landed on the worktree")
        ),
        quiet_reports()
    ]);
    let mut h = H::with_config("codex-handoff", rules, |config| {
        config.default_threads.provider = "codex".into();
        config.default_threads.model = "gpt-test".into();
    });
    let tid = "t-0001";
    h.send("Please start on Claude.");
    h.wait("Claude finished", 12.0, |h| h.state(tid) == Some(ReadyForReview));
    let before = h.thread(tid).unwrap();
    assert_eq!(before.provider, "claude");
    h.cmd(Command::Handoff {
        slug: h.slug.clone(),
        tid: tid.into(),
        to: Some("codex".into()),
    });
    h.wait("handoff packet saved", 12.0, |h| {
        h.transcript(tid)
            .iter()
            .any(|i| i.kind == "handoff" && i.status == "done" && i.text.contains("First change landed on the worktree"))
    });
    h.send_thread(tid, "Make the second change with Codex.");
    h.wait("Codex has received the follow-up", 12.0, |h| {
        h.transcript(tid).iter().any(|i| i.kind == "permission" && i.status == "open")
    });
    let req = h
        .transcript(tid)
        .into_iter()
        .find(|i| i.kind == "permission" && i.status == "open")
        .unwrap()
        .id;
    h.cmd(Command::AnswerPermission {
        slug: h.slug.clone(),
        tid: tid.into(),
        req,
        choice: PermChoice::AllowOnce,
    });
    h.wait("second pass ready for review", 12.0, |h| {
        h.thread(tid).is_some_and(|t| t.turns == 2 && t.state == ReadyForReview)
    });
    let after = h.thread(tid).unwrap();
    assert_eq!(after.provider_trail(), ["claude", "codex"]);
    assert_eq!(before.cwd, after.cwd);
    assert_eq!(before.branch, after.branch);
    assert_ne!(before.native_session_id, after.native_session_id);
    assert_eq!(after.segments.last().unwrap().native_session_id, after.native_session_id);
    assert!(Path::new(&after.cwd).join("first.txt").is_file());
    assert!(Path::new(&after.cwd).join("codex-work.txt").is_file());
}

#[test]
fn codex_session_approval_does_not_grant_every_command() {
    let (mut h, req) = worker_awaiting_approval("codex-approval-scope");
    let tid = "t-0001";
    h.cmd(Command::AnswerPermission {
        slug: h.slug.clone(),
        tid: tid.into(),
        req,
        choice: PermChoice::AllowSession,
    });
    h.wait("Codex accepted session approval", 12.0, |h| h.state(tid) == Some(ReadyForReview));
    assert!(h.thread(tid).unwrap().allowed_tools.is_empty());
    assert!(h.transcript(tid).iter().any(|item| item.kind == "permission" && item.status == "allowed_process"));

    h.send_thread(tid, "Please run another command.");
    h.wait("a new Codex approval still needs a decision", 12.0, |h| {
        h.state(tid) == Some(WaitingOnYou) && h.transcript(tid).iter().any(|item| item.kind == "permission" && item.status == "open")
    });
}
