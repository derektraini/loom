//! L2 Open PR: opt-in only, a missing `gh` said plainly, push to a real (bare) origin through a
//! fake `gh`, the PR's state read back onto the thread, and a merge on GitHub noticed on refresh.

mod common;
use common::*;
use loom_core::hub::{Command, ProjectPatch, UiEvent};
use loom_core::model::ThreadState::*;
use loom_core::pr::PrState;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// A fake `gh`: `auth status` succeeds; `pr view` prints `$dir/pr.json` (or "no pull requests
/// found"); `pr create` writes an open PR there and prints its URL. Every call is logged.
fn fake_gh(dir: &Path) -> std::path::PathBuf {
    let bin = dir.join("gh");
    let script = format!(
        r#"#!/bin/sh
D='{d}'
echo "$*" >> "$D/gh.log"
case "$1 $2" in
  "auth status") exit 0 ;;
  "pr view")
    if [ -f "$D/pr.json" ]; then cat "$D/pr.json"; exit 0; fi
    echo "no pull requests found for branch" >&2; exit 1 ;;
  "pr create")
    printf '%s' '{{"number":1,"url":"https://github.com/o/r/pull/1","state":"OPEN","isDraft":false,"reviewDecision":"REVIEW_REQUIRED"}}' > "$D/pr.json"
    echo "https://github.com/o/r/pull/1"; exit 0 ;;
esac
echo "unexpected: $*" >&2; exit 2
"#,
        d = dir.display()
    );
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

fn set_gh(path: &Path) {
    // Only this test binary reads it, and it has one test.
    unsafe { std::env::set_var(loom_core::pr::GH_BIN_ENV, path) };
}

#[test]
fn open_pr_is_opt_in_pushes_and_tracks_the_pr_state() {
    let rules = json!([coord("one edit", "Started.", json!([start("Add file", "job add")])), quiet_reports(), thread_rule("job add", work_script("new.txt", "Added new.txt"))]);
    let mut h = H::new("openpr", rules);
    let root = h.repo.parent().unwrap().to_path_buf();
    let origin = root.join("origin.git");
    git(&root, &["init", "-q", "--bare", origin.to_str().unwrap()]);
    git(&h.repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    let ghdir = root.join("ghfake");
    std::fs::create_dir_all(&ghdir).unwrap();
    let gh = fake_gh(&ghdir);

    h.send("make one edit");
    h.wait("ready", 30.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let branch = h.thread("t-0001").unwrap().branch.unwrap();
    let open = |h: &H| h.cmd(Command::OpenPr { slug: "demo".into(), tid: "t-0001".into() });

    // Off by default: nothing is pushed.
    assert!(!h.project().pull_requests);
    open(&h);
    h.wait("refused while off", 5.0, |h| h.toasts().iter().any(|t| t.contains("Pull requests are off")));
    h.cmd(Command::UpdateProject { slug: "demo".into(), patch: ProjectPatch { pull_requests: Some(true), ..ProjectPatch::default() } });
    h.wait("turned on", 5.0, |h| h.project().pull_requests);

    // A missing gh is said plainly, and nothing is pushed.
    set_gh(&root.join("no-such-gh"));
    open(&h);
    h.wait("missing gh", 10.0, |h| h.toasts().iter().any(|t| t.contains("Pull request not opened") && t.contains("GitHub CLI")));
    assert_eq!(git(&origin, &["branch", "--list"]), "", "nothing was pushed");

    // With gh: the branch is pushed to origin and the PR is recorded on the thread.
    set_gh(&gh);
    open(&h);
    h.wait("pr opened", 15.0, |h| h.thread("t-0001").is_some_and(|t| t.pr.is_some()));
    let pr = h.thread("t-0001").unwrap().pr.unwrap();
    assert_eq!((pr.number, pr.state, pr.review.as_deref()), (1, PrState::Open, Some("Review required")));
    assert!(git(&origin, &["branch", "--list"]).contains(&branch), "the branch is on origin");
    let log = std::fs::read_to_string(ghdir.join("gh.log")).unwrap();
    assert!(log.contains(&format!("pr create --head {branch} --base main --title Add file")), "{log}");
    h.wait("transcript says so", 5.0, |h| h.transcript("t-0001").iter().any(|i| i.text.contains("opened pull request #1")));
    // The thread itself is untouched: still ready for the local merge.
    assert_eq!(h.state("t-0001"), Some(ReadyForReview));

    // Pressed again, it pushes to the same PR instead of opening another.
    open(&h);
    h.wait("pushed again", 15.0, |h| h.transcript("t-0001").iter().any(|i| i.text.contains("Pushed to pull request #1")));
    assert_eq!(std::fs::read_to_string(ghdir.join("gh.log")).unwrap().matches("pr create").count(), 1);

    // Merged on GitHub: opening Review re-reads it and the thread says so once.
    std::fs::write(ghdir.join("pr.json"), r#"{"number":1,"url":"https://github.com/o/r/pull/1","state":"MERGED","isDraft":false,"reviewDecision":"APPROVED"}"#).unwrap();
    h.cmd(Command::LoadReview { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("merged state", 10.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Merged));
    h.wait("merged note", 5.0, |h| h.transcript("t-0001").iter().any(|i| i.text.contains("merged on GitHub")));
    assert!(h.events.iter().any(|e| matches!(e, UiEvent::Review { .. })));
}
