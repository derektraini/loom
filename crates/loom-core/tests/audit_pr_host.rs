//! Audit (PR host): Open PR targets the repository `origin` names (its host, owner and name), never
//! whatever gh would pick from other remotes, and the sign-in check asks that host.

mod common;
use common::*;
use loom_core::hub::{Command, PrOp, ProjectEdit};
use loom_core::model::StateKind::*;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

#[cfg(test)]
/// A fake `gh` that logs `GH_HOST=… GH_REPO=… <args>` per call. `auth status` succeeds; `pr view`
/// prints `$dir/pr.json` (or "no pull requests found"); `pr create` writes an open PR there.
fn fake_gh(dir: &Path) -> std::path::PathBuf {
    let bin = dir.join("gh");
    let script = format!(
        r#"#!/bin/sh
D='{d}'
echo "GH_HOST=$GH_HOST GH_REPO=$GH_REPO $*" >> "$D/gh.log"
case "$1 $2" in
  "auth status") exit 0 ;;
  "pr view")
    if [ -f "$D/pr.json" ]; then cat "$D/pr.json"; exit 0; fi
    echo "no pull requests found for branch" >&2; exit 1 ;;
  "pr create")
    printf '%s' '{{"number":1,"url":"https://github.com/derektraini/loom/pull/1","state":"OPEN","isDraft":false,"reviewDecision":"REVIEW_REQUIRED"}}' > "$D/pr.json"
    echo "https://github.com/derektraini/loom/pull/1"; exit 0 ;;
esac
echo "unexpected: $*" >&2; exit 2
"#,
        d = dir.display()
    );
    std::fs::write(&bin, script).expect("write fake gh script");
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).expect("chmod fake gh script");
    bin
}

#[cfg(test)]
/// A thread ready for review in a repo whose origin fetches from `origin_url` (pushes go to a
/// local bare repo, so it works offline) and which also has a github.com `upstream`. Presses Open
/// PR and returns the gh log once the press ended.
fn open_pr_with_origin(tag: &str, origin_url: &str) -> String {
    let rules = json!([coord("one edit", "Started.", json!([start("Add file", "job add")])), quiet_reports(), thread_rule("job add", work_script("new.txt", "Added new.txt"))]);
    let ghdir = temp_dir(&format!("{tag}-gh"));
    let gh = fake_gh(&ghdir);
    let mut h = H::with_gh_bin(tag, rules, gh);
    let root = h.repo.parent().expect("test repo parent dir").to_path_buf();
    let bare = root.join("origin.git");
    git(&root, &["init", "-q", "--bare", bare.to_str().expect("UTF-8 bare repo path")]);

    h.send("make one edit");
    h.wait("ready", 30.0, |h| h.state("t-0001") == Some(ReadyForReview));
    // Add the remote URLs after worktree preparation so `prepare()` never tries to fetch the
    // real GitHub host over the network; Open PR still sees both remotes and pushes to `bare`.
    git(&h.repo, &["remote", "add", "origin", origin_url]);
    git(&h.repo, &["remote", "set-url", "--push", "origin", bare.to_str().expect("UTF-8 bare push path")]);
    git(&h.repo, &["remote", "add", "upstream", "https://github.com/someone/loom.git"]);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PullRequests(true) });
    h.wait("turned on", 5.0, |h| h.eff().pull_requests);
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    h.wait("the press ended", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.pr.is_some()) || h.toasts().iter().any(|t| t.contains("Pull request not opened")));
    assert!(git(&bare, &["branch", "--list"]).contains("t-0001"), "the push reached the (local) push URL; toasts: {:?}", h.toasts());
    std::fs::read_to_string(ghdir.join("gh.log")).unwrap_or_default()
}

#[cfg(test)]
fn assert_create_targets_origin(log: &str) {
    let create = log.lines().find(|l| l.contains("pr create")).unwrap_or_else(|| panic!("no pr create call:\n{log}"));
    let by_flag = create.contains("--repo github.com/derektraini/loom");
    let by_env = create.starts_with("GH_HOST=github.com ") && !create.contains("--repo github.com") && !create.contains("GH_REPO=github.com");
    assert!(by_flag || by_env, "pr create is not pinned to github.com/derektraini/loom:\n{log}");
    assert!(!log.contains("github.com/someone"), "gh was pointed at the upstream:\n{log}");
}

#[test]
fn open_pr_targets_the_origin_host() {
    let log = open_pr_with_origin("audit-pr-https", "https://github.com/derektraini/loom.git");
    assert_create_targets_origin(&log);
}

#[test]
fn open_pr_targets_the_origin_host_for_an_ssh_origin() {
    let log = open_pr_with_origin("audit-pr-ssh", "git@github.com:derektraini/loom.git");
    assert_create_targets_origin(&log);
}

#[test]
fn the_sign_in_check_asks_the_origin_host() {
    let log = open_pr_with_origin("audit-pr-auth", "https://github.com/derektraini/loom.git");
    assert!(log.lines().any(|l| l.contains("auth status") && l.contains("--hostname github.com")), "auth status is not scoped to the origin host:\n{log}");
}

#[test]
fn checkout_pr_refuses_wrong_host_or_wrong_repo_url() {
    let ghdir = temp_dir("audit-pr-checkout-gh");
    let gh = fake_gh(&ghdir);
    let mut h = H::with_gh_bin("audit-pr-checkout-host", json!([quiet_reports()]), gh);
    git(&h.repo, &["remote", "add", "origin", "https://github.com/derektraini/loom.git"]);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PullRequests(true) });
    h.wait("prs on", 5.0, |h| h.eff().pull_requests);

    // Cross-host URL (github.com vs github.com) is refused before calling gh.
    h.cmd(Command::Pr {
        slug: "demo".into(),
        op: PrOp::Checkout { repo: None, pr_ref: "https://github.com/someone/loom/pull/42".into(), prompt: None },
    });
    h.wait("cross-host refused", 10.0, |h| h.toasts().iter().any(|t| t.contains("does not match this repository's origin")));
    assert!(h.thread("t-0001").is_none());

    // Wrong-repo URL on the same host is also refused before calling gh.
    h.cmd(Command::Pr {
        slug: "demo".into(),
        op: PrOp::Checkout { repo: None, pr_ref: "https://github.com/other/repo/pull/42".into(), prompt: None },
    });
    h.wait("wrong-repo refused", 10.0, |h| h.toasts().iter().filter(|t| t.contains("does not match this repository's origin")).count() >= 2);
    assert!(h.thread("t-0001").is_none());
    let log = std::fs::read_to_string(ghdir.join("gh.log")).unwrap_or_default();
    assert!(log.is_empty(), "gh must never be invoked for mismatched host/repo URLs:\n{log}");
}
