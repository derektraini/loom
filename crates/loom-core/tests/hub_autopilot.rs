//! L2 Hub integration tests for opt-in YOLO / Auto-pilot thread shepherding (Phases 1–2):
//! - Full 7-stage loop (CheckSafeguards -> RunAdvisor -> Filter & AddressAdvisor -> PushBranch ->
//!   ReadyToSign) with deferred mid-loop ThreadReports and zero call path to merge.
//! - Base-conflict detection (`Mergeable::Conflicting` / local `merge-tree`) triggering `ask_rebase`.
//! - Immediate hard halt on `NeedsYou` and `Failed` safeguards without looping.
//! - Persisted retry circuit breaker (`max_loops` cap + duplicate finding signature cap) and
//!   `ResumeAutopilot` (`RetryOne` / `Full`).
//! - Human-wins preemption on direct thread messages (`Command::Send` to thread).
//! - Configurable `AutopilotAdvisorThreshold` (`BlockersOnly`, `MajorAndAbove`, `AllNotes`).
//! - Strict opt-in default (`Config.default_autopilot = false`), toggling on evaluates idle
//!   `ReadyForReview` threads, `PauseAllAutopilot`, and `ProjectStatus::Paused`.

mod common;
use common::*;
use loom_core::advisor::ReviewStatus;
use loom_core::autopilot::{AutopilotAdvisorThreshold, AutopilotResume, AutopilotStage, RebasePolicy};
use loom_core::checks::Status;
use loom_core::hub::{Command, MergeTarget, PermChoice, ProjectEdit, SendMode, Target};
use loom_core::model::StateKind::*;
use loom_core::model::{AdvisorReview, ConvBody, OutcomeStatus, PermissionMode, PipelineOutcome, TurnPhase};
use loom_core::pr::PrState;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

#[cfg(test)]
/// Fake `gh` CLI backed by a bare `origin.git`: records every invocation in `$dir/gh.log`,
/// opens PR #1 on `pr create`, returns live `headRefOid` from `origin.git` on `pr view`, and
/// optionally overrides `mergeable` via `$dir/mergeable`.
fn fake_gh(dir: &Path, origin: &Path) -> PathBuf {
    let bin = dir.join("gh");
    let script = format!(
        r#"#!/bin/sh
D='{d}'
O='{o}'
echo "$*" >> "$D/gh.log"
case "$1 $2" in
  "auth status") exit 0 ;;
  "pr view")
    if [ ! -f "$D/pr_open" ]; then
      echo "no pull requests found for branch" >&2
      exit 1
    fi
    HEAD_OID=$(GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 git --git-dir="$O" for-each-ref --format='%(objectname)' refs/heads/loom/ | head -n 1)
    MERGEABLE="MERGEABLE"
    if [ -f "$D/mergeable" ]; then MERGEABLE=$(cat "$D/mergeable"); fi
    IS_DRAFT="false"
    if [ -f "$D/pr_draft" ]; then IS_DRAFT="true"; fi
    printf '{{"number":1,"url":"https://github.com/o/r/pull/1","state":"OPEN","isDraft":%s,"mergeable":"%s","headRefOid":"%s","baseRefName":"main"}}' "$IS_DRAFT" "$MERGEABLE" "$HEAD_OID"
    exit 0 ;;
  "pr create")
    touch "$D/pr_open"
    case " $* " in
      *" --draft "*) touch "$D/pr_draft" ;;
      *) rm -f "$D/pr_draft" ;;
    esac
    echo "https://github.com/o/r/pull/1"
    exit 0 ;;
  "pr merge")
    echo "UNEXPECTED_PR_MERGE" >> "$D/gh.log"
    exit 99 ;;
esac
echo "unexpected: $*" >&2
exit 2
"#,
        d = dir.display(),
        o = origin.display()
    );
    std::fs::write(&bin, script).expect("write fake gh script");
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).expect("chmod fake gh script");
    bin
}

fn coordinator_report_turns(h: &H) -> usize {
    h.calls()
        .into_iter()
        .filter(|c| {
            c["role"] == "coordinator"
                && c["prompt"].as_str().is_some_and(|p| p.contains("<event type=\"thread_reports\">"))
        })
        .count()
}

fn full_autopilot_loop_rules() -> serde_json::Value {
    json!([
        coord("build widget", "Starting widget.", json!([{"type": "start_thread", "title": "Build widget", "prompt": "Implement widget feature.", "repo": "demo", "done_when": ["Widget unit tests pass"]}])),
        quiet_reports(),
        {"when": {"role": "thread", "turn": 1}, "script": [{"fs": {"write": "widget.txt", "content": "v1-bug\n"}}, {"git_commit": "add widget v1"}, {"report": {"status": "done", "summary": "Added widget v1"}}]},
        {"when": {"role": "thread", "contains": "Auto-pilot safeguard check"}, "script": [{"report": {"status": "done", "summary": "Verified widget safeguard", "verify": "cargo test widget: 4 passed", "safeguards": [{"id": 1, "status": "verified", "evidence": "cargo test widget: 4 passed"}]}}]},
        {"when": {"role": "thread", "contains": "Auto-pilot Advisor review"}, "script": [{"fs": {"write": "widget.txt", "content": "v2-fixed\n"}}, {"git_commit": "fix widget error handling"}, {"report": {"status": "done", "summary": "Fixed Advisor finding and re-verified safeguard", "verify": "cargo test widget: 5 passed", "safeguards": [{"id": 1, "status": "verified", "evidence": "cargo test widget: 5 passed"}]}}]},
        {"when": {"role": "advisor", "contains": "+v2-fixed"}, "envelope": {"verdict": "clean", "findings": []}},
        {"when": {"role": "advisor", "contains": "+v1-bug"}, "envelope": {"verdict": "findings", "findings": [
            {"severity": "major", "category": "defect", "location": "widget.txt:1", "title": "Missing error check in widget", "detail": "Handle empty widget state before returning.", "escalate": false},
            {"severity": "minor", "category": "defect", "location": "widget.txt:1", "title": "Minor style nit", "detail": "Purely advisory nit.", "escalate": false}
        ]}}
    ])
}

#[test]
fn full_autopilot_loop_safeguards_advisor_push_pr_stops_hard_at_ready_to_sign() {
    let ghdir = temp_dir("ap-full-gh");
    let origin_root = temp_dir("ap-full-origin");
    let origin = origin_root.join("origin.git");
    git(&origin_root, &["init", "-q", "--bare", origin.to_str().unwrap()]);
    let mut h = H::with_gh_bin("ap-full", full_autopilot_loop_rules(), fake_gh(&ghdir, &origin));
    git(&h.repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&h.repo, &["push", "-q", "-u", "origin", "main"]);

    assert_eq!((h.eff().advisor_review, h.eff().autopilot), (AdvisorReview::Off, false));
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PullRequests(true) });
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::AutopilotAdvisorThreshold(AutopilotAdvisorThreshold::MajorAndAbove) });
    h.wait("settings saved", 5.0, |h| h.eff().autopilot && h.eff().pull_requests);

    h.send("build widget");
    h.wait("ready to sign", 40.0, |h| h.thread("t-0001").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::ReadyToSign) && coordinator_report_turns(h) >= 1);

    let t = h.thread("t-0001").unwrap();
    assert_eq!((t.autopilot_state.stage, &t.autopilot_state.ready_head, t.autopilot_state.loops, t.state.kind(), t.git.landed), (AutopilotStage::ReadyToSign, &t.git.head, 1, ReadyForReview, false));
    let pr = t.pr.as_ref().expect("Stage 6 opened PR #1");
    assert_eq!((pr.number, pr.state), (1, PrState::Open));

    let gh_log = std::fs::read_to_string(ghdir.join("gh.log")).unwrap_or_default();
    assert!(gh_log.contains("pr create") && !gh_log.contains("pr merge"), "{gh_log}");
    assert_eq!(h.calls().into_iter().filter(|c| c["role"] == "advisor").count(), 2);

    let advisor_turn_text: String = h.thread_calls("t-0001").iter().flat_map(|c| c["turns"].as_array().into_iter().flatten()).filter_map(|t| t["text"].as_str()).find(|s| s.contains("Auto-pilot Advisor review")).expect("Stage 3 prompt").to_owned();
    assert!(advisor_turn_text.contains("Missing error check in widget") && !advisor_turn_text.contains("Minor style nit"));
    assert!(advisor_turn_text.contains("[1]"));
    assert_eq!(coordinator_report_turns(&h), 1);
    assert!(h.conv().iter().any(|e| matches!(&e.body, ConvBody::Outcome(o) if o.thread == "t-0001" && o.status == OutcomeStatus::Ready && o.text.contains("Auto-pilot ready to sign & merge PR #1"))));

    // Verify UsageRow.phase and <project>/pipeline.jsonl emission across worker, safeguard_verify,
    // advisor, advisor_fix, and pr_push phases.
    let usage_rows = h.store.usage("demo");
    let thread_phases: Vec<Option<TurnPhase>> = usage_rows
        .iter()
        .filter(|r| r.thread.as_deref() == Some("t-0001"))
        .map(|r| r.phase)
        .collect();
    assert!(thread_phases.contains(&Some(TurnPhase::Worker)), "expected Worker phase in usage.jsonl: {thread_phases:?}");
    assert!(thread_phases.contains(&Some(TurnPhase::Advisor)), "expected Advisor phase in usage.jsonl: {thread_phases:?}");
    assert!(thread_phases.contains(&Some(TurnPhase::AdvisorFix)), "expected AdvisorFix phase in usage.jsonl: {thread_phases:?}");

    let pipeline = h.store.pipeline("demo");
    assert!(pipeline.iter().any(|e| e.tid == "t-0001" && e.phase == TurnPhase::Worker && e.outcome == PipelineOutcome::Resolved), "{pipeline:?}");
    assert!(pipeline.iter().any(|e| e.tid == "t-0001" && e.phase == TurnPhase::Advisor && e.findings_delta == Some((2, 0)) && e.outcome == PipelineOutcome::Resolved), "{pipeline:?}");
    assert!(pipeline.iter().any(|e| e.tid == "t-0001" && e.phase == TurnPhase::AdvisorFix && e.outcome == PipelineOutcome::Resolved), "{pipeline:?}");
    assert!(pipeline.iter().any(|e| e.tid == "t-0001" && e.phase == TurnPhase::PrPush && e.outcome == PipelineOutcome::Resolved), "{pipeline:?}");
}

#[test]
fn autopilot_detects_pr_conflict_and_triggers_ask_rebase_without_merging() {
    let rules = json!([
        coord("edit shared", "Starting.", json!([start("Edit shared", "edit shared file")])),
        quiet_reports(),
        {
            "when": {"role": "thread", "turn": 1},
            "script": [
                {"fs": {"write": "shared.txt", "content": "thread-edit\n"}},
                {"git_commit": "edit shared"},
                {"report": {"status": "done", "summary": "Edited shared.txt"}}
            ]
        },
        // Stage 4 rebase prompt from Hub::ask_rebase -> resolve conflict commit.
        {
            "when": {"role": "thread", "contains": "hit conflicts"},
            "script": [
                {"fs": {"write": "shared.txt", "content": "resolved-clean\n"}},
                {"git_commit": "resolve conflict"},
                {"report": {"status": "done", "summary": "Rebased and resolved conflicts"}}
            ]
        },
        {
            "when": {"role": "advisor"},
            "envelope": {"verdict": "clean", "findings": []}
        }
    ]);

    let ghdir = temp_dir("ap-rebase-gh");
    let origin_root = temp_dir("ap-rebase-origin");
    let origin = origin_root.join("origin.git");
    git(&origin_root, &["init", "-q", "--bare", origin.to_str().unwrap()]);
    let gh_bin = fake_gh(&ghdir, &origin);
    // Simulate GitHub reporting CONFLICTING on the PR until resolved.
    std::fs::write(ghdir.join("mergeable"), "CONFLICTING").unwrap();

    let mut h = H::with_gh_bin("ap-rebase", rules, gh_bin);
    git(&h.repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&h.repo, &["push", "-q", "-u", "origin", "main"]);

    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PullRequests(true) });
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::AutopilotRebasePolicy(RebasePolicy::OnConflict) });
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.wait("settings saved", 5.0, |h| h.eff().autopilot && h.eff().pull_requests && h.eff().autopilot_rebase_policy == RebasePolicy::OnConflict);

    h.send("edit shared");

    // Wait for PR push -> on_pr_done sees CONFLICTING -> triggers ask_rebase -> worker resolves.
    h.wait("rebase prompt delivered", 35.0, |h| {
        h.thread_calls("t-0001")
            .iter()
            .flat_map(|c| c["turns"].as_array().into_iter().flatten())
            .any(|t| t["text"].as_str().is_some_and(|s| s.contains("hit conflicts")))
    });

    // Clear CONFLICTING once the worker resolved and re-pushed.
    std::fs::write(ghdir.join("mergeable"), "MERGEABLE").unwrap();
    h.wait("ready after rebase", 35.0, |h| {
        h.thread("t-0001")
            .is_some_and(|t| t.autopilot_state.stage == AutopilotStage::ReadyToSign)
    });

    let t = h.thread("t-0001").unwrap();
    assert!(!t.git.landed);
    assert_eq!(t.pr.as_ref().unwrap().state, PrState::Open);
    let gh_log = std::fs::read_to_string(ghdir.join("gh.log")).unwrap_or_default();
    assert!(!gh_log.contains("pr merge"));
}

#[test]
fn needs_you_and_failed_safeguards_halt_immediately_without_looping() {
    let rules = json!([
        coord("device task", "Starting.", json!([{"type": "start_thread", "title": "Device task", "prompt": "Implement device feature.", "repo": "demo", "done_when": ["Verify on physical hardware", "Run unit tests"]}])),
        coord("broken task", "Starting.", json!([{"type": "start_thread", "title": "Broken task", "prompt": "Try migration.", "repo": "demo", "done_when": ["Migration succeeds"]}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "device feature"}, "script": [{"fs": {"write": "dev.txt", "content": "ok\n"}}, {"git_commit": "add dev"}, {"report": {"status": "done", "summary": "Needs device verification", "safeguards": [{"id": 1, "status": "needs_you", "evidence": "Requires physical test hardware"}]}}]},
        {"when": {"role": "thread", "contains": "migration"}, "script": [{"fs": {"write": "mig.txt", "content": "broken\n"}}, {"git_commit": "add mig"}, {"report": {"status": "done", "summary": "Migration failed", "safeguards": [{"id": 1, "status": "failed", "evidence": "schema error on column 3"}]}}]},
        {"when": {"role": "advisor"}, "envelope": {"verdict": "clean", "findings": []}}
    ]);
    let mut h = H::new("ap-halt-sg", rules);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.wait("autopilot on", 5.0, |h| h.eff().autopilot);

    h.send("device task");
    h.wait("needs_you halted", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::PausedForHuman) && coordinator_report_turns(h) >= 1);
    let t1 = h.thread("t-0001").unwrap();
    assert_eq!((t1.autopilot_state.loops, h.store.checks("demo", "t-0001")[0].status), (0, Status::NeedsYou));
    assert!(t1.autopilot_state.reason.as_deref().is_some_and(|r| r.contains("needs you")));
    assert_eq!(h.calls().into_iter().filter(|c| c["role"] == "advisor").count(), 0);

    h.send("broken task");
    h.wait("failed halted", 30.0, |h| h.thread("t-0002").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::PausedForHuman));
    let t2 = h.thread("t-0002").unwrap();
    assert_eq!(t2.autopilot_state.loops, 0);
    assert!(t2.autopilot_state.reason.as_deref().is_some_and(|r| r.contains("failed")));
}

#[cfg(test)]
fn assert_circuit_breaker_max_loops_cap() {
    let rules_cap = json!([
        coord("many bugs", "Starting.", json!([start("Many bugs", "start many bugs")])),
        quiet_reports(),
        {"when": {"role": "thread", "turn": 1}, "script": [{"fs": {"write": "m.txt", "content": "step-1\n"}}, {"git_commit": "step 1"}, {"report": {"status": "done", "summary": "Step 1"}}]},
        {"when": {"role": "thread", "turn": 2}, "script": [{"fs": {"write": "m.txt", "content": "step-2\n"}}, {"git_commit": "step 2"}, {"report": {"status": "done", "summary": "Step 2"}}]},
        {"when": {"role": "thread", "turn": 3}, "script": [{"fs": {"write": "m.txt", "content": "step-3\n"}}, {"git_commit": "step 3"}, {"report": {"status": "done", "summary": "Step 3"}}]},
        {"when": {"role": "advisor", "contains": "+step-3"}, "envelope": {"verdict": "findings", "findings": [{"severity": "major", "category": "defect", "location": "m.txt:3", "title": "Third distinct bug", "detail": "Bug 3", "escalate": false}]}},
        {"when": {"role": "advisor", "contains": "+step-2"}, "envelope": {"verdict": "findings", "findings": [{"severity": "major", "category": "defect", "location": "m.txt:2", "title": "Second distinct bug", "detail": "Bug 2", "escalate": false}]}},
        {"when": {"role": "advisor", "contains": "+step-1"}, "envelope": {"verdict": "findings", "findings": [{"severity": "major", "category": "defect", "location": "m.txt:1", "title": "First distinct bug", "detail": "Bug 1", "escalate": false}]}}
    ]);
    let mut h2 = H::new("ap-cb-cap", rules_cap);
    h2.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::AutopilotMaxLoops(2) });
    h2.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h2.wait("settings2", 5.0, |h| h.eff().autopilot && h.eff().autopilot_max_loops == 2);
    h2.send("many bugs");
    h2.wait("max_loops tripped", 35.0, |h| h.thread("t-0001").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::CircuitTripped));
    let t2 = h2.store.load_thread("demo", "t-0001").expect("load thread");
    assert_eq!(t2.autopilot_state.loops, 2);
    assert!(t2.autopilot_state.reason.as_deref().is_some_and(|r| r.contains("2/2")));
}

#[test]
fn circuit_breaker_trips_on_duplicate_finding_and_max_loops_and_persists() {
    let rules_dup = json!([
        coord("sticky bug", "Starting.", json!([start("Sticky bug", "fix sticky bug")])),
        quiet_reports(),
        {"when": {"role": "thread", "turn": 1}, "script": [{"fs": {"write": "bug.txt", "content": "attempt-1\n"}}, {"git_commit": "initial bug"}, {"report": {"status": "done", "summary": "Initial attempt"}}]},
        {"when": {"role": "thread", "contains": "Auto-pilot Advisor review"}, "script": [{"report": {"status": "done", "summary": "Could not resolve finding"}}]},
        {"when": {"role": "advisor"}, "envelope": {"verdict": "findings", "findings": [{"severity": "blocker", "category": "defect", "location": "bug.txt:1", "title": "Unchecked null pointer", "detail": "Still dereferences null.", "escalate": false}]}}
    ]);
    let mut h = H::new("ap-cb-dup", rules_dup);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::AutopilotMaxLoops(5) });
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.wait("settings", 5.0, |h| h.eff().autopilot && h.eff().autopilot_max_loops == 5);

    h.send("sticky bug");
    h.wait("duplicate circuit tripped", 35.0, |h| h.thread("t-0001").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::CircuitTripped));
    let t = h.store.load_thread("demo", "t-0001").unwrap();
    assert_eq!((t.autopilot_state.stage, t.autopilot_state.loops, t.autopilot_state.repeat_count), (AutopilotStage::CircuitTripped, 2, 2));
    assert!(t.autopilot_state.last_finding_sig.as_deref().is_some_and(|s| s.starts_with("advisor:")));

    h.cmd(Command::ResumeAutopilot { slug: "demo".into(), tid: "t-0001".into(), mode: AutopilotResume::RetryOne });
    h.wait("retried once and tripped at cap", 35.0, |h| h.thread("t-0001").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::CircuitTripped && t.autopilot_state.loops == 5));
    assert_circuit_breaker_max_loops_cap();
}

#[test]
fn human_wins_preemption_pauses_autopilot_on_direct_thread_message() {
    let rules = json!([
        coord("work", "Starting.", json!([start("Work", "initial work")])),
        quiet_reports(),
        {
            "when": {"role": "thread", "turn": 1},
            "script": [
                {"fs": {"write": "w.txt", "content": "v1\n"}},
                {"git_commit": "v1"},
                {"report": {"status": "done", "summary": "v1 done"}}
            ]
        },
        {
            "when": {"role": "thread", "contains": "human tweak"},
            "script": [
                {"fs": {"write": "w.txt", "content": "v2-human\n"}},
                {"git_commit": "v2 human"},
                {"report": {"status": "done", "summary": "Applied human tweak"}}
            ]
        },
        {
            "when": {"role": "advisor"},
            "envelope": {"verdict": "clean", "findings": []}
        }
    ]);

    let mut h = H::new("ap-human", rules);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.wait("autopilot on", 5.0, |h| h.eff().autopilot);

    h.send("work");
    h.wait("initial ready", 30.0, |h| {
        h.thread("t-0001")
            .is_some_and(|t| t.autopilot_state.stage == AutopilotStage::ReadyToSign)
    });
    let adv_before = h.calls().into_iter().filter(|c| c["role"] == "advisor").count();
    assert_eq!(adv_before, 1);

    // Add an Open safeguard and send a direct user message to t-0001.
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Manual check".into() });
    h.wait("check added", 5.0, |h| h.store.checks("demo", "t-0001").len() == 1);

    h.cmd(Command::Send {
        slug: "demo".into(),
        target: Target::Thread("t-0001".into()),
        text: "Apply human tweak please".into(),
        mode: SendMode::Now,
    });
    h.wait("human turn finished", 30.0, |h| {
        h.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state.kind() == ReadyForReview)
    });

    // Human-wins preemption: paused_by_user == true, Auto-pilot did NOT nudge or run Advisor!
    let t = h.thread("t-0001").unwrap();
    assert!(t.autopilot_state.paused_by_user, "direct user message must pause Auto-pilot");
    assert_eq!(t.autopilot_state.stage, AutopilotStage::Idle);
    assert_eq!(t.turns, 2, "Auto-pilot must not dispatch follow-up turns while paused by user");
    let adv_after = h.calls().into_iter().filter(|c| c["role"] == "advisor").count();
    assert_eq!(adv_after, adv_before, "Advisor must not run while paused by user");

    // Explicit ResumeAutopilot re-arms Auto-pilot and shepherds the Open safeguard -> Advisor -> ReadyToSign.
    h.cmd(Command::ResumeAutopilot {
        slug: "demo".into(),
        tid: "t-0001".into(),
        mode: AutopilotResume::Full,
    });
    h.wait("resumed and active", 25.0, |h| {
        h.thread("t-0001").is_some_and(|t| !t.autopilot_state.paused_by_user && t.autopilot_state.loops >= 1)
    });
}

#[test]
fn advisor_threshold_controls_finding_routing_and_re_evaluates_on_change() {
    let rules = json!([
        coord("ship", "Starting.", json!([start("Ship", "ship change")])),
        quiet_reports(),
        {"when": {"role": "thread", "turn": 1}, "script": [{"fs": {"write": "s.txt", "content": "v1\n"}}, {"git_commit": "ship v1"}, {"report": {"status": "done", "summary": "v1 shipped"}}]},
        {"when": {"role": "thread", "contains": "Auto-pilot Advisor review"}, "script": [{"fs": {"write": "s.txt", "content": "v2-all-fixed\n"}}, {"git_commit": "fix all advisor notes"}, {"report": {"status": "done", "summary": "Fixed all notes"}}]},
        {"when": {"role": "advisor", "contains": "+v2-all-fixed"}, "envelope": {"verdict": "clean", "findings": []}},
        {"when": {"role": "advisor", "contains": "+v1"}, "envelope": {"verdict": "findings", "findings": [
            {"severity": "major", "category": "defect", "location": "s.txt:1", "title": "Major observation", "detail": "Could be sharper.", "escalate": false},
            {"severity": "minor", "category": "defect", "location": "s.txt:1", "title": "Minor observation", "detail": "Small nit.", "escalate": false}
        ]}}
    ]);
    let mut h = H::new("ap-thresh", rules);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::AutopilotAdvisorThreshold(AutopilotAdvisorThreshold::BlockersOnly) });
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.wait("blockers only", 5.0, |h| h.eff().autopilot && h.eff().autopilot_advisor_threshold == AutopilotAdvisorThreshold::BlockersOnly);

    h.send("ship");
    h.wait("ready under blockers_only", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::ReadyToSign));
    let t = h.thread("t-0001").unwrap();
    assert_eq!((t.turns, t.autopilot_state.loops), (1, 0));

    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::AutopilotAdvisorThreshold(AutopilotAdvisorThreshold::AllNotes) });
    h.wait("fixed under all_notes", 35.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2 && t.autopilot_state.stage == AutopilotStage::ReadyToSign));
    let fix_prompt: String = h.thread_calls("t-0001").iter().flat_map(|c| c["turns"].as_array().into_iter().flatten()).filter_map(|t| t["text"].as_str()).find(|s| s.contains("Auto-pilot Advisor review")).expect("AllNotes fix prompt").to_owned();
    assert!(fix_prompt.contains("Major observation") && fix_prompt.contains("Minor observation"));
}

#[test]
fn opt_in_default_toggle_evaluates_idle_thread_and_pause_all_halts() {
    let rules = json!([
        coord("build", "Starting.", json!([start("Build", "build code")])),
        quiet_reports(),
        {
            "when": {"role": "thread", "turn": 1},
            "script": [
                {"fs": {"write": "b.txt", "content": "v1\n"}},
                {"git_commit": "add b"},
                {"report": {"status": "done", "summary": "Built b"}}
            ]
        },
        {
            "when": {"role": "advisor"},
            "envelope": {"verdict": "clean", "findings": []}
        }
    ]);

    let mut h = H::new("ap-optin", rules);
    assert!(!h.eff().autopilot, "Config.default_autopilot must be false");

    // Thread finishes while Auto-pilot is off -> stays Idle, no Advisor run (advisor_review == Off).
    h.send("build");
    h.wait("done with autopilot off", 25.0, |h| h.state("t-0001") == Some(ReadyForReview));
    assert_eq!(h.thread("t-0001").unwrap().autopilot_state.stage, AutopilotStage::Idle);
    assert!(h.store.advisor("demo", "t-0001").is_none());

    // Toggling ProjectEdit::Autopilot(true) immediately evaluates the idle ReadyForReview thread!
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.wait("evaluated idle thread to ReadyToSign", 30.0, |h| {
        h.thread("t-0001")
            .is_some_and(|t| t.autopilot_state.stage == AutopilotStage::ReadyToSign)
            && h.store.advisor("demo", "t-0001").is_some_and(|r| r.status == ReviewStatus::Done)
    });

    // PauseAllAutopilot turns off project Auto-pilot cleanly.
    h.cmd(Command::PauseAllAutopilot { slug: "demo".into() });
    h.wait("paused all", 5.0, |h| !h.eff().autopilot);

    // Per-thread opt-out overrides project Auto-pilot = true, and ProjectStatus::Paused halts cleanly.
    h.cmd(Command::SetThreadAutopilot { slug: "demo".into(), tid: "t-0001".into(), autopilot: Some(false) });
    h.wait("thread opted out", 5.0, |h| h.thread("t-0001").is_some_and(|t| t.autopilot == Some(false)));
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.wait("project re-enabled", 5.0, |h| h.eff().autopilot);
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Opt-out check".into() });
    h.wait("check saved", 5.0, |h| h.store.checks("demo", "t-0001").len() == 1);
    assert_eq!(h.thread("t-0001").unwrap().turns, 1, "opted-out thread must not be nudged");

    h.cmd(Command::Pause { slug: "demo".into() });
    h.wait("project paused", 5.0, |h| h.project().status == loom_core::model::ProjectStatus::Paused);
}

#[test]
fn autopilot_batches_rebase_with_advisor_findings_and_tracks_separate_budgets() {
    let rules = json!([
        coord("edit shared", "Starting.", json!([start("Edit shared", "edit shared file")])),
        quiet_reports(),
        {"when": {"role": "thread", "turn": 1}, "script": [{"fs": {"write": "shared.txt", "content": "thread-v1\n"}}, {"git_commit": "edit shared v1"}, {"report": {"status": "done", "summary": "Edited shared.txt"}}]},
        {"when": {"role": "thread", "contains": "hit conflicts"}, "script": [{"fs": {"write": "shared.txt", "content": "rebased-and-fixed\n"}}, {"git_commit": "rebase and fix advisor finding"}, {"report": {"status": "done", "summary": "Rebased and fixed Advisor finding"}}]},
        {"when": {"role": "advisor", "contains": "+rebased-and-fixed"}, "envelope": {"verdict": "clean", "findings": []}},
        {"when": {"role": "advisor", "contains": "+thread-v1"}, "envelope": {"verdict": "findings", "findings": [{"severity": "major", "category": "defect", "location": "shared.txt:1", "title": "Missing error check", "detail": "Validate shared state.", "escalate": false}]}}
    ]);
    let ghdir = temp_dir("ap-batch-gh");
    let origin_root = temp_dir("ap-batch-origin");
    let origin = origin_root.join("origin.git");
    git(&origin_root, &["init", "-q", "--bare", origin.to_str().unwrap()]);
    let gh_bin = fake_gh(&ghdir, &origin);
    std::fs::write(ghdir.join("mergeable"), "CONFLICTING").unwrap();

    let mut h = H::with_gh_bin("ap-batch-rebase", rules, gh_bin);
    git(&h.repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&h.repo, &["push", "-q", "-u", "origin", "main"]);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PullRequests(true) });
    h.wait("pr enabled", 5.0, |h| h.eff().pull_requests);

    h.send("edit shared");
    h.wait("turn 1 done", 25.0, |h| h.state("t-0001") == Some(ReadyForReview));
    h.cmd(Command::Pr { slug: "demo".into(), op: loom_core::hub::PrOp::Open { tid: "t-0001".into() } });
    h.wait("PR conflicting", 25.0, |h| h.thread("t-0001").is_some_and(|t| t.pr.as_ref().is_some_and(|pr| pr.mergeable == Some(loom_core::pr::Mergeable::Conflicting))));

    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::AutopilotMaxLoops(1) });
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::AutopilotRebasePolicy(RebasePolicy::OnConflict) });
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.wait("batched prompt delivered", 35.0, |h| h.thread_calls("t-0001").iter().flat_map(|c| c["turns"].as_array().into_iter().flatten()).any(|t| t["text"].as_str().is_some_and(|s| s.contains("hit conflicts"))));

    std::fs::write(ghdir.join("mergeable"), "MERGEABLE").unwrap();
    h.wait("batched rebase+advisor reaches ReadyToSign", 40.0, |h| h.thread("t-0001").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::ReadyToSign));
    let t = h.thread("t-0001").unwrap();
    assert_eq!((t.turns, t.autopilot_state.loops, t.autopilot_state.rebase_loops), (2, 1, 1));
    let batched_prompt: String = h.thread_calls("t-0001").iter().flat_map(|c| c["turns"].as_array().into_iter().flatten()).filter_map(|t| t["text"].as_str()).find(|s| s.contains("hit conflicts")).expect("batched prompt").to_owned();
    assert!(batched_prompt.contains("Missing error check"));
}

#[test]
fn autopilot_stage6_stays_draft_only_under_sign_and_push_pr_mode() {
    let rules = json!([
        coord("build feature", "Starting.", json!([{
            "type": "start_thread",
            "title": "Build feature",
            "prompt": "build feature",
            "repo": "demo"
        }])),
        quiet_reports(),
        {
            "when": {"role": "thread", "turn": 1},
            "script": [
                {"fs": {"write": "feat.txt", "content": "ready\n"}},
                {"git_commit": "add feat"},
                {"report": {"status": "done", "summary": "Added feat"}}
            ]
        },
        {"when": {"role": "advisor"}, "envelope": {"verdict": "clean", "findings": []}}
    ]);

    let ghdir = temp_dir("ap-two-step-gh");
    let origin_root = temp_dir("ap-two-step-origin");
    let origin = origin_root.join("origin.git");
    git(&origin_root, &["init", "-q", "--bare", origin.to_str().unwrap()]);
    let gh_bin = fake_gh(&ghdir, &origin);

    let mut h = H::with_gh_bin("ap-two-step", rules, gh_bin);
    git(&h.repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&h.repo, &["push", "-q", "-u", "origin", "main"]);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PullRequests(true) });
    h.cmd(Command::UpdateProject {
        slug: "demo".into(),
        edit: ProjectEdit::PrLandingMode(loom_core::model::PrLandingMode::SignAndPushPr),
    });
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.wait("settings saved", 5.0, |h| {
        h.eff().pull_requests
            && h.eff().autopilot
            && h.eff().pr_landing_mode == loom_core::model::PrLandingMode::SignAndPushPr
    });

    h.send("build feature");
    h.wait("autopilot reaches ReadyToSign with Draft PR", 35.0, |h| {
        h.thread("t-0001")
            .is_some_and(|t| t.autopilot_state.stage == AutopilotStage::ReadyToSign && t.pr.is_some())
    });

    let t = h.thread("t-0001").unwrap();
    assert_eq!(t.pr.as_ref().map(|p| p.state), Some(PrState::Draft), "Stage 6 under SignAndPushPr must stay Draft-only");
    let log = std::fs::read_to_string(ghdir.join("gh.log")).unwrap_or_default();
    assert!(log.contains("--draft"), "Auto-pilot Stage 6 must pass --draft in SignAndPushPr mode: {log}");
    assert!(!log.contains("pr ready"), "Auto-pilot must never auto-mark-ready: {log}");
    assert!(!log.contains("pr merge"), "Auto-pilot must never auto-merge: {log}");
}

/// A thread whose three distinct bash calls are all gated, then holds its turn until stopped.
fn gated_then_hold() -> serde_json::Value {
    let ask = |cmd: &str| json!({"tool": "bash", "input": {"command": cmd}, "ask_permission": true, "result": "should not run"});
    json!([ask("cargo test --quiet"), ask("cargo build --quiet"), ask("cargo fmt --check"), {"text": "holding"}, {"sleep_ms": 600000}])
}

fn denial_rules(script: serde_json::Value) -> serde_json::Value {
    json!([coord("job", "Started.", json!([start("Job", "do denials")])), quiet_reports(), thread_rule("do denials", script)])
}

fn tripped(h: &H) -> bool {
    h.thread("t-0001").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::CircuitTripped)
}

#[test]
fn three_denied_tool_calls_in_one_turn_trip_autopilot_and_stop_the_turn() {
    // dontAsk denies every gated call. Known bad: with Auto-pilot on, the third denial trips the
    // circuit with a plain-English reason and ends the turn, which would otherwise hold forever.
    let mut h = H::new("ap-denials", denial_rules(gated_then_hold()));
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PermissionMode(PermissionMode::DontAsk) });
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.wait("settings saved", 5.0, |h| h.eff().autopilot && h.eff().permission_mode == PermissionMode::DontAsk);
    h.send("do a job");
    h.wait("circuit tripped by the third denial", 30.0, tripped);
    let t = h.thread("t-0001").unwrap();
    assert_eq!(t.autopilot_state.tripped_budget, Some(loom_core::autopilot::LoopBudget::Review));
    let reason = t.autopilot_state.reason.clone().unwrap_or_default();
    assert!(reason.contains("3 tool calls were denied") && reason.contains("Take over"), "{reason}");
    assert!(!t.autopilot_state.paused_by_user, "a trip is not the person's own pause");
    h.wait("turn stopped, not left holding", 30.0, |h| h.state("t-0001").is_some_and(|s| s != Working && s != Queued));
    assert!(h.transcript("t-0001").iter().any(|i| i.kind() == "system" && i.text().contains("3 tool calls were denied")));
    assert!(!h.transcript("t-0001").iter().any(|i| i.kind() == "tool"), "no denied call ran");
    // Explicit FixVerificationWithAutopilot must NOT bypass CircuitTripped without Resume.
    h.cmd(Command::FixVerificationWithAutopilot { slug: "demo".into(), tid: "t-0001".into() });
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::AutopilotFixVerification(true) });
    h.wait("sync after fix-verification attempt", 5.0, |h| h.eff().autopilot_fix_verification);
    let still_tripped = h.thread("t-0001").unwrap();
    assert_eq!(still_tripped.autopilot_state.stage, AutopilotStage::CircuitTripped, "FixVerificationWithAutopilot must not skip CircuitTripped");
    assert_eq!(still_tripped.autopilot_state.tripped_budget, Some(loom_core::autopilot::LoopBudget::Review));
    assert_eq!(still_tripped.autopilot_state.loops, 0, "must not consume a loop or dispatch while tripped");
    assert!(still_tripped.autopilot_state.reason.as_deref().unwrap_or("").contains("3 tool calls were denied"));
    // Resuming Auto-pilot clears the trip.
    h.cmd(Command::ResumeAutopilot { slug: "demo".into(), tid: "t-0001".into(), mode: AutopilotResume::Full });
    h.wait("resumed", 10.0, |h| !tripped(h));
}

#[test]
fn the_same_denials_do_not_trip_a_thread_that_is_not_on_autopilot() {
    // Known good: Auto-pilot is opt-in. Without it, three denials only deny; the turn carries on.
    let script = json!([
        {"tool": "bash", "input": {"command": "cargo test --quiet"}, "ask_permission": true, "result": "no"},
        {"tool": "bash", "input": {"command": "cargo build --quiet"}, "ask_permission": true, "result": "no"},
        {"tool": "bash", "input": {"command": "cargo fmt --check"}, "ask_permission": true, "result": "no"},
        {"report": {"status": "done", "summary": "gave up politely"}}
    ]);
    let mut h = H::new("ap-denials-off", denial_rules(script));
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PermissionMode(PermissionMode::DontAsk) });
    h.wait("dontAsk saved", 5.0, |h| h.eff().permission_mode == PermissionMode::DontAsk);
    h.send("do a job");
    h.wait("turn finished", 30.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1));
    let t = h.thread("t-0001").unwrap();
    assert_eq!(t.autopilot_state.stage, AutopilotStage::Idle);
    assert_eq!(h.thread_gates("t-0001").iter().filter(|g| g["allow"] == false).count(), 3);
    // Sending FixVerificationWithAutopilot while Auto-pilot is off must refuse and never enable it.
    h.cmd(Command::FixVerificationWithAutopilot { slug: "demo".into(), tid: "t-0001".into() });
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::AutopilotFixVerification(true) });
    h.wait("sync after off-guard", 5.0, |h| h.eff().autopilot_fix_verification);
    let after = h.thread("t-0001").unwrap();
    assert_eq!((after.autopilot, after.autopilot_state.stage, after.autopilot_state.loops), (None, AutopilotStage::Idle, 0));
}

#[test]
fn a_person_denying_three_requests_hands_the_thread_back_from_autopilot() {
    // The user's own Deny counts too: after three in a turn Auto-pilot yields and the turn stops.
    let mut h = H::new("ap-user-denials", denial_rules(gated_then_hold()));
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.wait("autopilot on", 5.0, |h| h.eff().autopilot);
    h.send("do a job");
    for needle in ["cargo test", "cargo build"] {
        h.wait(&format!("card open: {needle}"), 20.0, |h| h.transcript("t-0001").iter().any(|i| i.kind() == "permission" && i.status() == "open" && i.detail().contains(needle)));
        let id = h.transcript("t-0001").into_iter().find(|i| i.kind() == "permission" && i.status() == "open" && i.detail().contains(needle)).unwrap().id();
        h.cmd(Command::AnswerPermission { slug: "demo".into(), tid: "t-0001".into(), req: id, choice: PermChoice::Deny(None) });
        h.wait("denied", 10.0, |h| h.transcript("t-0001").iter().any(|i| i.kind() == "permission" && i.status() == "denied" && i.detail().contains(needle)));
        assert!(!tripped(&h), "two denials do not trip");
    }
    h.wait("card open: cargo fmt", 20.0, |h| h.transcript("t-0001").iter().any(|i| i.kind() == "permission" && i.status() == "open" && i.detail().contains("cargo fmt")));
    let id = h.transcript("t-0001").into_iter().find(|i| i.kind() == "permission" && i.status() == "open").unwrap().id();
    h.cmd(Command::AnswerPermission { slug: "demo".into(), tid: "t-0001".into(), req: id, choice: PermChoice::Deny(None) });
    h.wait("third denial trips", 30.0, tripped);
    h.wait("turn stopped", 30.0, |h| h.state("t-0001").is_some_and(|s| s != Working && s != Queued));
}

#[test]
fn an_unattended_autopilot_thread_waits_on_you_and_never_auto_approves() {
    // Unattended floor: the person is away and Auto-pilot is on. An unrecognized tool (fail-closed
    // as a write) and a shell call each stop the thread as Needs you; hours later nothing was
    // approved on the person's behalf and the thread is still waiting, not hung or failed.
    let script = json!([
        {"tool": "mcp__demo__lookup", "input": {"q": "x"}, "ask_permission": true, "result": "should not run"},
        {"tool": "bash", "input": {"command": "cargo test --quiet"}, "ask_permission": true, "result": "should not run"},
        {"report": {"status": "done", "summary": "finished"}}
    ]);
    let mut h = H::with_presence("ap-unattended", denial_rules(script), |_| {});
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.wait("autopilot on", 5.0, |h| h.eff().autopilot);
    h.send("do a job");
    let card = |h: &H, needle: &str| h.transcript("t-0001").into_iter().find(|i| i.kind() == "permission" && i.status() == "open" && i.detail().contains(needle));
    h.wait("the unknown tool asks", 20.0, |h| h.state("t-0001") == Some(WaitingOnYou) && card(h, "q").is_some());
    h.away(6 * 3600);
    h.wait("still asking after hours away", 5.0, |h| h.state("t-0001") == Some(WaitingOnYou));
    let unknown = card(&h, "q").unwrap();
    assert!(matches!(&unknown.scope(), Some(loom_core::scope::ScopeReach::Outside { reason, .. }) if reason.contains("does not recognize")), "{:?}", unknown.scope());
    assert!(h.thread_gates("t-0001").is_empty(), "nothing was answered for the person");
    // The person comes back and denies it: the shell call asks next, and still nothing auto-approves.
    h.back();
    h.cmd(Command::AnswerPermission { slug: "demo".into(), tid: "t-0001".into(), req: unknown.id(), choice: PermChoice::Deny(None) });
    h.wait("the shell call asks", 20.0, |h| card(h, "cargo test").is_some() && h.state("t-0001") == Some(WaitingOnYou));
    assert_eq!(h.thread_gates("t-0001").iter().filter(|g| g["allow"] == true).count(), 0);
    let t = h.thread("t-0001").unwrap();
    assert_eq!(t.autopilot_state.stage, AutopilotStage::Idle, "one denial is not a trip: {:?}", t.autopilot_state);
}

fn at_land_clean_rules() -> serde_json::Value {
    json!([
        coord("two parallel features", "Starting both.", json!([
            {"type": "start_thread", "title": "Feature A", "prompt": "build feature a", "repo": "demo", "done_when": ["Feature A tests pass"]},
            {"type": "start_thread", "title": "Feature B", "prompt": "build feature b", "repo": "demo", "done_when": ["Feature B tests pass"]}
        ])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "build feature a"}, "script": [{"fs": {"write": "feature_a.txt", "content": "alpha\n"}}, {"git_commit": "add feature a"}, {"report": {"status": "done", "summary": "Added feature A", "safeguards": [{"id": 1, "status": "verified", "evidence": "cargo test a: ok"}]}}]},
        {"when": {"role": "thread", "contains": "build feature b"}, "script": [{"fs": {"write": "feature_b.txt", "content": "beta\n"}}, {"git_commit": "add feature b"}, {"report": {"status": "done", "summary": "Added feature B", "safeguards": [{"id": 1, "status": "verified", "evidence": "cargo test b: ok"}]}}]},
        {"when": {"role": "advisor"}, "envelope": {"verdict": "clean", "findings": []}}
    ])
}

#[test]
fn autopilot_at_land_defers_mid_flight_rebase_and_host_clean_rebase_lands_with_zero_worker_turns() {
    let mut h = H::new("ap-at-land-clean", at_land_clean_rules());
    assert_eq!(h.eff().autopilot_rebase_policy, RebasePolicy::AtLand);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.wait("autopilot on", 5.0, |h| h.eff().autopilot && h.eff().autopilot_rebase_policy == RebasePolicy::AtLand);

    h.send("two parallel features");
    h.wait("both threads ReadyToSign", 40.0, |h| {
        h.thread("t-0001").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::ReadyToSign)
            && h.thread("t-0002").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::ReadyToSign)
    });
    let b_before = h.thread("t-0002").unwrap();
    assert!(!b_before.autopilot_state.base_stale && b_before.turns == 1);
    let advisor_calls_before = h.calls().into_iter().filter(|c| c["role"] == "advisor").count();

    // Land Feature A onto main: under AtLand, Feature B stays ReadyToSign with base_stale = true (0 turns).
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: MergeTarget::LocalOnly });
    h.wait("A landed and B marked base_stale", 15.0, |h| {
        h.state("t-0001") == Some(Resolved)
            && h.thread("t-0002").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::ReadyToSign && t.autopilot_state.base_stale)
    });
    assert_eq!((h.thread("t-0002").unwrap().turns, h.thread("t-0002").unwrap().autopilot_state.rebase_loops), (1, 0));

    // Land Feature B: host-side clean rebase fast-path runs in <5s with 0 worker turns and carries forward Safeguards & Advisor.
    let land_started = std::time::Instant::now();
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0002".into(), target: MergeTarget::LocalOnly });
    h.wait("B host-rebased cleanly and landed", 15.0, |h| h.state("t-0002") == Some(Resolved));
    assert!(land_started.elapsed() < std::time::Duration::from_secs(5), "host clean rebase + land must finish in <5s");

    let b_after = h.thread("t-0002").unwrap();
    assert_eq!((b_after.turns, b_after.autopilot_state.base_stale, b_after.git.landed), (1, false, true));
    assert!(h.repo.join("feature_a.txt").exists() && h.repo.join("feature_b.txt").exists());
    assert_eq!(h.calls().into_iter().filter(|c| c["role"] == "advisor").count(), advisor_calls_before);
    let sg = &h.store.checks("demo", "t-0002")[0];
    assert_eq!((sg.status, sg.evidence.as_ref().and_then(|e| e.head.as_deref())), (Status::Verified, b_after.git.head.as_deref()));

    let pipeline = h.store.pipeline("demo");
    assert!(pipeline.iter().any(|e| e.tid == "t-0002" && e.phase == TurnPhase::Rebase && e.trigger == "autopilot_at_land" && e.outcome == PipelineOutcome::Skipped), "{pipeline:?}");
    assert!(pipeline.iter().any(|e| e.tid == "t-0002" && e.phase == TurnPhase::Rebase && e.trigger == "host_rebase" && e.outcome == PipelineOutcome::Resolved && e.cost_usd == Some(0.0) && e.duration_ms < 5_000), "{pipeline:?}");
    assert!(pipeline.iter().any(|e| e.tid == "t-0002" && e.phase == TurnPhase::Gate && e.trigger == "clean_rebase_carry_forward" && e.outcome == PipelineOutcome::Skipped), "{pipeline:?}");
    assert!(pipeline.iter().any(|e| e.tid == "t-0002" && e.phase == TurnPhase::Advisor && e.trigger == "clean_rebase_carry_forward" && e.outcome == PipelineOutcome::Skipped), "{pipeline:?}");
    assert!(pipeline.iter().any(|e| e.tid == "t-0002" && e.phase == TurnPhase::Gate && e.trigger == "land" && e.outcome == PipelineOutcome::Resolved), "{pipeline:?}");
}

fn at_land_conflict_rules() -> serde_json::Value {
    json!([
        coord("two conflicting edits", "Starting both.", json!([
            {"type": "start_thread", "title": "Edit A", "prompt": "edit shared a", "repo": "demo"},
            {"type": "start_thread", "title": "Edit B", "prompt": "edit shared b", "repo": "demo"}
        ])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "edit shared a"}, "script": [{"fs": {"write": "README.md", "content": "version-from-A\n"}}, {"git_commit": "edit README in A"}, {"report": {"status": "done", "summary": "Updated README in A"}}]},
        {"when": {"role": "thread", "contains": "edit shared b"}, "script": [{"fs": {"write": "README.md", "content": "version-from-B\n"}}, {"git_commit": "edit README in B"}, {"report": {"status": "done", "summary": "Updated README in B"}}]},
        {"when": {"role": "thread", "contains": "hit conflicts"}, "script": [{"fs": {"write": "README.md", "content": "merged-A-and-B\n"}}, {"git_commit": "resolve README conflict"}, {"report": {"status": "done", "summary": "Resolved conflict in README.md"}}]},
        {"when": {"role": "advisor"}, "envelope": {"verdict": "clean", "findings": []}}
    ])
}

#[test]
fn autopilot_host_rebase_aborts_on_textual_conflict_and_wakes_worker_with_pipeline_telemetry() {
    let mut h = H::new("ap-at-land-conflict", at_land_conflict_rules());
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.wait("autopilot on", 5.0, |h| h.eff().autopilot && h.eff().autopilot_rebase_policy == RebasePolicy::AtLand);

    h.send("two conflicting edits");
    h.wait("both ReadyToSign", 40.0, |h| {
        h.thread("t-0001").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::ReadyToSign)
            && h.thread("t-0002").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::ReadyToSign)
    });

    // Land A onto main: B stays ReadyToSign with base_stale = true and 0 mid-flight turns.
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: MergeTarget::LocalOnly });
    h.wait("A landed and B base_stale", 15.0, |h| {
        h.state("t-0001") == Some(Resolved)
            && h.thread("t-0002").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::ReadyToSign && t.autopilot_state.base_stale)
    });
    assert_eq!(h.thread("t-0002").unwrap().turns, 1, "AtLand must defer even conflicting rebase until Land");

    // Land B: host rebase hits conflict on README.md, aborts cleanly (0 REBASE_HEAD), records Churn, wakes worker B.
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0002".into(), target: MergeTarget::LocalOnly });
    h.wait("worker B woke on conflict and finished turn 2", 40.0, |h| {
        h.thread("t-0002").is_some_and(|t| t.turns >= 2 && t.autopilot_state.stage == AutopilotStage::ReadyToSign)
    });

    let b_wt = PathBuf::from(h.thread("t-0002").unwrap().cwd);
    let rebase_head = std::process::Command::new("git")
        .args(["-C", b_wt.to_str().unwrap(), "rev-parse", "--verify", "--quiet", "REBASE_HEAD"])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(!rebase_head.status.success(), "no stale REBASE_HEAD may remain after conflict abort");

    let rebase_prompt: String = h.thread_calls("t-0002").iter().flat_map(|c| c["turns"].as_array().into_iter().flatten()).filter_map(|t| t["text"].as_str()).find(|s| s.contains("hit conflicts")).expect("worker B conflict rebase prompt").to_owned();
    assert!(rebase_prompt.contains("README.md"), "prompt should name conflicting file: {rebase_prompt}");

    let pipeline = h.store.pipeline("demo");
    assert!(pipeline.iter().any(|e| e.tid == "t-0002" && e.phase == TurnPhase::Rebase && e.trigger == "host_rebase" && e.outcome == PipelineOutcome::Churn), "{pipeline:?}");
    assert!(pipeline.iter().any(|e| e.tid == "t-0002" && e.phase == TurnPhase::Rebase && e.trigger == "autopilot" && e.outcome == PipelineOutcome::Resolved), "{pipeline:?}");
    assert!(h.store.usage("demo").iter().any(|r| r.thread.as_deref() == Some("t-0002") && r.phase == Some(TurnPhase::Rebase)));
}

fn verification_fix_pipeline_rules() -> serde_json::Value {
    json!([
        coord("fix failing test", "Starting.", json!([start("Fix failing test", "run broken test")])),
        quiet_reports(),
        {"when": {"role": "thread", "turn": 1}, "script": [{"fs": {"write": "calc.txt", "content": "buggy\n"}}, {"git_commit": "add buggy calc"}, {"tool": "bash", "input": {"command": "cargo test calc"}, "result": "test calc::adds ... FAILED\n\nfailures:\n\n---- calc::adds stdout ----\nthread 'calc::adds' panicked at src/calc.rs:4:5:\nassertion failed: 2 + 2 == 5\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored"}, {"report": {"status": "done", "summary": "Added calc (test failing)"}}]},
        {"when": {"role": "thread", "contains": "failing verification"}, "script": [{"fs": {"write": "calc.txt", "content": "fixed\n"}}, {"git_commit": "fix calc"}, {"tool": "bash", "input": {"command": "cargo test calc"}, "result": "test calc::adds ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored"}, {"report": {"status": "done", "summary": "Fixed failing calc test"}}]},
        {"when": {"role": "advisor"}, "envelope": {"verdict": "clean", "findings": []}}
    ])
}

#[test]
fn autopilot_verification_fix_and_repeated_rebase_emit_pipeline_telemetry_outcomes() {
    let mut h = H::new("ap-verif-pipeline", verification_fix_pipeline_rules());
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::AutopilotFixVerification(true) });
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.wait("settings", 5.0, |h| h.eff().autopilot && h.eff().autopilot_fix_verification);

    h.send("fix failing test");
    h.wait("verification fixed and ReadyToSign", 40.0, |h| {
        h.thread("t-0001").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::ReadyToSign)
    });

    assert!(h.store.usage("demo").iter().any(|r| r.thread.as_deref() == Some("t-0001") && r.phase == Some(TurnPhase::VerificationFix)));
    let pipeline = h.store.pipeline("demo");
    assert!(pipeline.iter().any(|e| e.tid == "t-0001" && e.phase == TurnPhase::VerificationFix && e.outcome == PipelineOutcome::Resolved && e.findings_delta == Some((1, 0))), "{pipeline:?}");

    // Two consecutive disjoint commits on main + AskRebase before landing:
    // host-side clean rebase handles both with 0 worker turns; the second marks Superseded.
    let turns_before = h.thread("t-0001").unwrap().turns;
    for (file, msg, want) in [
        ("main1.txt", "main disjoint 1", PipelineOutcome::Resolved),
        ("main2.txt", "main disjoint 2", PipelineOutcome::Superseded),
    ] {
        std::fs::write(h.repo.join(file), format!("{msg}\n")).unwrap();
        git(&h.repo, &["add", file]);
        git(&h.repo, &["commit", "-qm", msg]);
        h.cmd(Command::AskRebase { slug: "demo".into(), tid: "t-0001".into() });
        h.wait(msg, 15.0, |h| {
            h.store.pipeline("demo").iter().any(|e| {
                e.tid == "t-0001" && e.phase == TurnPhase::Rebase && e.trigger == "host_rebase" && e.outcome == want
            })
        });
    }
    assert_eq!(h.thread("t-0001").unwrap().turns, turns_before, "both clean host rebases used 0 worker turns");
}

fn conflicting_up_to_date_rules() -> serde_json::Value {
    json!([
        coord("build feat", "Starting.", json!([start("Build feat", "build feat work")])),
        quiet_reports(),
        {"when": {"role": "thread", "turn": 1}, "script": [{"fs": {"write": "feat.txt", "content": "v1\n"}}, {"git_commit": "add feat"}, {"report": {"status": "done", "summary": "Added feat"}}]},
        {"when": {"role": "advisor"}, "envelope": {"verdict": "clean", "findings": []}}
    ])
}

#[test]
fn autopilot_land_terminates_after_already_up_to_date_host_rebase_on_conflicting_pr_and_diverged_base() {
    let ghdir = temp_dir("ap-uptodate-loop-gh");
    let origin_root = temp_dir("ap-uptodate-loop-origin");
    let origin = origin_root.join("origin.git");
    git(&origin_root, &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
    std::fs::write(ghdir.join("mergeable"), "CONFLICTING").unwrap();

    let mut h = H::with_gh_bin("ap-uptodate-loop", conflicting_up_to_date_rules(), fake_gh(&ghdir, &origin));
    git(&h.repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&h.repo, &["push", "-q", "-u", "origin", "main"]);
    // Diverge local main and origin/main before starting the thread (worktree forks from origin/main).
    let peer = origin_root.join("peer");
    git(&origin_root, &["clone", "-q", origin.to_str().unwrap(), peer.to_str().unwrap()]);
    std::fs::write(peer.join("remote_diverge.txt"), "remote\n").unwrap();
    git(&peer, &["add", "remote_diverge.txt"]);
    git(&peer, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-qm", "advance origin/main"]);
    git(&peer, &["push", "-q", "origin", "main"]);
    std::fs::write(h.repo.join("local_diverge.txt"), "local\n").unwrap();
    git(&h.repo, &["add", "local_diverge.txt"]);
    git(&h.repo, &["commit", "-qm", "diverge local main"]);

    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PullRequests(true) });
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.wait("settings", 5.0, |h| h.eff().autopilot && h.eff().pull_requests && h.eff().autopilot_rebase_policy == RebasePolicy::AtLand);

    h.send("build feat");
    h.wait("ReadyToSign with base_stale on CONFLICTING PR", 40.0, |h| {
        h.thread("t-0001").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::ReadyToSign && t.autopilot_state.base_stale)
    });

    // Click Land (GitHubPr): host rebase sees AlreadyUpToDate -> enters merge_pr ONCE ->
    // GitHub reports CONFLICTING -> terminates cleanly with a toast and zero re-spawn loop.
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: MergeTarget::GitHubPr });
    h.wait("merge terminates cleanly on conflict without looping", 15.0, |h| {
        h.toasts().iter().any(|m| m.contains("has merge conflicts")) && h.state("t-0001") == Some(ReadyForReview)
    });

    let host_rebases = h.store.pipeline("demo").into_iter().filter(|e| e.tid == "t-0001" && e.phase == TurnPhase::Rebase && e.trigger == "host_rebase").count();
    assert_eq!(host_rebases, 1, "host rebase must run at most once on AlreadyUpToDate (no re-spawn loop)");
    assert_eq!(h.thread("t-0001").unwrap().turns, 1, "no extra worker turns spawned");
}

#[test]
fn autopilot_host_rebase_clean_refunds_budget_when_head_advances() {
    let ghdir = temp_dir("ap-clean-refund-gh");
    let origin_root = temp_dir("ap-clean-refund-origin");
    let origin = origin_root.join("origin.git");
    git(&origin_root, &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
    std::fs::write(ghdir.join("mergeable"), "CONFLICTING").unwrap();

    let mut h = H::with_gh_bin("ap-clean-refund", conflicting_up_to_date_rules(), fake_gh(&ghdir, &origin));
    git(&h.repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&h.repo, &["push", "-q", "-u", "origin", "main"]);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PullRequests(true) });
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.wait("settings", 5.0, |h| h.eff().autopilot && h.eff().pull_requests);

    h.send("build feat");
    h.wait("ReadyToSign with PR", 40.0, |h| {
        h.thread("t-0001").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::ReadyToSign && t.pr.is_some())
    });
    let old_head = h.thread("t-0001").unwrap().git.head.clone();

    let peer = origin_root.join("peer");
    git(&origin_root, &["clone", "-q", origin.to_str().unwrap(), peer.to_str().unwrap()]);
    std::fs::write(peer.join("disjoint.txt"), "disjoint\n").unwrap();
    git(&peer, &["add", "disjoint.txt"]);
    git(&peer, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-qm", "disjoint"]);
    git(&peer, &["push", "-q", "origin", "main"]);

    std::fs::write(ghdir.join("mergeable"), "MERGEABLE").unwrap();
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::AutopilotRebasePolicy(RebasePolicy::OnConflict) });
    h.wait("clean rebase refunded and ReadyToSign", 35.0, |h| {
        h.thread("t-0001").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::ReadyToSign && t.git.head != old_head)
    });

    let t = h.thread("t-0001").unwrap();
    assert_eq!(t.autopilot_state.rebase_loops, 0, "clean host rebase advancing head must refund rebase_loops");
    assert_eq!(t.turns, 1, "clean host rebase must not spawn a worker turn");
}

#[test]
fn autopilot_host_rebase_already_up_to_date_never_refunds_and_trips_breaker() {
    let rules = json!([
        coord("build feat", "Starting.", json!([start("Build feat", "build feat work")])),
        quiet_reports(),
        {"when": {"role": "thread", "turn": 1}, "script": [{"fs": {"write": "feat.txt", "content": "v1\n"}}, {"git_commit": "add feat"}, {"report": {"status": "done", "summary": "Added feat"}}]},
        {"when": {"role": "thread", "contains": "hit conflicts"}, "script": [{"report": {"status": "done", "summary": "Already up to date"}}]},
        {"when": {"role": "advisor"}, "envelope": {"verdict": "clean", "findings": []}}
    ]);
    let ghdir = temp_dir("ap-uptodate-breaker-gh");
    let origin_root = temp_dir("ap-uptodate-breaker-origin");
    let origin = origin_root.join("origin.git");
    git(&origin_root, &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
    std::fs::write(ghdir.join("mergeable"), "CONFLICTING").unwrap();

    let mut h = H::with_gh_bin("ap-uptodate-breaker", rules, fake_gh(&ghdir, &origin));
    git(&h.repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&h.repo, &["push", "-q", "-u", "origin", "main"]);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PullRequests(true) });
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::AutopilotMaxLoops(2) });
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::AutopilotRebasePolicy(RebasePolicy::OnConflict) });
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.wait("settings", 5.0, |h| h.eff().autopilot && h.eff().pull_requests && h.eff().autopilot_max_loops == 2);

    h.send("build feat");
    h.wait("circuit tripped on AlreadyUpToDate", 40.0, |h| {
        h.thread("t-0001").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::CircuitTripped)
    });

    let t = h.thread("t-0001").unwrap();
    assert!(t.autopilot_state.rebase_loops >= 2, "AlreadyUpToDate must never refund rebase_loops: {:?}", t.autopilot_state);
}

#[test]
fn autopilot_host_rebase_failure_escalates_to_paused_for_human() {
    let rules = json!([
        coord("build feat", "Starting.", json!([start("Build feat", "build feat work")])),
        quiet_reports(),
        {"when": {"role": "thread", "turn": 1}, "script": [{"fs": {"write": "README.md", "content": "thread-v1\n"}}, {"git_commit": "edit README"}, {"report": {"status": "done", "summary": "Edited README"}}]},
        {"when": {"role": "advisor"}, "envelope": {"verdict": "clean", "findings": []}}
    ]);
    let mut h = H::new("ap-host-fail", rules);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.wait("autopilot on", 5.0, |h| h.eff().autopilot);

    h.send("build feat");
    h.wait("ReadyToSign", 30.0, |h| {
        h.thread("t-0001").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::ReadyToSign)
    });

    std::fs::write(h.repo.join("README.md"), "main-conflict\n").unwrap();
    git(&h.repo, &["add", "README.md"]);
    git(&h.repo, &["commit", "-qm", "main conflict"]);
    let wt = PathBuf::from(h.thread("t-0001").unwrap().cwd);
    std::fs::write(wt.join("README.md"), "dirty-uncommitted\n").unwrap();

    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::AutopilotRebasePolicy(RebasePolicy::OnConflict) });
    h.wait("escalated to PausedForHuman", 25.0, |h| {
        h.thread("t-0001").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::PausedForHuman)
    });

    let t = h.thread("t-0001").unwrap();
    assert!(t.autopilot_state.reason.as_deref().is_some_and(|r| r.contains("Host rebase")), "{:?}", t.autopilot_state.reason);
}

#[test]
fn autopilot_at_land_suppresses_conflicts_only_pr_wakeup_and_host_rebase_keeps_session_warm() {
    let ghdir = temp_dir("ap-pr-suppress-gh");
    let origin_root = temp_dir("ap-pr-suppress-origin");
    let origin = origin_root.join("origin.git");
    git(&origin_root, &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
    std::fs::write(ghdir.join("mergeable"), "MERGEABLE").unwrap();

    let mut h = H::with_gh_bin("ap-pr-suppress", conflicting_up_to_date_rules(), fake_gh(&ghdir, &origin));
    git(&h.repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&h.repo, &["push", "-q", "-u", "origin", "main"]);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PullRequests(true) });
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.wait("settings", 5.0, |h| {
        h.eff().autopilot && h.eff().pull_requests && h.eff().autopilot_rebase_policy == RebasePolicy::AtLand
    });

    h.send("build feat");
    h.wait("ReadyToSign with PR", 40.0, |h| {
        h.thread("t-0001").is_some_and(|t| {
            t.autopilot_state.stage == AutopilotStage::ReadyToSign
                && t.pr.is_some()
                && !t.autopilot_state.base_stale
        })
    });
    let t0 = h.thread("t-0001").unwrap();
    let old_base_oid = t0.base_oid().map(str::to_owned);
    let old_head = t0.git.head.clone();
    let old_sid = t0.native_session_id.clone();

    let peer = origin_root.join("peer");
    git(&origin_root, &["clone", "-q", origin.to_str().unwrap(), peer.to_str().unwrap()]);
    std::fs::write(peer.join("disjoint.txt"), "disjoint\n").unwrap();
    git(&peer, &["add", "disjoint.txt"]);
    git(&peer, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-qm", "disjoint"]);
    git(&peer, &["push", "-q", "origin", "main"]);
    std::fs::write(ghdir.join("mergeable"), "CONFLICTING").unwrap();

    h.cmd(Command::Pr { slug: "demo".into(), op: loom_core::hub::PrOp::Refresh { tid: "t-0001".into() } });
    h.wait("base_stale and transcript attention", 25.0, |h| {
        h.thread("t-0001").is_some_and(|t| t.autopilot_state.base_stale)
            && h.transcript("t-0001").iter().any(|i| i.text().contains("needs attention"))
    });
    assert!(
        h.coordinator_prompts().iter().all(|p| !p.contains("needs attention")),
        "conflicts-only PR attention must be suppressed when ReadyToSign && base_stale"
    );

    std::fs::write(ghdir.join("mergeable"), "MERGEABLE").unwrap();
    h.cmd(Command::UpdateProject {
        slug: "demo".into(),
        edit: ProjectEdit::AutopilotRebasePolicy(RebasePolicy::OnConflict),
    });
    h.wait("clean host rebase advanced head", 35.0, |h| {
        h.thread("t-0001").is_some_and(|t| {
            t.git.head != old_head && t.autopilot_state.stage == AutopilotStage::ReadyToSign
        })
    });

    let t = h.thread("t-0001").unwrap();
    assert_ne!(t.base_oid(), old_base_oid.as_deref());
    assert_eq!(t.resume_key.as_ref().and_then(|rk| rk.base_oid.as_deref()), t.base_oid());
    assert_eq!(t.native_session_id, old_sid);
    assert_eq!(t.turns, 1, "clean host rebase must keep session warm with 0 worker turns");
}

#[test]
fn autopilot_pass2_advisor_uses_scoped_verification_and_major_never_blocks_land() {
    use loom_core::checks::Origin;
    let rules = json!([
        coord("build widget", "Starting.", json!([start("Build widget", "implement widget safely")])),
        quiet_reports(),
        {"when": {"role": "thread", "turn": 1}, "script": [
            {"fs": {"write": "untouched.txt", "content": "untouched-pass1\n"}},
            {"fs": {"write": "widget.txt", "content": "v1-bug\n"}},
            {"git_commit": "initial widget and untouched file"},
            {"report": {"status": "done", "summary": "Added widget and untouched"}}
        ]},
        {"when": {"role": "thread", "contains": "Auto-pilot Advisor review"}, "script": [
            {"fs": {"write": "widget.txt", "content": "v2-fixed\n"}},
            {"git_commit": "fix widget validation"},
            {"report": {"status": "done", "summary": "Fixed widget validation"}}
        ]},
        {"when": {"role": "advisor", "contains": "Pre-land scoped verification (Pass 2+)"}, "envelope": {"verdict": "clean", "findings": []}},
        {"when": {"role": "advisor", "contains": "+v1-bug"}, "envelope": {"verdict": "findings", "findings": [
            {"severity": "major", "category": "defect", "location": "widget.txt:1", "title": "Missing error check in widget", "detail": "Handle empty widget state.", "escalate": true, "safeguard": "Should not auto-promote major"},
            {"severity": "minor", "category": "defect", "location": "untouched.txt:1", "title": "Minor naming nit", "detail": "Advisory only.", "escalate": true}
        ]}}
    ]);

    let mut h = H::new("ap-pass2-scoped", rules);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.wait("autopilot on", 5.0, |h| h.eff().autopilot && h.eff().autopilot_advisor_threshold == AutopilotAdvisorThreshold::MajorAndAbove);

    h.send("build widget");
    h.wait("ReadyToSign after Pass 2 scoped clean", 40.0, |h| {
        h.thread("t-0001").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::ReadyToSign)
    });

    // Major and Minor findings with LLM escalate:true must NEVER create Origin::Advisor safeguards.
    let checks = h.store.checks("demo", "t-0001");
    assert!(checks.iter().all(|c| c.origin != Origin::Advisor), "Major/Minor must not auto-promote to Origin::Advisor safeguards: {checks:?}");

    // Advisor ran twice: Pass 1 full base..HEAD audit, Pass 2 Scoped Verification over prev_head..HEAD.
    let adv_calls: Vec<_> = h.calls().into_iter().filter(|c| c["role"] == "advisor").collect();
    assert_eq!(adv_calls.len(), 2, "expected Pass 1 + Pass 2 Advisor calls");
    let p1 = adv_calls[0]["prompt"].as_str().unwrap();
    let p2 = adv_calls[1]["prompt"].as_str().unwrap();
    assert!(p1.contains("# Pre-land review:") && p1.contains("## Raw git diff (base..HEAD)") && p1.contains("+untouched-pass1"), "Pass 1 must audit full base..HEAD");
    assert!(p2.contains("# Pre-land scoped verification (Pass 2+)"), "Pass 2 must use scoped verification mode: {p2}");
    assert!(p2.contains("## Prior Advisor findings") && p2.contains("Missing error check in widget"), "Pass 2 must pass prior findings");
    assert!(p2.contains("## Incremental fix diff") && p2.contains("+v2-fixed"), "Pass 2 must pass incremental prev_head..HEAD diff");
    assert!(!p2.contains("+untouched-pass1"), "Pass 2 must NOT re-send untouched Pass 1 diff lines");

    let sys_prompt = std::fs::read_to_string(h.store.thread_dir("demo", "t-0001").join("advisor/system.md")).unwrap_or_default();
    assert!(sys_prompt.contains("Pass 2+ Scoped Verification"), "system.md should switch to scoped verification prompt on Pass 2+");
}

#[test]
fn dismissed_or_confirmed_advisor_finding_sticks_across_autopilot_and_pass2() {
    use loom_core::checks::{CheckPatch, Origin};
    let blocker_findings = json!({"verdict": "findings", "findings": [
        {"severity": "blocker", "category": "defect", "location": "a.txt:1", "title": "Blocker A dismiss me", "detail": "Detail A", "escalate": true, "safeguard": "Guard A dismissed"},
        {"severity": "blocker", "category": "defect", "location": "a.txt:2", "title": "Blocker B confirm me", "detail": "Detail B", "escalate": true, "safeguard": "Guard B confirmed"}
    ]});
    let rules = json!([
        coord("build a", "Starting.", json!([start("Build A", "do work a")])),
        quiet_reports(),
        {"when": {"role": "thread", "turn": 1}, "script": [{"fs": {"write": "a.txt", "content": "v1\n"}}, {"git_commit": "v1"}, {"report": {"status": "done", "summary": "done v1"}}]},
        {"when": {"role": "thread", "contains": "add v2"}, "script": [{"fs": {"write": "a.txt", "content": "v2\n"}}, {"git_commit": "v2"}, {"report": {"status": "done", "summary": "done v2"}}]},
        {"when": {"role": "advisor"}, "envelope": blocker_findings}
    ]);
    let mut h = H::with_config("ap-dismiss-stick", rules, |c| {
        c.default_advisor_review = AdvisorReview::Always;
    });
    h.send("build a");
    h.wait("pass 1 advisor created 2 safeguards", 25.0, |h| h.store.checks("demo", "t-0001").len() == 2);
    let c_a = h.store.checks("demo", "t-0001").into_iter().find(|c| c.text == "Guard A dismissed").unwrap();
    let c_b = h.store.checks("demo", "t-0001").into_iter().find(|c| c.text == "Guard B confirmed").unwrap();

    // Dismiss Guard A and confirm Guard B, then enable Auto-pilot: must go straight to ReadyToSign without fixing either.
    h.cmd(Command::DeleteCheck { slug: "demo".into(), tid: "t-0001".into(), id: c_a.id });
    h.cmd(Command::UpdateCheck { slug: "demo".into(), tid: "t-0001".into(), id: c_b.id, patch: CheckPatch { text: None, done: Some(true) } });
    h.wait("checks updated", 5.0, |h| {
        let cs = h.store.checks("demo", "t-0001");
        cs.len() == 1 && cs[0].id == c_b.id && cs[0].status == Status::Confirmed
    });
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Autopilot(true) });
    h.wait("ReadyToSign without redispatching dismissed/confirmed findings", 15.0, |h| {
        h.thread("t-0001").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::ReadyToSign)
    });
    assert_eq!(h.thread("t-0001").unwrap().turns, 1, "must not dispatch worker for dismissed or confirmed findings");

    // New commit triggers Pass 2 Scoped Verification: prior dismissed/confirmed findings are omitted from prompt,
    // and even though fake Advisor re-emits both, Guard A is not re-created and Auto-pilot reaches ReadyToSign with 0 extra fix turns.
    h.cmd(Command::Send { slug: "demo".into(), target: Target::Thread("t-0001".into()), text: "add v2".into(), mode: SendMode::Now });
    h.wait("pass 2 advisor done", 25.0, |h| h.calls().into_iter().filter(|c| c["role"] == "advisor").count() == 2);
    h.cmd(Command::ResumeAutopilot { slug: "demo".into(), tid: "t-0001".into(), mode: AutopilotResume::Full });
    h.wait("ReadyToSign after pass 2", 20.0, |h| {
        h.thread("t-0001").is_some_and(|t| t.autopilot_state.stage == AutopilotStage::ReadyToSign)
    });

    let adv_calls: Vec<_> = h.calls().into_iter().filter(|c| c["role"] == "advisor").collect();
    let p2 = adv_calls[1]["prompt"].as_str().unwrap();
    assert!(p2.contains("# Pre-land scoped verification (Pass 2+)"));
    assert!(!p2.contains("Blocker A dismiss me") && !p2.contains("Blocker B confirm me"), "Pass 2 prompt must omit dismissed/confirmed prior findings: {p2}");
    let final_checks = h.store.checks("demo", "t-0001");
    assert_eq!(final_checks.len(), 1, "dismissed Advisor safeguard must not be re-created on Pass 2: {final_checks:?}");
    assert_eq!((final_checks[0].origin, final_checks[0].status, final_checks[0].text.as_str()), (Origin::Advisor, Status::Confirmed, "Guard B confirmed"));
    assert_eq!(h.thread("t-0001").unwrap().turns, 2, "Auto-pilot must not dispatch worker after Pass 2 re-flags dismissed/confirmed findings");
}

/// Bench: how long the hub cannot answer while a landing re-checks N ready Auto-pilot siblings.
/// `LOOM_BENCH_REPO` (optional) is a repository whose `main` is used as the history.
/// `LOOM_BENCH_SIBLINGS=1,3,5 cargo test -p loom-core --profile bench-ui --test hub_autopilot bench_landing -- --ignored --nocapture`
#[test]
#[ignore = "bench"]
fn bench_landing_with_ready_siblings() {
    let sizes = std::env::var("LOOM_BENCH_SIBLINGS").unwrap_or_else(|_| "1,3,5,20".into());
    for n in sizes.split(',').map(|s| s.trim().parse::<usize>().unwrap()) {
        let total = n + 1;
        let starts: Vec<_> = (0..total).map(|i| start(&format!("T{i}"), &format!("job{i:03} edit"))).collect();
        let mut rules: Vec<_> = starts.chunks(4).enumerate().map(|(j, c)| coord(&format!("go{j:03}"), "Started.", json!(c))).collect();
        rules.push(quiet_reports());
        rules.extend((0..total).map(|i| thread_rule(&format!("job{i:03}"), work_script(&format!("a{i}.txt"), "did"))));
        let mut h = H::with_config("bench-siblings", json!(rules), |c| c.default_max_parallel = 8);
        if let Ok(src) = std::env::var("LOOM_BENCH_REPO") {
            git(&h.repo, &["fetch", "-q", &src, "main"]);
            git(&h.repo, &["reset", "-q", "--hard", "FETCH_HEAD"]);
        }
        for j in 0..total.div_ceil(4) {
            h.send(&format!("go{j:03}"));
            h.wait("started", 60.0, |h| h.threads().len() >= ((j + 1) * 4).min(total));
        }
        h.wait("all ready", 90.0, |h| h.threads().iter().all(|t| t.state.kind() == ReadyForReview));
        h.settle();
        h.hub.shutdown();
        for mut t in h.threads() {
            let head = t.git.head.clone().unwrap();
            let rec = serde_json::from_value(json!({"head": head, "status": "done", "verdict": "clean", "provider": "pi", "model": "haiku", "effort": "low", "started": 1, "finished": 2})).unwrap();
            h.store.save_advisor("demo", &t.id, &rec).unwrap();
            t.autopilot = Some(true);
            t.autopilot_state.stage = AutopilotStage::ReadyToSign;
            t.autopilot_state.ready_head = Some(head);
            h.store.save_thread("demo", &t).unwrap();
        }
        h.restart();
        h.wait("loaded", 60.0, |h| !h.events.is_empty());
        std::thread::sleep(std::time::Duration::from_secs(1));
        h.drain();
        h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: MergeTarget::LocalOnly });
        // A refused command is answered at once by an idle hub, so its delay is the time the hub was busy.
        let (t0, mut worst) = (std::time::Instant::now(), 0.0_f64);
        while t0.elapsed().as_secs_f64() < 3.0 {
            let asked = std::time::Instant::now();
            h.cmd(Command::Pr { slug: "demo".into(), op: loom_core::hub::PrOp::MarkReady { tid: "zz".into() } });
            while !format!("{:?}", h.rx.recv_timeout(std::time::Duration::from_secs(60)).unwrap()).contains("Pull requests are off") {}
            worst = worst.max(asked.elapsed().as_secs_f64() * 1e3);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let stale = h.store.list_threads("demo").iter().filter(|t| t.autopilot_state.base_stale).count();
        println!("siblings={n} marked_stale={stale} worst_hub_stall_ms={worst:.1}");
        assert_eq!(stale, n, "every sibling must learn that its base moved");
    }
}

/// Bench: the git part alone, a check per sibling against the shared check.
#[test]
#[ignore = "bench"]
fn bench_shared_base_check() {
    let root = temp_dir("bench-shared-base");
    let repo = root.join("repo");
    init_repo(&repo);
    if let Ok(src) = std::env::var("LOOM_BENCH_REPO") {
        git(&repo, &["fetch", "-q", &src, "main"]);
        git(&repo, &["reset", "-q", "--hard", "FETCH_HEAD"]);
    }
    let sib: Vec<(PathBuf, String)> = (0..60).map(|i| {
        let wt = root.join(format!("w{i}"));
        git(&repo, &["worktree", "add", "-q", "--no-checkout", "-b", &format!("loom/w{i}"), wt.to_str().unwrap(), "main"]);
        let c = git(&wt, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", &format!("w{i}")]).trim().to_owned();
        git(&wt, &["update-ref", &format!("refs/heads/loom/w{i}"), &c]);
        (wt, c)
    }).collect();
    let old_main = git(&repo, &["rev-parse", "main"]).trim().to_owned();
    git(&repo, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "--allow-empty", "-m", "landed"]);
    let landed = git(&repo, &["rev-parse", "main"]).trim().to_owned();
    let refs: Vec<String> = (0..60).map(|i| format!("refs/heads/loom/w{i}")).collect();
    let time = |f: &dyn Fn() -> usize| {
        let s = std::time::Instant::now();
        (f(), s.elapsed().as_secs_f64() * 1e3)
    };
    // `lack`: the ordinary landing. `have`: the worst case for the shared check, where it can answer for nobody.
    for (case, main) in [("lack", &landed), ("have", &old_main)] {
        git(&repo, &["update-ref", "refs/heads/main", main]);
        for n in [1, 3, 5, 20, 60] {
            let (mut one, mut many) = (Vec::new(), Vec::new());
            for _ in 0..9 {
                let a = time(&|| sib[..n].iter().filter(|(w, h)| loom_core::git::base_moved_ahead(w, "main", h)).count());
                let b = time(&|| {
                    let moved = loom_core::git::base_moved_ahead_many(&repo, "main", &refs[..n]);
                    sib[..n].iter().filter(|(w, h)| moved(w, "main", h)).count()
                });
                assert_eq!(a.0, b.0);
                one.push(a.1);
                many.push(b.1);
            }
            one.sort_by(f64::total_cmp);
            many.sort_by(f64::total_cmp);
            println!("{case} siblings={n:2} each med={:6.1} min={:6.1}  shared med={:6.1} min={:6.1} ms", one[4], one[0], many[4], many[0]);
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}
