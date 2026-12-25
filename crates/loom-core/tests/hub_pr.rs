//! L2 Open PR: opt-in only, a missing `gh` said plainly, push to a real (bare) origin through a
//! fake `gh`, the PR's state read back onto the thread, and a merge on GitHub noticed on refresh.
//! Each press reports its progress (pushing, opening, done or failed), and a second press while
//! one is in flight is ignored by the hub. Merge on a thread with an open PR merges it on GitHub
//! (refused for a draft, unpushed commits or open checks) and fast-forwards the local base.
//! With pull requests on, Merge on any other thread asks GitHub about the branch first: a PR
//! already merged there (read by Loom or not) is never merged again locally, the thread is merged
//! and the base fast-forwarded (or the thread says why not); an open PR Loom did not know is not
//! merged locally; a merged PR without the branch's newest commits does not mark it merged; and
//! when GitHub cannot be asked, nothing merges.

mod common;
use common::*;
use loom_core::hub::{Command, PrOp, ProjectEdit, UiEvent};
use loom_core::model::StateKind::*;
use loom_core::pr::{PrProgress, PrState};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

#[cfg(test)]
/// A fake `gh`: `auth status` succeeds; `pr view` waits while `$dir/hold_view` exists, fails with
/// `$dir/view_fail` as its error when that exists, else prints `$dir/pr.json` (or "no pull
/// requests found"); `pr create` waits while `$dir/hold` exists, then writes an open PR there and
/// prints its URL; `pr merge` fails with `$dir/merge_fail` as its error when that exists, else runs
/// `$dir/on_merge` (if any) and marks `pr.json` merged. Every call is logged.
fn fake_gh(dir: &Path) -> std::path::PathBuf {
    let bin = dir.join("gh");
    let script = format!(
        r#"#!/bin/sh
D='{d}'
echo "$*" >> "$D/gh.log"
case "$1 $2" in
  "auth status") exit 0 ;;
  "pr view")
    while [ -f "$D/hold_view" ]; do sleep 0.05; done
    if [ -f "$D/view_fail" ]; then cat "$D/view_fail" >&2; exit 1; fi
    if [ -s "$D/view_queue" ]; then
      head -n 1 "$D/view_queue"
      tail -n +2 "$D/view_queue" > "$D/view_queue.tmp" && mv "$D/view_queue.tmp" "$D/view_queue"
      exit 0
    fi
    if [ -f "$D/unknown_once" ]; then rm -f "$D/unknown_once"; printf '%s' '{{"number":1,"url":"https://github.com/o/r/pull/1","state":"OPEN","isDraft":false,"mergeable":"UNKNOWN"}}'; exit 0; fi
    if [ -f "$D/pr.json" ]; then cat "$D/pr.json"; exit 0; fi
    echo "no pull requests found for branch" >&2; exit 1 ;;
  "pr create")
    while [ -f "$D/hold" ]; do sleep 0.05; done
    IS_DRAFT=false
    case " $* " in *" --draft "*) IS_DRAFT=true ;; esac
    printf '%s' '{{"number":1,"url":"https://github.com/o/r/pull/1","state":"OPEN","isDraft":'$IS_DRAFT',"reviewDecision":"REVIEW_REQUIRED"}}' > "$D/pr.json"
    echo "https://github.com/o/r/pull/1"; exit 0 ;;
  "pr ready")
    sed 's/"isDraft":true/"isDraft":false/' "$D/pr.json" > "$D/pr.tmp" && mv "$D/pr.tmp" "$D/pr.json"; exit 0 ;;
  "pr merge")
    if [ -f "$D/merge_fail" ]; then cat "$D/merge_fail" >&2; exit 1; fi
    if [ -f "$D/on_merge" ]; then GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 sh "$D/on_merge" || exit 1; fi
    sed 's/"OPEN"/"MERGED"/' "$D/pr.json" > "$D/pr.tmp" && mv "$D/pr.tmp" "$D/pr.json"; exit 0 ;;
esac
echo "unexpected: $*" >&2; exit 2
"#,
        d = dir.display()
    );
    std::fs::write(&bin, script).expect("write fake gh script");
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).expect("chmod fake gh script");
    bin
}

/// The Open PR progress events for t-0001 sent since event `from`.
fn progress(h: &H, from: usize) -> Vec<PrProgress> {
    h.events[from..].iter().filter_map(|e| {
        if let UiEvent::PrProgress { tid, progress, .. } = e && tid == "t-0001" {
            Some(progress.clone())
        } else {
            None
        }
    }).collect()
}

#[test]
fn open_pr_is_opt_in_pushes_and_tracks_the_pr_state() {
    let rules = json!([coord("one edit", "Started.", json!([start("Add file", "job add")])), quiet_reports(), thread_rule("job add", work_script("new.txt", "Added new.txt"))]);
    let ghdir = temp_dir("openpr-gh");
    let gh_path = ghdir.join("gh");
    let mut h = H::with_gh_bin("openpr", rules, gh_path.clone());
    let root = h.repo.parent().unwrap().to_path_buf();
    let origin = root.join("origin.git");
    git(&root, &["init", "-q", "--bare", origin.to_str().unwrap()]);
    git(&h.repo, &["remote", "add", "origin", origin.to_str().unwrap()]);

    h.send("make one edit");
    h.wait("ready", 30.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let branch = h.thread("t-0001").unwrap().branch().unwrap().to_owned();
    let open = |h: &H| h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    assert!(!h.eff().pull_requests);
    let mark = h.events.len();
    open(&h);
    h.wait("refused while off", 5.0, |h| h.toasts().iter().any(|t| t.contains("Pull requests are off")));
    h.wait("refusal reaches the button", 5.0, |h| matches!(progress(h, mark).as_slice(), [PrProgress::Failed(why)] if why.contains("Pull requests are off")));
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PullRequests(true) });
    h.wait("turned on", 5.0, |h| h.eff().pull_requests);

    let mark = h.events.len();
    open(&h);
    h.wait("missing gh", 10.0, |h| h.toasts().iter().any(|t| t.contains("Pull request not opened") && t.contains("GitHub CLI")));
    h.wait("failure reaches the button", 5.0, |h| matches!(progress(h, mark).as_slice(), [PrProgress::Pushing, PrProgress::Failed(why)] if why.contains("GitHub CLI")));
    assert_eq!(git(&origin, &["branch", "--list"]), "");

    let _gh = fake_gh(&ghdir);
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Run the migration on staging".into() });
    h.wait("the safeguard", 5.0, |h| h.store.checks("demo", "t-0001").len() == 1);
    std::fs::write(ghdir.join("hold"), "").unwrap();
    let mark = h.events.len();
    open(&h);
    h.wait("opening step", 15.0, |h| progress(h, mark) == [PrProgress::Pushing, PrProgress::Opening]);
    open(&h);
    std::thread::sleep(std::time::Duration::from_millis(300));
    h.drain();
    assert_eq!(progress(&h, mark), [PrProgress::Pushing, PrProgress::Opening]);
    std::fs::remove_file(ghdir.join("hold")).unwrap();
    h.wait("pr opened", 15.0, |h| h.thread("t-0001").is_some_and(|t| t.pr.is_some()));
    h.wait("done reaches the button", 5.0, |h| progress(h, mark).len() == 3);
    let url = "https://github.com/o/r/pull/1".to_owned();
    assert_eq!(progress(&h, mark), [PrProgress::Pushing, PrProgress::Opening, PrProgress::Done { number: 1, url: url.clone(), opened: true }]);
    let pr = h.thread("t-0001").unwrap().pr.unwrap();
    assert_eq!((pr.number, pr.state, pr.review.as_deref()), (1, PrState::Draft, Some("Review required")));
    assert!(git(&origin, &["branch", "--list"]).contains(&branch));
    let log = std::fs::read_to_string(ghdir.join("gh.log")).unwrap();
    assert!(log.contains(&format!("pr create --head {branch} --base main --title Add file")) && log.contains("## Safeguards") && log.contains("- [ ] **Open** — Run the migration on staging"));
    h.wait("transcript says so", 5.0, |h| h.transcript("t-0001").iter().any(|i| i.text().contains("opened pull request #1")));
    assert_eq!(h.state("t-0001"), Some(ReadyForReview));

    h.cmd(Command::UpdateCheck { slug: "demo".into(), tid: "t-0001".into(), id: 1, patch: loom_core::checks::CheckPatch { done: Some(true), ..Default::default() } });
    h.wait("check done", 5.0, |h| h.store.checks("demo", "t-0001")[0].done());
    let mark = h.events.len();
    open(&h);
    h.wait("pushed again", 15.0, |h| h.transcript("t-0001").iter().any(|i| i.text().contains("Pushed to pull request #1")));
    h.wait("push outcome", 5.0, |h| progress(h, mark).len() == 2);
    assert_eq!(progress(&h, mark), [PrProgress::Pushing, PrProgress::Done { number: 1, url, opened: false }]);
    assert_eq!(std::fs::read_to_string(ghdir.join("gh.log")).unwrap().matches("pr create").count(), 1);

    // Merged on GitHub: opening Review re-reads it and the thread says so once, with the way to
    // catch up.
    std::fs::write(ghdir.join("pr.json"), r#"{"number":1,"url":"https://github.com/o/r/pull/1","state":"MERGED","isDraft":false,"reviewDecision":"APPROVED"}"#).unwrap();
    h.cmd(Command::LoadReview { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("merged state", 10.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Merged));
    h.wait("merged note", 5.0, |h| h.transcript("t-0001").iter().any(|i| i.text() == "Pull request #1 was merged on GitHub. Press Mark merged on Review to mark this thread merged and fast-forward your local main."));
    assert!(h.events.iter().any(|e| matches!(e, UiEvent::Review { .. })));
}

#[cfg(test)]
/// A project with pull requests on, a bare `origin`, a fake `gh`, and t-0001 ready for review.
fn ready_with_origin(tag: &str) -> (H, std::path::PathBuf, std::path::PathBuf) {
    let rules = json!([coord("one edit", "Started.", json!([start("Add file", "job add")])), quiet_reports(), thread_rule("job add", work_script("new.txt", "Added new.txt"))]);
    let ghdir = temp_dir(&format!("{tag}-gh"));
    let gh = fake_gh(&ghdir);
    let mut h = H::with_gh_bin(tag, rules, gh);
    let parent = h.repo.parent().expect("test repo parent dir");
    let origin = parent.join("origin.git");
    let origin_str = origin.to_str().expect("UTF-8 bare origin path");
    git(parent, &["init", "-q", "--bare", origin_str]);
    git(&h.repo, &["remote", "add", "origin", origin_str]);
    git(&h.repo, &["push", "-q", "origin", "main"]);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PullRequests(true) });
    h.wait("turned on", 5.0, |h| h.eff().pull_requests);
    h.send("make one edit");
    h.wait("ready", 30.0, |h| h.state("t-0001") == Some(ReadyForReview));
    (h, ghdir, origin)
}

fn merge(h: &H) {
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::GitHubPr });
}

fn merge_local(h: &H) {
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
}

fn gh_log(ghdir: &Path) -> String {
    std::fs::read_to_string(ghdir.join("gh.log")).unwrap_or_default()
}

#[test]
fn github_pr_merge_without_a_pull_request_never_falls_back_to_local() {
    let (mut h, ghdir, origin) = ready_with_origin("prmerge-no-fallback");
    let branch = h.thread("t-0001").unwrap().branch().unwrap().to_owned();
    let main_before = git(&h.repo, &["rev-parse", "main"]);
    let origin_main = git(&origin, &["rev-parse", "main"]);
    merge(&h);
    h.wait("refused cleanly", 15.0, |h| {
        h.toasts().iter().any(|t| t.contains("No open pull request was found on GitHub, so Loom did not merge locally"))
    });
    h.wait("back in review", 5.0, |h| h.state("t-0001") == Some(ReadyForReview));
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), main_before, "local main must stay untouched");
    assert!(!h.repo.join("new.txt").exists(), "must not silently merge locally");
    assert!(gh_log(&ghdir).contains(&format!("pr view {branch} --json")), "{}", gh_log(&ghdir));
    assert!(!gh_log(&ghdir).contains("pr merge"), "gh is not asked to merge");
    assert_eq!(git(&origin, &["rev-parse", "main"]), origin_main, "nothing pushed");
}

#[test]
fn explicit_local_merge_emits_base_ahead_and_push_base_handles_ff_and_nff() {
    let (mut h, _ghdir, origin) = ready_with_origin("prmerge-local-push");
    let origin_main_before = git(&origin, &["rev-parse", "main"]);
    let mark = h.events.len();
    merge_local(&h);
    h.wait("merged locally", 15.0, |h| h.state("t-0001") == Some(Resolved));
    assert!(h.repo.join("new.txt").exists(), "merged into local main");
    assert_eq!(git(&origin, &["rev-parse", "main"]), origin_main_before, "nothing pushed yet");
    h.wait("base ahead emitted", 5.0, |h| {
        h.events[mark..].iter().any(|e| matches!(e, UiEvent::BaseAhead { repos, .. } if repos.iter().any(|r| r.base == "main" && r.ahead > 0 && r.behind == 0)))
    });

    // Push main fast-forwards origin/main and clears BaseAhead.
    let mark2 = h.events.len();
    h.cmd(Command::PushBase { slug: "demo".into(), repo: None });
    h.wait("pushed", 10.0, |h| {
        h.events[mark2..].iter().any(|e| matches!(e, UiEvent::BasePushed { results, .. } if results.iter().any(|(_, o)| matches!(o, loom_core::git::PushBaseOutcome::Pushed { base, .. } if base == "main"))))
    });
    assert_eq!(git(&origin, &["rev-parse", "main"]), git(&h.repo, &["rev-parse", "main"]), "origin/main updated");
    h.wait("base ahead cleared", 5.0, |h| {
        h.events[mark2..].iter().any(|e| matches!(e, UiEvent::BaseAhead { repos, .. } if repos.is_empty()))
    });

    // Diverge origin/main and local main: PushBase must reject non-fast-forward without force-pushing.
    let other = h.repo.parent().unwrap().join("other-clone");
    git(h.repo.parent().unwrap(), &["clone", "-q", "-b", "main", origin.to_str().unwrap(), other.to_str().unwrap()]);
    std::fs::write(other.join("remote.txt"), "remote\n").unwrap();
    git(&other, &["add", "remote.txt"]);
    git(&other, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "remote commit"]);
    git(&other, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
    let origin_remote_head = git(&origin, &["rev-parse", "main"]);

    std::fs::write(h.repo.join("local_only.txt"), "local\n").unwrap();
    git(&h.repo, &["add", "local_only.txt"]);
    git(&h.repo, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "local commit"]);

    let mark3 = h.events.len();
    h.cmd(Command::PushBase { slug: "demo".into(), repo: None });
    h.wait("non-fast-forward rejected", 10.0, |h| {
        h.events[mark3..].iter().any(|e| matches!(e, UiEvent::BasePushed { results, .. } if results.iter().any(|(_, o)| matches!(o, loom_core::git::PushBaseOutcome::NonFastForward { base, .. } if base == "main"))))
    });
    assert_eq!(git(&origin, &["rev-parse", "main"]), origin_remote_head, "origin/main must never be force-pushed");
    assert!(h.toasts().iter().any(|t| t.contains("non-fast-forward") && t.contains("never force-pushes")), "recovery guidance toast expected: {:?}", h.toasts());

    // Unknown repo target still emits BasePushed(empty) so UI push_base_in_flight never sticks.
    let mark4 = h.events.len();
    h.cmd(Command::PushBase { slug: "demo".into(), repo: Some("no-such-repo".into()) });
    h.wait("empty base pushed emitted", 5.0, |h| {
        h.events[mark4..].iter().any(|e| matches!(e, UiEvent::BasePushed { results, .. } if results.is_empty()))
    });
}

#[test]
fn local_only_merge_with_pull_requests_on_still_checks_github_and_reconciles_merged_pr() {
    let (mut h, ghdir, origin) = ready_with_origin("prmerge-local-checks-gh");
    let t = h.thread("t-0001").unwrap();
    let (branch, wt) = (t.branch().unwrap().to_owned(), std::path::PathBuf::from(t.cwd));
    // PR was pushed and merged on GitHub outside Loom, so cached t.pr is None.
    git(&wt, &["push", "-q", "origin", &format!("{branch}:{branch}")]);
    let github_main = merge_on_github(&ghdir, &origin, &branch, 9);
    assert!(h.thread("t-0001").unwrap().pr.is_none());

    merge_local(&h);
    h.wait("reconciled without double-merge", 15.0, |h| h.state("t-0001") == Some(Resolved));
    assert!(gh_log(&ghdir).contains(&format!("pr view {branch} --json")), "{}", gh_log(&ghdir));
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), github_main, "local main fast-forwarded to GitHub's merge");
    assert!(!authors(&h).iter().any(|a| a == "Loom"), "must not make a duplicate local merge commit: {:?}", authors(&h));
}

#[test]
fn merge_with_an_open_pull_request_merges_it_on_github_and_fast_forwards_main() {
    let (mut h, ghdir, origin) = ready_with_origin("prmerge-remote");
    let t = h.thread("t-0001").unwrap();
    let (branch, wt) = (t.branch().unwrap().to_owned(), std::path::PathBuf::from(t.cwd));
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    h.wait("pr opened", 15.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Open));
    let main_before = git(&h.repo, &["rev-parse", "main"]);

    // A draft is refused, named, and gh is not asked to merge.
    std::fs::write(ghdir.join("pr.json"), r#"{"number":1,"url":"https://github.com/o/r/pull/1","state":"OPEN","isDraft":true}"#).unwrap();
    h.cmd(Command::LoadReview { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("draft read back", 10.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Draft));
    merge(&h);
    h.wait("draft refused", 5.0, |h| h.toasts().iter().any(|t| t == "Pull request #1 is still a draft. Mark it ready for review on GitHub, then merge."));
    std::fs::write(ghdir.join("pr.json"), r#"{"number":1,"url":"https://github.com/o/r/pull/1","state":"OPEN","isDraft":false}"#).unwrap();
    h.cmd(Command::LoadReview { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("open again", 10.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Open));

    // An unsettled safeguard holds it, as it holds the local merge.
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Run the migration on staging".into() });
    h.wait("the check", 5.0, |h| h.store.checks("demo", "t-0001").len() == 1);
    merge(&h);
    h.wait("check refusal", 5.0, |h| h.toasts().iter().any(|t| t == "Merge waits for 1 safeguard: \"Run the migration on staging\"."));
    h.cmd(Command::UpdateCheck { slug: "demo".into(), tid: "t-0001".into(), id: 1, patch: loom_core::checks::CheckPatch { done: Some(true), ..Default::default() } });
    h.wait("check done", 5.0, |h| h.store.checks("demo", "t-0001")[0].done());

    // A local commit the PR does not have: push first.
    std::fs::write(wt.join("more.txt"), "more\n").unwrap();
    git(&wt, &["add", "more.txt"]);
    git(&wt, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "more"]);
    merge(&h);
    h.wait("unpushed refusal", 5.0, |h| h.toasts().iter().any(|t| t == "The branch has 1 commit that pull request #1 does not have. Press Push to PR first."));
    assert!(!gh_log(&ghdir).contains("pr merge"), "nothing reached gh pr merge yet: {}", gh_log(&ghdir));
    assert_eq!(h.state("t-0001"), Some(ReadyForReview));
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    h.wait("pushed", 15.0, |h| h.transcript("t-0001").iter().any(|i| i.text().contains("Pushed to pull request #1")));

    // gh failing is said plainly, and the thread goes back to review with main untouched.
    std::fs::write(ghdir.join("merge_fail"), "GraphQL: Pull request is not mergeable: the base branch policy prohibits the merge.\n").unwrap();
    merge(&h);
    h.wait("failure toast", 15.0, |h| h.toasts().iter().any(|t| t == "Pull request not merged: gh pr merge failed: GraphQL: Pull request is not mergeable: the base branch policy prohibits the merge."));
    h.wait("back to review", 5.0, |h| h.state("t-0001") == Some(ReadyForReview));
    assert!(h.transcript("t-0001").iter().any(|i| i.text().starts_with("Merging the pull request failed:")));
    assert_eq!(h.thread("t-0001").unwrap().pr.unwrap().state, PrState::Open);
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), main_before);

    // It merges on GitHub (here: origin's main moves to the branch), the PR is recorded as
    // merged, the thread is merged, and the clean local main fast-forwards to origin's.
    std::fs::remove_file(ghdir.join("merge_fail")).unwrap();
    std::fs::write(ghdir.join("on_merge"), format!("git --git-dir='{}' update-ref refs/heads/main refs/heads/{branch}\n", origin.display())).unwrap();
    merge(&h);
    h.wait("merged", 15.0, |h| h.state("t-0001") == Some(Resolved));
    // Read from the saved thread file: the merged state is persisted.
    let pr = h.thread("t-0001").unwrap().pr.unwrap();
    assert_eq!((pr.number, pr.state), (1, PrState::Merged));
    assert!(gh_log(&ghdir).contains("pr merge https://github.com/o/r/pull/1 --merge"), "{}", gh_log(&ghdir));
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), git(&wt, &["rev-parse", "HEAD"]), "local main fast-forwarded to the merged branch");
    assert!(h.repo.join("more.txt").exists());
    h.wait("transcript", 5.0, |h| h.transcript("t-0001").iter().any(|i| i.text() == "Merged pull request #1 on GitHub and fast-forwarded your local main."));
}

#[test]
fn a_remote_merge_leaves_a_local_main_that_cannot_fast_forward_alone() {
    let (mut h, ghdir, origin) = ready_with_origin("prmerge-noff");
    let branch = h.thread("t-0001").unwrap().branch().unwrap().to_owned();
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    h.wait("pr opened", 15.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Open));
    // The local main has a commit of its own: it cannot fast-forward, and is never forced.
    std::fs::write(h.repo.join("local.txt"), "mine\n").unwrap();
    git(&h.repo, &["add", "local.txt"]);
    git(&h.repo, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "local only"]);
    let main_before = git(&h.repo, &["rev-parse", "main"]);
    std::fs::write(ghdir.join("on_merge"), format!("git --git-dir='{}' update-ref refs/heads/main refs/heads/{branch}\n", origin.display())).unwrap();
    merge(&h);
    h.wait("merged", 15.0, |h| h.state("t-0001") == Some(Resolved));
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), main_before, "local main untouched");
    let said = "Your local main could not fast-forward to origin/main (it has commits of its own). Loom did not update it.";
    h.wait("the note", 5.0, |h| h.transcript("t-0001").iter().any(|i| i.text() == format!("Merged pull request #1 on GitHub. {said}")));
    assert!(h.toasts().iter().any(|t| t == &format!("Merged pull request #1. {said}")));
}

#[cfg(test)]
/// GitHub merges pull request `number` of the pushed `branch`: origin's main gets a merge commit
/// (as `gh pr merge --merge` makes one, so it is not the commit a local `--no-ff` would make), the
/// head branch is deleted (as this repository does), and `pr view` answers MERGED with the merged
/// head. Returns origin's new main.
fn merge_on_github(ghdir: &Path, origin: &Path, branch: &str, number: u64) -> String {
    let head = git(origin, &["rev-parse", &format!("refs/heads/{branch}")]);
    let tree = git(origin, &["merge-tree", "--write-tree", "main", &head]);
    let merged = git(origin, &["-c", "user.name=GitHub", "-c", "user.email=noreply@github.invalid", "commit-tree", &tree, "-p", "main", "-p", &head, "-m", &format!("Merge pull request #{number}")]);
    git(origin, &["update-ref", "refs/heads/main", &merged]);
    git(origin, &["update-ref", "-d", &format!("refs/heads/{branch}")]);
    let pr = format!(r#"{{"number":{number},"url":"https://github.com/o/r/pull/{number}","state":"MERGED","isDraft":false,"reviewDecision":"APPROVED","headRefOid":"{head}"}}"#);
    std::fs::write(ghdir.join("pr.json"), pr).expect("write merged pr.json");
    merged
}

/// The commit authors on the local main, newest first.
fn authors(h: &H) -> Vec<String> {
    git(&h.repo, &["log", "--format=%an", "main"]).lines().map(str::to_owned).collect()
}

fn has_line(h: &H, line: &str) -> bool {
    h.transcript("t-0001").iter().any(|i| i.text() == line)
}

#[test]
fn merge_after_a_merge_on_github_makes_no_merge_commit_and_fast_forwards_main() {
    let (mut h, ghdir, origin) = ready_with_origin("prmerge-already");
    let t = h.thread("t-0001").unwrap();
    let (branch, wt) = (t.branch().unwrap().to_owned(), std::path::PathBuf::from(t.cwd));
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    h.wait("pr opened", 15.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Open));
    // Merged on GitHub from somewhere else (a terminal, the thread), and Review reads it back.
    let github_main = merge_on_github(&ghdir, &origin, &branch, 1);
    h.cmd(Command::LoadReview { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("merged read back", 10.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Merged));
    assert_eq!(h.state("t-0001"), Some(ReadyForReview), "a refresh alone does not merge the thread");

    // Merge now: nothing is merged a second time, here or on GitHub. The thread is merged, and
    // the clean local main fast-forwards to GitHub's merge.
    merge(&h);
    h.wait("merged", 15.0, |h| h.state("t-0001") == Some(Resolved));
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), github_main, "local main is GitHub's main");
    assert!(!authors(&h).iter().any(|a| a == "Loom"), "Loom made no commit: {:?}", authors(&h));
    assert!(!gh_log(&ghdir).contains("pr merge"), "{}", gh_log(&ghdir));
    let pr = h.thread("t-0001").unwrap().pr.unwrap();
    assert_eq!((pr.number, pr.state, pr.head), (1, PrState::Merged, Some(git(&wt, &["rev-parse", "HEAD"]))));
    h.wait("the outcome", 5.0, |h| has_line(h, "Pull request #1 was already merged on GitHub. Loom made no merge commit and fast-forwarded your local main."));
    assert!(!h.toasts().iter().any(|t| t.contains("already merged")), "a clean outcome needs no toast: {:?}", h.toasts());
}

#[test]
fn merge_finds_a_pull_request_merged_outside_loom() {
    let (mut h, ghdir, origin) = ready_with_origin("prmerge-outside");
    let t = h.thread("t-0001").unwrap();
    let (branch, wt) = (t.branch().unwrap().to_owned(), std::path::PathBuf::from(t.cwd));
    // The thread (or you, in a terminal) pushed the branch and opened its PR; GitHub merged it.
    // Loom never read it.
    git(&wt, &["push", "-q", "origin", &format!("{branch}:{branch}")]);
    let github_main = merge_on_github(&ghdir, &origin, &branch, 5);
    assert!(h.thread("t-0001").unwrap().pr.is_none());
    merge(&h);
    h.wait("merged", 15.0, |h| h.state("t-0001") == Some(Resolved));
    assert!(gh_log(&ghdir).contains(&format!("pr view {branch} --json")), "{}", gh_log(&ghdir));
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), github_main);
    assert!(!authors(&h).iter().any(|a| a == "Loom"), "{:?}", authors(&h));
    let pr = h.thread("t-0001").unwrap().pr.unwrap();
    assert_eq!((pr.number, pr.state), (5, PrState::Merged), "the PR is recorded on the thread");
    h.wait("the outcome", 5.0, |h| has_line(h, "Pull request #5 was already merged on GitHub. Loom made no merge commit and fast-forwarded your local main."));
}

#[test]
fn an_already_merged_pull_request_with_a_dirty_main_merges_the_thread_and_says_why_main_waits() {
    let (mut h, ghdir, origin) = ready_with_origin("prmerge-dirty");
    let t = h.thread("t-0001").unwrap();
    let (branch, wt) = (t.branch().unwrap().to_owned(), std::path::PathBuf::from(t.cwd));
    git(&wt, &["push", "-q", "origin", &format!("{branch}:{branch}")]);
    let github_main = merge_on_github(&ghdir, &origin, &branch, 1);
    // Your own edit in the main checkout: Loom never moves main under it.
    std::fs::write(h.repo.join("README.md"), "my edit\n").unwrap();
    let main_before = git(&h.repo, &["rev-parse", "main"]);
    merge(&h);
    h.wait("merged", 15.0, |h| h.state("t-0001") == Some(Resolved));
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), main_before, "local main untouched");
    assert_eq!(std::fs::read_to_string(h.repo.join("README.md")).unwrap(), "my edit\n");
    assert_eq!(git(&h.repo, &["rev-parse", "refs/remotes/origin/main"]), github_main, "origin/main is fetched, so a later fast-forward has it");
    assert!(!authors(&h).iter().any(|a| a == "Loom"));
    let why = "The repository has uncommitted changes. Loom did not update your local main.";
    h.wait("the outcome", 5.0, |h| has_line(h, &format!("Pull request #1 was already merged on GitHub. Loom made no merge commit. {why}")));
    assert!(h.toasts().iter().any(|t| t == &format!("Pull request #1 is already merged. {why}")), "{:?}", h.toasts());
}

#[test]
fn an_already_merged_pull_request_merges_the_thread_even_when_origin_cannot_be_fetched() {
    let (mut h, ghdir, origin) = ready_with_origin("prmerge-nofetch");
    let t = h.thread("t-0001").unwrap();
    let (branch, wt) = (t.branch().unwrap().to_owned(), std::path::PathBuf::from(t.cwd));
    git(&wt, &["push", "-q", "origin", &format!("{branch}:{branch}")]);
    merge_on_github(&ghdir, &origin, &branch, 1);
    // GitHub answers, but origin cannot be fetched: GitHub's head is the branch's tip, so the
    // thread is merged; local main stays as it was, and the thread says why.
    std::fs::rename(&origin, origin.with_extension("moved")).unwrap();
    let main_before = git(&h.repo, &["rev-parse", "main"]);
    merge(&h);
    h.wait("merged", 15.0, |h| h.state("t-0001") == Some(Resolved));
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), main_before);
    let lines: Vec<String> = h.transcript("t-0001").into_iter().map(|i| i.text().to_owned()).filter(|t| t.starts_with("Pull request #1 was already merged")).collect();
    assert!(matches!(lines.as_slice(), [l] if l.starts_with("Pull request #1 was already merged on GitHub. Loom made no merge commit. git fetch origin main failed: ")), "{lines:?}");
}

#[test]
fn an_open_pull_request_loom_did_not_know_is_not_merged_locally() {
    let (mut h, ghdir, _origin) = ready_with_origin("prmerge-unknown-open");
    std::fs::write(ghdir.join("pr.json"), r#"{"number":7,"url":"https://github.com/o/r/pull/7","state":"OPEN","isDraft":false,"reviewDecision":"REVIEW_REQUIRED"}"#).unwrap();
    let main_before = git(&h.repo, &["rev-parse", "main"]);
    merge(&h);
    let line = "Pull request #7 is open on GitHub, so Loom did not merge this branch locally. Press Merge PR #7 to merge it there.";
    h.wait("the refusal", 15.0, |h| has_line(h, line));
    h.wait("back to review", 5.0, |h| h.state("t-0001") == Some(ReadyForReview));
    assert!(h.toasts().iter().any(|t| t == line));
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), main_before, "nothing merged locally");
    assert!(!gh_log(&ghdir).contains("pr merge"));
    // Recorded, so the next press merges it on GitHub (Merge PR #7).
    let pr = h.thread("t-0001").unwrap().pr.unwrap();
    assert_eq!((pr.number, pr.state), (7, PrState::Open));
}

#[test]
fn a_merged_pull_request_without_the_branchs_newest_commits_does_not_merge_the_thread() {
    let (mut h, ghdir, origin) = ready_with_origin("prmerge-partial");
    let t = h.thread("t-0001").unwrap();
    let (branch, wt) = (t.branch().unwrap().to_owned(), std::path::PathBuf::from(t.cwd));
    git(&wt, &["push", "-q", "origin", &format!("{branch}:{branch}")]);
    merge_on_github(&ghdir, &origin, &branch, 1);
    // The thread went on after the merge: this commit is in no pull request.
    std::fs::write(wt.join("later.txt"), "later\n").unwrap();
    git(&wt, &["add", "later.txt"]);
    git(&wt, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "later"]);
    let main_before = git(&h.repo, &["rev-parse", "main"]);
    merge(&h);
    let line = "Pull request #1 was merged on GitHub without some of this branch's commits, so Loom did not merge. Ask the thread to open a new pull request for them.";
    h.wait("the refusal", 15.0, |h| has_line(h, line));
    h.wait("back to review", 5.0, |h| h.state("t-0001") == Some(ReadyForReview));
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), main_before, "nothing merged locally");
    assert!(!h.repo.join("later.txt").exists());
    assert!(!authors(&h).iter().any(|a| a == "Loom"));
}

#[test]
fn merge_merges_nothing_when_github_cannot_be_asked() {
    let (mut h, ghdir, _origin) = ready_with_origin("prmerge-gh-down");
    std::fs::write(ghdir.join("view_fail"), "HTTP 502: Bad Gateway (https://api.github.com/graphql)\n").unwrap();
    let main_before = git(&h.repo, &["rev-parse", "main"]);
    merge(&h);
    let said_why = "Merge not started: Loom could not check GitHub for a pull request of this branch: gh pr view failed: HTTP 502: Bad Gateway (https://api.github.com/graphql)";
    h.wait("the refusal", 15.0, |h| h.toasts().iter().any(|t| t == said_why));
    h.wait("back to review", 5.0, |h| h.state("t-0001") == Some(ReadyForReview));
    assert!(has_line(&h, said_why));
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), main_before, "no local merge without GitHub's answer");
}

#[test]
fn a_second_merge_press_while_github_is_asked_does_nothing() {
    let (mut h, ghdir, _origin) = ready_with_origin("prmerge-twice");
    // GitHub answers slowly: the first press waits on `gh pr view` with the thread merging.
    std::fs::write(ghdir.join("hold_view"), "").unwrap();
    merge(&h);
    h.wait("merging", 10.0, |h| h.state("t-0001") == Some(Landing));
    h.wait("asking GitHub", 10.0, |_| gh_log(&ghdir).contains("pr view"));
    merge(&h);
    // Commands run in order: once this Review arrives, the second press has been handled.
    let mark = h.events.len();
    h.cmd(Command::LoadReview { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("the second press handled", 5.0, |h| h.events[mark..].iter().any(|e| matches!(e, UiEvent::Review { .. })));
    std::fs::remove_file(ghdir.join("hold_view")).unwrap();
    h.wait("returned to review", 15.0, |h| h.state("t-0001") == Some(ReadyForReview));
    assert_eq!(gh_log(&ghdir).matches("pr view").count(), 1, "one press, one look: {}", gh_log(&ghdir));
    assert_eq!(git(&h.repo, &["log", "--format=%s", "main"]).lines().filter(|s| s.starts_with("Merge ")).count(), 0, "no silent local fallback");
}

#[test]
fn with_pull_requests_off_a_pull_request_read_as_merged_is_not_merged_again() {
    let (mut h, ghdir, _origin) = ready_with_origin("prmerge-off");
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    h.wait("pr opened", 15.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Open));
    std::fs::write(ghdir.join("pr.json"), r#"{"number":1,"url":"https://github.com/o/r/pull/1","state":"MERGED","isDraft":false}"#).unwrap();
    h.cmd(Command::LoadReview { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("merged read back", 10.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Merged));
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PullRequests(false) });
    h.wait("turned off", 5.0, |h| !h.eff().pull_requests);
    let main_before = git(&h.repo, &["rev-parse", "main"]);
    merge(&h);
    h.wait("the refusal", 5.0, |h| h.toasts().iter().any(|t| t == "Pull request #1 is already merged on GitHub. Turn on Pull requests in Settings to mark this thread merged."));
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), main_before, "no local merge");
    assert_eq!(h.state("t-0001"), Some(ReadyForReview));
}

#[test]
fn prepare_fetches_fresh_origin_base_and_falls_back_gracefully_when_offline() {
    let rules = json!([
        coord("second task", "Started second.", json!([start("Second", "job two")])),
        coord("first task", "Started first.", json!([start("First", "job one")])),
        quiet_reports(),
        thread_rule("job one", work_script("one.txt", "Done one")),
        thread_rule("job two", work_script("two.txt", "Done two")),
    ]);
    let mut h = H::new("prep-fetch", rules);
    let root = h.repo.parent().unwrap().to_path_buf();
    let origin = root.join("origin.git");
    let other = root.join("other");
    git(&root, &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
    git(&h.repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&h.repo, &["push", "-q", "-u", "origin", "main"]);
    let stale_local = git(&h.repo, &["rev-parse", "main"]);

    // Another clone advances origin/main while local main stays behind.
    git(&root, &["clone", "-q", origin.to_str().unwrap(), "other"]);
    std::fs::write(other.join("upstream.txt"), "from remote\n").unwrap();
    git(&other, &["add", "upstream.txt"]);
    git(&other, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "upstream"]);
    git(&other, &["push", "-q", "origin", "main"]);
    let fresh_remote = git(&other, &["rev-parse", "HEAD"]);
    assert_ne!(stale_local, fresh_remote);

    // Starting t-0001 fetches origin/main in prepare() and forks from the fresh remote OID.
    h.send("first task");
    h.wait("first ready", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let t1 = h.thread("t-0001").unwrap();
    assert_eq!(t1.base_oid(), Some(fresh_remote.as_str()), "worktree forked from fresh origin/main");
    assert!(std::path::Path::new(&t1.cwd).join("upstream.txt").exists(), "worktree contains the fetched remote commit");
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), stale_local, "prepare() never mutates local main");
    // Brief targets origin/main and no longer forbids fetching.
    let brief = std::fs::read_to_string(h.home.join("projects/demo/threads/t-0001/brief.md")).unwrap();
    assert!(brief.contains("origin/main") && brief.contains("REBASE_HEAD") && !brief.contains("never fetch"), "{brief}");

    // Offline fallback: break origin; prepare() falls back cleanly to local main with a calm note.
    std::fs::rename(&origin, origin.with_extension("gone")).unwrap();
    h.send("second task");
    h.wait("second ready", 20.0, |h| h.state("t-0002") == Some(ReadyForReview));
    let t2 = h.thread("t-0002").unwrap();
    assert_eq!(t2.base_oid(), Some(stale_local.as_str()), "offline fallback forks from local main");
    h.wait("offline note", 5.0, |h| h.transcript("t-0002").iter().any(|i| i.text().contains("Could not fetch origin/main")));
}

#[test]
fn sync_base_fast_forwards_clean_local_main_and_leaves_dirty_checkout_alone() {
    let (mut h, _ghdir, origin) = ready_with_origin("sync-base-cmd");
    let root = h.repo.parent().unwrap().to_path_buf();
    let other = root.join("other");
    git(&root, &["clone", "-q", origin.to_str().unwrap(), "other"]);
    git(&other, &["checkout", "-q", "main"]);
    std::fs::write(other.join("remote.txt"), "remote\n").unwrap();
    git(&other, &["add", "remote.txt"]);
    git(&other, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "remote"]);
    git(&other, &["push", "-q", "origin", "main"]);
    let remote_tip = git(&other, &["rev-parse", "HEAD"]);

    // Clean local main fast-forwards on SyncBase.
    let mark = h.events.len();
    h.cmd(Command::SyncBase { slug: "demo".into(), repo: None });
    h.wait("synced", 10.0, |h| h.events[mark..].iter().any(|e| matches!(e, UiEvent::BaseSynced { .. })));
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), remote_tip);
    assert!(h.toasts().iter().any(|t| t.contains("Fast-forwarded local main by 1 commit from origin/main.")));

    // Dirty tracked file: SyncBase fetches origin/main but refuses to touch local main.
    std::fs::write(other.join("remote2.txt"), "remote2\n").unwrap();
    git(&other, &["add", "remote2.txt"]);
    git(&other, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "remote2"]);
    git(&other, &["push", "-q", "origin", "main"]);
    let remote_tip2 = git(&other, &["rev-parse", "HEAD"]);
    std::fs::write(h.repo.join("README.md"), "uncommitted local edit\n").unwrap();

    let mark = h.events.len();
    h.cmd(Command::SyncBase { slug: "demo".into(), repo: Some("demo".into()) });
    h.wait("blocked sync", 10.0, |h| h.events[mark..].iter().any(|e| matches!(e, UiEvent::BaseSynced { .. })));
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), remote_tip, "dirty local main untouched");
    assert_eq!(git(&h.repo, &["rev-parse", "refs/remotes/origin/main"]), remote_tip2, "origin/main updated");
    assert!(h.toasts().iter().any(|t| t.contains("Could not fast-forward local main") && t.contains("uncommitted changes")));

    // Switch primary repo to another branch with a dirty edit: SyncBase fast-forwards local `main`
    // without touching the checked-out branch or its working tree.
    git(&h.repo, &["checkout", "--", "README.md"]);
    git(&h.repo, &["checkout", "-q", "-b", "docs/ste100-copy-sweep"]);
    std::fs::write(h.repo.join("README.md"), "branch edit\n").unwrap();
    let mark = h.events.len();
    h.cmd(Command::SyncBase { slug: "demo".into(), repo: Some("demo".into()) });
    h.wait("off-branch synced", 10.0, |h| h.events[mark..].iter().any(|e| matches!(e, UiEvent::BaseSynced { .. })));
    assert_eq!(git(&h.repo, &["rev-parse", "refs/heads/main"]), remote_tip2, "local main fast-forwarded while on another branch");
    assert_eq!(git(&h.repo, &["symbolic-ref", "--short", "HEAD"]), "docs/ste100-copy-sweep");
    assert_eq!(std::fs::read_to_string(h.repo.join("README.md")).unwrap(), "branch edit\n");
}

#[test]
fn remote_merge_fast_forwards_local_main_when_primary_repo_is_on_another_branch() {
    let (mut h, ghdir, origin) = ready_with_origin("prmerge-other-branch");
    let branch = h.thread("t-0001").unwrap().branch().unwrap().to_owned();
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    h.wait("pr opened", 15.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Open));

    // Check out a different branch in the primary repo with an uncommitted change.
    git(&h.repo, &["checkout", "-q", "-b", "docs/ste100-copy-sweep"]);
    std::fs::write(h.repo.join("README.md"), "in-progress work\n").unwrap();
    let other_head = git(&h.repo, &["rev-parse", "HEAD"]);
    std::fs::write(ghdir.join("on_merge"), format!("git --git-dir='{}' update-ref refs/heads/main refs/heads/{branch}\n", origin.display())).unwrap();

    merge(&h);
    h.wait("merged", 15.0, |h| h.state("t-0001") == Some(Resolved));
    let expected_main = git(&origin, &["rev-parse", "refs/heads/main"]);
    assert_eq!(git(&h.repo, &["rev-parse", "refs/heads/main"]), expected_main, "local main fast-forwarded");
    assert_eq!(git(&h.repo, &["symbolic-ref", "--short", "HEAD"]), "docs/ste100-copy-sweep", "checked-out branch untouched");
    assert_eq!(git(&h.repo, &["rev-parse", "HEAD"]), other_head, "checked-out HEAD untouched");
    assert_eq!(std::fs::read_to_string(h.repo.join("README.md")).unwrap(), "in-progress work\n", "working tree untouched");
    h.wait("the note", 5.0, |h| has_line(h, "Merged pull request #1 on GitHub and fast-forwarded your local main."));
}

#[test]
fn ask_rebase_fetches_origin_base_and_targets_origin_main() {
    let rules = json!([
        coord("one edit", "Started.", json!([start("Add file", "job add")])),
        quiet_reports(),
        thread_rule("Rebase your branch onto `origin/main`", json!([{"report": {"status": "done", "summary": "Rebased onto origin/main"}}])),
        thread_rule("job add", work_script("new.txt", "Added new.txt")),
    ]);
    let mut h = H::new("ask-rebase-fetch", rules);
    let root = h.repo.parent().unwrap().to_path_buf();
    let origin = root.join("origin.git");
    let other = root.join("other");
    git(&root, &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
    git(&h.repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&h.repo, &["push", "-q", "-u", "origin", "main"]);

    h.send("one edit");
    h.wait("ready", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));

    // Advance origin/main externally before pressing AskRebase.
    git(&root, &["clone", "-q", origin.to_str().unwrap(), "other"]);
    std::fs::write(other.join("upstream.txt"), "up\n").unwrap();
    git(&other, &["add", "upstream.txt"]);
    git(&other, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "up"]);
    git(&other, &["push", "-q", "origin", "main"]);
    let remote_tip = git(&other, &["rev-parse", "HEAD"]);

    h.cmd(Command::AskRebase { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("rebased reply", 20.0, |h| h.transcript("t-0001").iter().any(|i| i.text().contains("Rebased onto origin/main")));
    assert_eq!(git(&h.repo, &["rev-parse", "refs/remotes/origin/main"]), remote_tip, "AskRebase fetched origin/main first");
    assert!(h.transcript("t-0001").iter().any(|i| i.text().contains("origin/main") && i.text().contains("REBASE_HEAD")));
}

#[test]
fn push_to_pr_after_rebase_uses_pinned_lease_repins_base_oid_and_surfaces_stale_lease_error() {
    let (mut h, _ghdir, origin) = ready_with_origin("pr-lease-push");
    let t = h.thread("t-0001").unwrap();
    let (branch, wt, old_base_oid) = (t.branch().unwrap().to_owned(), std::path::PathBuf::from(&t.cwd), t.base_oid().unwrap().to_owned());

    // Open PR #1 with initial commit.
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    h.wait("pr opened", 15.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Open));
    let first_remote_oid = git(&origin, &["rev-parse", &format!("refs/heads/{branch}")]);

    // Advance origin/main externally and fetch it, then rebase the thread branch onto origin/main.
    let root = h.repo.parent().unwrap().to_path_buf();
    let other = root.join("other");
    git(&root, &["clone", "-q", origin.to_str().unwrap(), "other"]);
    git(&other, &["checkout", "-q", "main"]);
    std::fs::write(other.join("upstream.txt"), "up\n").unwrap();
    git(&other, &["add", "upstream.txt"]);
    git(&other, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "upstream"]);
    git(&other, &["push", "-q", "origin", "main"]);
    let new_origin_main = git(&other, &["rev-parse", "HEAD"]);
    git(&h.repo, &["fetch", "-q", "origin", "main"]);
    git(&wt, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "rebase", "-q", "origin/main"]);
    let rebased_head = git(&wt, &["rev-parse", "HEAD"]);
    assert_ne!(rebased_head, first_remote_oid);

    // Push to PR detects rewritten history, pushes with pinned --force-with-lease, and re-pins base_oid!
    let mark = h.events.len();
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    h.wait("lease push done", 15.0, |h| {
        progress(h, mark).iter().any(|p| matches!(p, PrProgress::Done { number: 1, opened: false, .. }))
    });
    assert_eq!(git(&origin, &["rev-parse", &format!("refs/heads/{branch}")]), rebased_head, "remote branch updated with lease");
    let updated = h.thread("t-0001").unwrap();
    assert_eq!(updated.base_oid(), Some(new_origin_main.as_str()), "workspace.base_oid re-pinned to merge-base(HEAD, origin/main)");
    assert_ne!(updated.base_oid(), Some(old_base_oid.as_str()));
    assert_eq!(updated.git.ahead, 1, "ahead counts only this branch's commit, not upstream main commits");
    h.wait("lease note", 5.0, |h| h.transcript("t-0001").iter().any(|i| i.text().contains("Pushed to pull request #1 (with lease)")));

    // Now someone else pushes a commit directly to the remote PR branch, AND the local branch amends.
    // The pinned lease MUST refuse to clobber their commit and surface the real git rejection (not "To ...").
    git(&other, &["fetch", "-q", "origin", &format!("{branch}:{branch}")]);
    git(&other, &["checkout", "-q", &branch]);
    std::fs::write(other.join("teammate.txt"), "teammate\n").unwrap();
    git(&other, &["add", "teammate.txt"]);
    git(&other, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "teammate"]);
    git(&other, &["push", "-q", "origin", &branch]);
    let teammate_tip = git(&origin, &["rev-parse", &format!("refs/heads/{branch}")]);

    std::fs::write(wt.join("new.txt"), "amended locally\n").unwrap();
    git(&wt, &["add", "new.txt"]);
    git(&wt, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "--amend", "-m", "amended"]);

    let mark = h.events.len();
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    h.wait("stale lease failure", 15.0, |h| {
        progress(h, mark).iter().any(|p| matches!(p, PrProgress::Failed(_)))
    });
    let err = progress(&h, mark).into_iter().find_map(|p| if let PrProgress::Failed(e) = p { Some(e) } else { None }).unwrap();
    assert!(!err.contains("failed: To "), "must surface real git rejection, not 'To <url>': {err}");
    assert!(err.contains("stale info") || err.contains("rejected"), "{err}");
    assert_eq!(git(&origin, &["rev-parse", &format!("refs/heads/{branch}")]), teammate_tip, "teammate commit was NOT clobbered");
}

#[test]
fn merge_remote_polls_unknown_mergeable_passes_match_head_commit_and_rejects_conflicting() {
    let (mut h, ghdir, origin) = ready_with_origin("pr-poll-merge");
    let t = h.thread("t-0001").unwrap();
    let (branch, wt) = (t.branch().unwrap().to_owned(), std::path::PathBuf::from(t.cwd));
    let head = git(&wt, &["rev-parse", "HEAD"]);

    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    h.wait("pr opened", 15.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Open));

    // 1. CONFLICTING PR is rejected immediately without calling `gh pr merge`.
    std::fs::write(
        ghdir.join("pr.json"),
        format!(r#"{{"number":1,"url":"https://github.com/o/r/pull/1","state":"OPEN","isDraft":false,"mergeable":"CONFLICTING","headRefOid":"{head}"}}"#),
    )
    .unwrap();
    merge(&h);
    h.wait("conflict refused", 10.0, |h| h.toasts().iter().any(|t| t.contains("has merge conflicts")));
    h.wait("back to review", 5.0, |h| h.state("t-0001") == Some(ReadyForReview));
    assert!(!gh_log(&ghdir).contains("pr merge"), "must not call gh pr merge when CONFLICTING: {}", gh_log(&ghdir));

    // 2. Two UNKNOWN responses followed by MERGEABLE: polls cleanly, then merges with --match-head-commit <head>.
    let unknown = format!(r#"{{"number":1,"url":"https://github.com/o/r/pull/1","state":"OPEN","isDraft":false,"mergeable":"UNKNOWN","headRefOid":"{head}"}}"#);
    let mergeable = format!(r#"{{"number":1,"url":"https://github.com/o/r/pull/1","state":"OPEN","isDraft":false,"mergeable":"MERGEABLE","headRefOid":"{head}"}}"#);
    std::fs::write(ghdir.join("view_queue"), format!("{unknown}\n{unknown}\n{mergeable}\n")).unwrap();
    std::fs::write(ghdir.join("pr.json"), &mergeable).unwrap();
    std::fs::write(ghdir.join("on_merge"), format!("git --git-dir='{}' update-ref refs/heads/main refs/heads/{branch}\n", origin.display())).unwrap();

    merge(&h);
    h.wait("merged after poll", 15.0, |h| h.state("t-0001") == Some(Resolved));
    let log = gh_log(&ghdir);
    assert!(log.contains(&format!("pr merge https://github.com/o/r/pull/1 --merge --match-head-commit {head}")), "missing --match-head-commit:\n{log}");
    assert!(h.events.iter().any(|e| matches!(e, UiEvent::ThreadNote { text, .. } if text.contains("Waiting for GitHub to check pull request #1"))), "expected waiting status note");
}

#[cfg(test)]
/// Configure a fake x509 signer on `repo` that logs every invocation and emits a valid PEM block.
fn enable_fake_signing(repo: &Path, dir: &Path) -> std::path::PathBuf {
    let log = dir.join("signer.log");
    let script = dir.join("fake-signer.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho sign >> '{}'\ncat >/dev/null\necho '[GNUPG:] SIG_CREATED D 1 8 00 1700000000 FAKE' >&2\necho '-----BEGIN SIGNED MESSAGE-----'\necho 'ZmFrZS1zaWduYXR1cmU='\necho '-----END SIGNED MESSAGE-----'\n",
            log.display()
        ),
    )
    .expect("write fake signer script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod fake signer script");
    for (k, v) in [("gpg.format", "x509"), ("gpg.x509.program", script.to_str().expect("UTF-8 fake signer path")), ("commit.gpgsign", "true")] {
        git(repo, &["config", k, v]);
    }
    log
}

#[test]
fn sign_at_land_signs_unsigned_commits_force_pushes_polls_mergeable_and_merges_pinned() {
    let (mut h, ghdir, origin) = ready_with_origin("sign-at-land-ok");
    let t = h.thread("t-0001").unwrap();
    let (branch, wt) = (t.branch().unwrap().to_owned(), std::path::PathBuf::from(t.cwd));

    // Add a second unsigned commit on the branch, then push and open the PR unsigned.
    std::fs::write(wt.join("second.txt"), "two\n").unwrap();
    git(&wt, &["add", "second.txt"]);
    git(&wt, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "second unsigned"]);
    let unsigned_head = git(&wt, &["rev-parse", "HEAD"]);
    let unsigned_tree = git(&wt, &["rev-parse", "HEAD^{tree}"]);
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    h.wait("pr opened", 15.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Open));
    assert_eq!(git(&origin, &["rev-parse", &format!("refs/heads/{branch}")]), unsigned_head);

    // Enable commit.gpgsign=true on the repo with a fake host signer, and make the first post-push
    // `gh pr view` answer mergeable=UNKNOWN before settling to MERGEABLE.
    let signer_log = enable_fake_signing(&h.repo, &ghdir);
    std::fs::write(ghdir.join("unknown_once"), "").unwrap();
    std::fs::write(ghdir.join("pr.json"), r#"{"number":1,"url":"https://github.com/o/r/pull/1","state":"OPEN","isDraft":false,"mergeable":"MERGEABLE"}"#).unwrap();
    std::fs::write(ghdir.join("on_merge"), format!("git --git-dir='{}' update-ref refs/heads/main refs/heads/{branch}\n", origin.display())).unwrap();

    let mark = h.events.len();
    merge(&h);
    h.wait("merged", 15.0, |h| h.state("t-0001") == Some(Resolved));

    let events = progress(&h, mark);
    assert_eq!(
        events,
        vec![PrProgress::Signing { count: 2 }, PrProgress::Pushing, PrProgress::CheckingMergeable, PrProgress::Merging, PrProgress::Idle],
        "expected full Sign-at-Land PrProgress sequence: {events:?}"
    );
    let signed_head = git(&wt, &["rev-parse", "HEAD"]);
    assert_ne!(signed_head, unsigned_head, "unsigned commits were rewritten with signatures");
    assert_eq!(git(&wt, &["rev-parse", "HEAD^{tree}"]), unsigned_tree, "tree is byte-for-byte identical");
    assert_eq!(git(&origin, &["rev-parse", &format!("refs/heads/{branch}")]), signed_head, "signed head force-pushed to origin");
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), signed_head, "local main fast-forwarded to signed head");
    assert!(git(&origin, &["cat-file", "-p", &signed_head]).contains("gpgsig "), "head commit carries gpgsig");
    assert!(git(&origin, &["cat-file", "-p", &format!("{signed_head}^1")]).contains("gpgsig "), "parent commit carries gpgsig");
    assert_eq!(std::fs::read_to_string(&signer_log).unwrap().lines().count(), 2, "signed exactly the 2 unsigned commits");
    let log = gh_log(&ghdir);
    assert!(log.contains(&format!("pr merge https://github.com/o/r/pull/1 --merge --match-head-commit {signed_head}")), "merge pinned to signed head: {log}");
    assert!(!ghdir.join("unknown_once").exists(), "mergeable poll consumed UNKNOWN and retried");
}

#[test]
fn sign_at_land_rolls_back_local_ref_when_lease_force_push_fails() {
    let (mut h, ghdir, origin) = ready_with_origin("sign-at-land-lease-fail");
    let t = h.thread("t-0001").unwrap();
    let (branch, wt) = (t.branch().unwrap().to_owned(), std::path::PathBuf::from(t.cwd));
    let unsigned_head = git(&wt, &["rev-parse", "HEAD"]);
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    h.wait("pr opened", 15.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Open));

    // Simulate someone else pushing a different commit to origin/<branch> so --force-with-lease fails.
    let tree = git(&origin, &["rev-parse", &format!("refs/heads/{branch}^{{tree}}")]);
    let foreign = git(&origin, &["-c", "user.name=Other", "-c", "user.email=o@example.invalid", "commit-tree", &tree, "-p", &unsigned_head, "-m", "remote push"]);
    git(&origin, &["update-ref", &format!("refs/heads/{branch}"), &foreign]);

    let _signer_log = enable_fake_signing(&h.repo, &ghdir);
    let mark = h.events.len();
    merge(&h);
    h.wait("push failed toast", 15.0, |h| h.toasts().iter().any(|t| t.contains("Force-push of signed commits failed")));
    h.wait("back to review", 5.0, |h| h.state("t-0001") == Some(ReadyForReview));
    assert_eq!(git(&wt, &["rev-parse", &format!("refs/heads/{branch}")]), unsigned_head, "local ref rolled back cleanly on lease failure");
    assert_eq!(progress(&h, mark), vec![PrProgress::Signing { count: 1 }, PrProgress::Pushing, PrProgress::Idle]);
    assert!(!gh_log(&ghdir).contains("pr merge"), "gh pr merge never ran after failed lease push");
}

#[test]
fn sign_at_land_reanchors_verified_safeguards_and_skips_resigning_on_retry() {
    let (mut h, ghdir, origin) = ready_with_origin("sign-at-land-reanchor");
    let t = h.thread("t-0001").unwrap();
    let (branch, wt) = (t.branch().unwrap().to_owned(), std::path::PathBuf::from(t.cwd));
    let unsigned_head = git(&wt, &["rev-parse", "HEAD"]);
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    h.wait("pr opened", 15.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Open));

    // Attach a Verified safeguard pinned to `unsigned_head`.
    let check = loom_core::checks::Check {
        id: 1,
        text: "Unit tests pass".into(),
        created: T0,
        origin: loom_core::checks::Origin::User,
        why: None,
        status: loom_core::checks::Status::Verified,
        evidence: Some(loom_core::checks::Evidence { text: "cargo test: ok".into(), turn: 1, head: Some(unsigned_head.clone()), seen: loom_core::checks::Seen::Ran, ..Default::default() }),
        source: None,
        updated: T0,
    };
    h.store.save_checks("demo", "t-0001", &[check]).unwrap();

    let signer_log = enable_fake_signing(&h.repo, &ghdir);
    std::fs::write(ghdir.join("merge_fail"), "GraphQL: Required status check is pending.\n").unwrap();
    merge(&h);
    h.wait("merge refused", 15.0, |h| h.toasts().iter().any(|t| t.contains("Required status check is pending")));
    h.wait("back to review", 5.0, |h| h.state("t-0001") == Some(ReadyForReview));

    let signed_head = git(&wt, &["rev-parse", "HEAD"]);
    assert_ne!(signed_head, unsigned_head);
    assert_eq!(std::fs::read_to_string(&signer_log).unwrap().lines().count(), 1);
    let checks = h.store.checks("demo", "t-0001");
    assert_eq!(checks[0].evidence.as_ref().and_then(|e| e.head.as_deref()), Some(signed_head.as_str()), "verified safeguard re-anchored to identical-tree signed head");
    assert!(loom_core::checks::unsettled(&checks, Some(&signed_head)).is_empty(), "safeguard does not go spuriously stale");

    // Retry Merge once CI passes: all commits are already signed, so signer is NOT invoked again!
    std::fs::remove_file(ghdir.join("merge_fail")).unwrap();
    std::fs::write(ghdir.join("on_merge"), format!("git --git-dir='{}' update-ref refs/heads/main refs/heads/{branch}\n", origin.display())).unwrap();
    let mark = h.events.len();
    merge(&h);
    h.wait("merged on retry", 15.0, |h| h.state("t-0001") == Some(Resolved));
    assert_eq!(std::fs::read_to_string(&signer_log).unwrap().lines().count(), 1, "idempotent: no second signing prompt");
    assert_eq!(progress(&h, mark), vec![PrProgress::Merging, PrProgress::Idle]);
}

#[test]
fn sign_at_land_fetches_origin_base_before_signing_so_upstream_commits_are_not_rewritten() {
    let (mut h, ghdir, origin) = ready_with_origin("sign-at-land-stale-origin");
    let t = h.thread("t-0001").unwrap();
    let (branch, wt) = (t.branch().unwrap().to_owned(), std::path::PathBuf::from(t.cwd));
    let m1 = git(&h.repo, &["rev-parse", "refs/remotes/origin/main"]);

    // Advance `origin`'s main with an unsigned upstream commit from another clone, leaving both
    // local `main` and `refs/remotes/origin/main` in `h.repo` stale at `m1`.
    let other = h.home.join("other-upstream");
    git(&h.home, &["clone", "-q", origin.to_str().unwrap(), other.to_str().unwrap()]);
    git(&other, &["checkout", "-q", "main"]);
    std::fs::write(other.join("upstream.txt"), "from upstream\n").unwrap();
    git(&other, &["add", "upstream.txt"]);
    git(&other, &["-c", "user.name=Up", "-c", "user.email=up@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "upstream unsigned"]);
    git(&other, &["push", "-q", "origin", "main"]);
    let m2 = git(&origin, &["rev-parse", "refs/heads/main"]);
    assert_ne!(m2, m1);

    // Rebase the thread branch onto `m2`, then reset `refs/remotes/origin/main` back to `m1`
    // so both `refs/remotes/origin/main` and local `refs/heads/main` are stale before Merge.
    git(&wt, &["fetch", "-q", "origin", "main"]);
    git(&wt, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "rebase", "-q", "FETCH_HEAD"]);
    git(&h.repo, &["update-ref", "refs/remotes/origin/main", &m1]);
    assert_eq!(git(&h.repo, &["rev-parse", "refs/remotes/origin/main"]), m1, "origin/main is still stale");
    assert_eq!(git(&h.repo, &["rev-parse", "refs/heads/main"]), m1, "local main is still stale");
    assert_eq!(git(&wt, &["rev-parse", "HEAD^1"]), m2, "branch sits directly on upstream m2");

    // Push & open PR unsigned, then enable signing and merge.
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    h.wait("pr opened", 15.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Open));

    let signer_log = enable_fake_signing(&h.repo, &ghdir);
    std::fs::write(ghdir.join("pr.json"), r#"{"number":1,"url":"https://github.com/o/r/pull/1","state":"OPEN","isDraft":false,"mergeable":"MERGEABLE"}"#).unwrap();
    std::fs::write(ghdir.join("on_merge"), format!("git --git-dir='{}' update-ref refs/heads/main refs/heads/{branch}\n", origin.display())).unwrap();

    let mark = h.events.len();
    merge(&h);
    h.wait("merged", 15.0, |h| h.state("t-0001") == Some(Resolved));

    let signed_head = git(&wt, &["rev-parse", "HEAD"]);
    assert_eq!(git(&wt, &["rev-parse", &format!("{signed_head}^1")]), m2, "upstream m2 was fetched before signing and NOT rewritten");
    assert_eq!(std::fs::read_to_string(&signer_log).unwrap().lines().count(), 1, "only the 1 branch commit was signed");
    assert_eq!(
        progress(&h, mark),
        vec![PrProgress::Signing { count: 1 }, PrProgress::Pushing, PrProgress::CheckingMergeable, PrProgress::Merging, PrProgress::Idle],
    );
}

#[test]
fn sign_at_land_normalizes_mismatched_worker_emails_so_strict_x509_signing_succeeds() {
    let (mut h, ghdir, origin) = ready_with_origin("sign-at-land-ident");
    let t = h.thread("t-0001").unwrap();
    let (branch, wt) = (t.branch().unwrap().to_owned(), std::path::PathBuf::from(t.cwd));

    // Configure the user's real signing identity on the repo.
    git(&h.repo, &["config", "user.name", "Alex Rivera"]);
    git(&h.repo, &["config", "user.email", "alex@example.com"]);

    // Add two bad-email commits: one guessed `$USER@example.com`, one `.local` fallback.
    let sys_user = std::env::var("USER").unwrap_or_else(|_| "devuser".into());
    std::fs::write(wt.join("guessed.txt"), "one\n").unwrap();
    git(&wt, &["add", "guessed.txt"]);
    git(&wt, &["-c", "user.name=Alex Rivera", "-c", &format!("user.email={sys_user}@example.com"), "-c", "commit.gpgsign=false", "commit", "-q", "-m", "guessed email commit"]);

    std::fs::write(wt.join("fallback.txt"), "two\n").unwrap();
    git(&wt, &["add", "fallback.txt"]);
    git(&wt, &["-c", "user.name=devuser", "-c", "user.email=devuser@dev-macbook.local", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "fallback email commit"]);

    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    h.wait("pr opened", 15.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Open));

    // Install a strict fake signer that rejects any signer other than Alex Rivera <alex@example.com>.
    let signer_log = ghdir.join("strict-signer.log");
    let script = ghdir.join("strict-signer.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprev=''\nsigner=''\nfor arg in \"$@\"; do\n  case \"$prev\" in\n    -u|-bsau|-sau) signer=\"$arg\"; prev='' ;;\n    *) case \"$arg\" in -u|-bsau|-sau) prev=\"$arg\" ;; esac ;;\n  esac\ndone\nprintf '%s\\n' \"$signer\" >> '{}'\nif [ \"$signer\" != \"Alex Rivera <alex@example.com>\" ]; then\n  echo \"Unable to find signing identity for signer $signer\" >&2\n  exit 1\nfi\ncat >/dev/null\necho '[GNUPG:] SIG_CREATED D 1 8 00 1700000000 FAKE' >&2\necho '-----BEGIN SIGNED MESSAGE-----'\necho 'ZmFrZS1zaWduYXR1cmU='\necho '-----END SIGNED MESSAGE-----'\n",
            signer_log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    for (k, v) in [("gpg.format", "x509"), ("gpg.x509.program", script.to_str().unwrap()), ("commit.gpgsign", "true")] {
        git(&h.repo, &["config", k, v]);
    }
    std::fs::write(ghdir.join("pr.json"), r#"{"number":1,"url":"https://github.com/o/r/pull/1","state":"OPEN","isDraft":false,"mergeable":"MERGEABLE"}"#).unwrap();
    std::fs::write(ghdir.join("on_merge"), format!("git --git-dir='{}' update-ref refs/heads/main refs/heads/{branch}\n", origin.display())).unwrap();

    merge(&h);
    h.wait("merged", 15.0, |h| h.state("t-0001") == Some(Resolved));

    let signed_head = git(&wt, &["rev-parse", "HEAD"]);
    let log = git(&origin, &["log", "-2", "--format=%an <%ae> | %cn <%ce> | %s", &signed_head]);
    assert!(log.contains("Alex Rivera <alex@example.com> | Alex Rivera <alex@example.com> | fallback email commit"), "{log}");
    assert!(log.contains("Alex Rivera <alex@example.com> | Alex Rivera <alex@example.com> | guessed email commit"), "{log}");
    assert!(git(&origin, &["cat-file", "-p", &signed_head]).contains("gpgsig "));
    let calls: Vec<String> = std::fs::read_to_string(&signer_log).unwrap().lines().map(str::to_owned).collect();
    assert_eq!(calls, vec!["Alex Rivera <alex@example.com>"; 3], "every commit signed with configured identity: {calls:?}");
}

#[test]
fn send_and_second_merge_are_refused_while_a_thread_is_landing() {
    let rules = json!([
        coord("two threads", "Started.", json!([start("First", "job one"), start("Ask", "job ask")])),
        quiet_reports(),
        thread_rule("job one", work_script("one.txt", "Done one")),
        thread_rule("job ask", json!([{"report": {"status": "needs_input", "summary": "Need answer", "question": "Proceed?"}}])),
        thread_rule("followup", json!([{"report": {"status": "done", "summary": "Followup"}}])),
    ]);
    let ghdir = temp_dir("landing-refuse-gh");
    let gh_path = fake_gh(&ghdir);
    let mut h = H::with_gh_bin("landing-refuse", rules, gh_path);
    let root = h.repo.parent().unwrap().to_path_buf();
    let origin = root.join("origin.git");
    git(&root, &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
    git(&h.repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&h.repo, &["push", "-q", "-u", "origin", "main"]);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::MaxParallelThreads(1) });
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PullRequests(true) });
    h.wait("settings saved", 5.0, |h| h.eff().max_parallel_threads == 1 && h.eff().pull_requests);

    // Start thread 1 and wait for ReadyForReview, then hold its merge in flight.
    h.cmd(Command::StartThread { slug: "demo".into(), title: "First".into(), prompt: "job one".into(), repo: Some("demo".into()) });
    h.wait("t-0001 ready", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    std::fs::write(ghdir.join("hold_view"), "").unwrap();
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("t-0001 landing", 10.0, |h| h.state("t-0001") == Some(Landing) && gh_log(&ghdir).contains("pr view"));

    // 1. Sending with a free worker slot must be refused (NoWorkDuringMerge).
    h.send_thread("t-0001", "followup free slot");
    h.wait("refused free-slot send", 5.0, |h| h.toasts().iter().any(|t| t.contains("being merged")));
    assert_eq!(h.state("t-0001"), Some(Landing));
    assert_eq!(h.thread("t-0001").unwrap().turns, 1);
    assert!(h.transcript("t-0001").iter().all(|i| !i.text().contains("followup free slot")));

    // 2. Fill the single worker slot with a second thread waiting on input, then try Send + Merge
    //    again: Send must NOT move Landing -> Queued, and Merge must NOT spawn a second merge job.
    h.cmd(Command::StartThread { slug: "demo".into(), title: "Ask".into(), prompt: "job ask".into(), repo: Some("demo".into()) });
    h.wait("t-0002 waiting", 20.0, |h| h.state("t-0002") == Some(WaitingOnYou));
    let before_toasts = h.toasts().len();
    h.send_thread("t-0001", "followup full cap");
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.cmd(Command::ResolveThread { slug: "demo".into(), tid: "t-0001".into() });
    h.cmd(Command::AskRebase { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("refusal toasts arrived", 5.0, |h| h.toasts().len() > before_toasts);
    let mark = h.events.len();
    h.cmd(Command::Refresh);
    h.wait("hub drained", 5.0, |h| h.events[mark..].iter().any(|e| matches!(e, UiEvent::Providers(_))));
    assert_eq!(h.state("t-0001"), Some(Landing));
    assert_eq!(h.thread("t-0001").unwrap().turns, 1);
    assert!(h.transcript("t-0001").iter().all(|i| !i.text().contains("followup full cap")));
    assert_eq!(gh_log(&ghdir).matches("pr view").count(), 1, "only one merge job ran: {}", gh_log(&ghdir));

    // Release the merge and confirm it finishes cleanly.
    std::fs::remove_file(ghdir.join("hold_view")).unwrap();
    h.wait("t-0001 merged", 15.0, |h| h.state("t-0001") == Some(Resolved));
    assert_eq!(git(&h.repo, &["log", "--format=%s", "main"]).lines().filter(|s| s.starts_with("Merge ")).count(), 1);
}

#[test]
fn merge_refuses_a_queued_thread_with_pending_outbox_messages() {
    let rules = json!([
        quiet_reports(),
        thread_rule("job one", work_script("one.txt", "Done one")),
        thread_rule("job ask", json!([{"report": {"status": "needs_input", "summary": "Need answer", "question": "Proceed?"}}])),
        thread_rule("followup queued", json!([{"report": {"status": "done", "summary": "Handled followup"}}])),
    ]);
    let mut h = H::new("merge-queued-outbox", rules);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::MaxParallelThreads(1) });
    h.wait("cap 1", 5.0, |h| h.eff().max_parallel_threads == 1);

    h.cmd(Command::StartThread { slug: "demo".into(), title: "First".into(), prompt: "job one".into(), repo: Some("demo".into()) });
    h.wait("t-0001 ready", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    h.cmd(Command::StartThread { slug: "demo".into(), title: "Ask".into(), prompt: "job ask".into(), repo: Some("demo".into()) });
    h.wait("t-0002 waiting", 20.0, |h| h.state("t-0002") == Some(WaitingOnYou));

    // Queue a pending follow-up on t-0001 behind CAP=1.
    h.send_thread("t-0001", "followup queued");
    h.wait("t-0001 queued", 10.0, |h| h.state("t-0001") == Some(Queued));
    let main_before = git(&h.repo, &["rev-parse", "main"]);

    // Merge must refuse while Active AND while Paused so the pending outbox message is never stranded.
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("refused while active", 5.0, |h| h.toasts().iter().any(|t| t.contains("pending message waiting to run")));
    assert_eq!(h.state("t-0001"), Some(Queued));
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), main_before);

    h.cmd(Command::Pause { slug: "demo".into() });
    h.wait("paused", 5.0, |h| h.project().status == loom_core::model::ProjectStatus::Paused);
    let before_toasts = h.toasts().len();
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("refused while paused", 5.0, |h| h.toasts().len() > before_toasts && h.toasts().last().is_some_and(|t| t.contains("pending message waiting to run")));
    assert_eq!(h.state("t-0001"), Some(Queued));
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), main_before);

    // Resume and free the slot: the pending outbox message runs, then Merge succeeds.
    h.cmd(Command::Resume { slug: "demo".into() });
    h.wait("active again", 5.0, |h| h.project().status == loom_core::model::ProjectStatus::Active);
    h.cmd(Command::StopThread { slug: "demo".into(), tid: "t-0002".into() });
    h.wait("t-0001 finished followup", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state.kind() == ReadyForReview));
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("t-0001 merged", 15.0, |h| h.state("t-0001") == Some(Resolved));
}

#[test]
fn same_repo_merges_serialize_and_clean_ready_thread_may_merge_while_paused() {
    let rules = json!([
        quiet_reports(),
        thread_rule("job one", work_script("one.txt", "Done one")),
        thread_rule("job two", work_script("two.txt", "Done two")),
    ]);
    let ghdir = temp_dir("same-repo-merge-gh");
    let gh_path = fake_gh(&ghdir);
    let mut h = H::with_gh_bin("same-repo-merge", rules, gh_path);
    let root = h.repo.parent().unwrap().to_path_buf();
    let origin = root.join("origin.git");
    git(&root, &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
    git(&h.repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&h.repo, &["push", "-q", "-u", "origin", "main"]);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PullRequests(true) });
    h.wait("prs on", 5.0, |h| h.eff().pull_requests);

    h.cmd(Command::StartThread { slug: "demo".into(), title: "First".into(), prompt: "job one".into(), repo: Some("demo".into()) });
    h.cmd(Command::StartThread { slug: "demo".into(), title: "Second".into(), prompt: "job two".into(), repo: Some("demo".into()) });
    h.wait("both ready", 25.0, |h| h.state("t-0001") == Some(ReadyForReview) && h.state("t-0002") == Some(ReadyForReview));

    // Hold t-0001's merge in flight; merging t-0002 against the same repository must be refused.
    std::fs::write(ghdir.join("hold_view"), "").unwrap();
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("t-0001 landing", 10.0, |h| h.state("t-0001") == Some(Landing) && gh_log(&ghdir).contains("pr view"));

    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0002".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("same-repo refusal", 5.0, |h| h.toasts().iter().any(|t| t.contains("Another merge is already running in demo")));
    assert_eq!(h.state("t-0002"), Some(ReadyForReview));
    assert_eq!(gh_log(&ghdir).matches("pr view").count(), 1, "t-0002 did not start a second merge job");

    // Release t-0001; once it completes, the repo lock is cleared.
    std::fs::remove_file(ghdir.join("hold_view")).unwrap();
    h.wait("t-0001 merged", 15.0, |h| h.state("t-0001") == Some(Resolved));

    // Pause the project: merging a clean ReadyForReview thread with no pending outbox is still
    // permitted (no worker spawned, no tokens spent).
    h.cmd(Command::Pause { slug: "demo".into() });
    h.wait("paused", 5.0, |h| h.project().status == loom_core::model::ProjectStatus::Paused);
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0002".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    h.wait("t-0002 merged while paused", 15.0, |h| h.state("t-0002") == Some(Resolved));
    assert!(h.repo.join("one.txt").exists() && h.repo.join("two.txt").exists());
}

#[cfg(test)]
fn setup_stateful_pr_view_gh(tag: &str, pr_num: u64) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
    let dir = temp_dir(tag);
    let state_file = dir.join("pr_view.json");
    let gh_path = dir.join("gh");
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> \"{d}/gh.log\"\ncase \"$1 $2\" in\n  \"auth status\") exit 0 ;;\n  \"pr view\")\n    if [ -f \"{sf}\" ]; then cat \"{sf}\"; exit 0; fi\n    echo \"no pull requests found\" >&2; exit 1 ;;\n  \"pr create\")\n    echo \"https://github.example.com/you/demo/pull/{pr_num}\"; exit 0 ;;\nesac\nexit 1\n",
        d = dir.display(), sf = state_file.display()
    );
    std::fs::write(&gh_path, script).expect("write gh");
    std::fs::set_permissions(&gh_path, std::fs::Permissions::from_mode(0o755)).expect("chmod gh");
    (dir, state_file, gh_path)
}

#[test]
fn draft_pr_stays_draft_until_safeguards_settle_and_propose_remote_gates_hard() {
    let rules = json!([
        coord("propose push", "Proposing push.", json!([{"type": "propose_remote", "op": "push", "thread": "t-0001", "reason": "Ready to push"}])),
        coord("propose land", "Proposing land.", json!([{"type": "propose_remote", "op": "land", "thread": "t-0001", "reason": "Ready to land"}])),
        quiet_reports(),
        thread_rule("job one", work_script("one.txt", "Done one")),
    ]);
    let ghdir = temp_dir("draft-remote-gh");
    let mut h = H::with_gh_bin("draft-remote", rules, fake_gh(&ghdir));
    let root = h.repo.parent().unwrap().to_path_buf();
    let origin = root.join("origin.git");
    git(&root, &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
    git(&h.repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&h.repo, &["push", "-q", "-u", "origin", "main"]);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PullRequests(true) });
    h.wait("prs on", 5.0, |h| h.eff().pull_requests);

    h.cmd(Command::StartThread { slug: "demo".into(), title: "First".into(), prompt: "job one".into(), repo: Some("demo".into()) });
    h.wait("ready", 25.0, |h| h.state("t-0001") == Some(ReadyForReview));
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Verify edge case".into() });
    h.wait("check added", 5.0, |h| !h.store.checks("demo", "t-0001").is_empty());
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    h.wait("draft pr opened", 15.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Draft));
    assert!(gh_log(&ghdir).contains("--draft"));

    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::MarkReady { tid: "t-0001".into() } });
    h.wait("mark ready refused", 5.0, |h| h.toasts().iter().any(|t| t.contains("Verify edge case")));
    assert_eq!(h.thread("t-0001").and_then(|t| t.pr).map(|p| p.state), Some(PrState::Draft));

    h.send("propose land");
    h.wait("land card posted", 15.0, |h| h.store.remote_ops("demo").iter().any(|o| o.op == loom_core::remote::RemoteOpKind::Land));
    let land_op = h.store.remote_ops("demo").into_iter().find(|o| o.op == loom_core::remote::RemoteOpKind::Land).unwrap();
    assert!(!land_op.can_approve() && land_op.blocker.as_deref().is_some_and(|b| b.contains("Verify edge case")) && !gh_log(&ghdir).contains("pr merge"));

    let cid = h.store.checks("demo", "t-0001")[0].id;
    h.cmd(Command::UpdateCheck { slug: "demo".into(), tid: "t-0001".into(), id: cid, patch: loom_core::checks::CheckPatch { done: Some(true), ..Default::default() } });
    h.wait("safeguard confirmed", 5.0, |h| h.store.checks("demo", "t-0001")[0].status == loom_core::checks::Status::Confirmed);
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::MarkReady { tid: "t-0001".into() } });
    h.wait("pr marked ready", 15.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Open));
    assert!(gh_log(&ghdir).contains("pr ready"));

    h.cmd(Command::RespondRemote { slug: "demo".into(), op_id: land_op.id.clone(), approve: false });
    h.wait("op dismissed", 5.0, |h| h.store.remote_ops("demo").iter().any(|o| o.id == land_op.id && o.status == loom_core::remote::RemoteOpStatus::Dismissed));

    let before_count = h.store.remote_ops("demo").len();
    h.cmd(Command::PreviewLand { slug: "demo".into(), tid: "t-0001".into() });
    h.cmd(Command::PreviewLand { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("both previews persisted", 15.0, |h| h.store.remote_ops("demo").len() >= before_count + 2);
    let ops = h.store.remote_ops("demo");
    assert_eq!(ops.iter().map(|o| o.id.as_str()).collect::<std::collections::HashSet<_>>().len(), ops.len());

    let t = h.thread("t-0001").unwrap();
    let (branch, wt) = (t.branch().unwrap().to_owned(), std::path::PathBuf::from(&t.cwd));
    std::fs::write(wt.join("two.txt"), "second commit\n").unwrap();
    git(&wt, &["add", "two.txt"]);
    git(&wt, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "second"]);
    let new_head = git(&wt, &["rev-parse", "HEAD"]);
    h.send("propose push");
    h.wait("push card posted", 15.0, |h| h.store.remote_ops("demo").iter().any(|o| o.op == loom_core::remote::RemoteOpKind::Push && o.status == loom_core::remote::RemoteOpStatus::Open));
    let push_op = h.store.remote_ops("demo").into_iter().rev().find(|o| o.op == loom_core::remote::RemoteOpKind::Push).unwrap();
    assert!(push_op.can_approve());
    h.cmd(Command::RespondRemote { slug: "demo".into(), op_id: push_op.id.clone(), approve: true });
    h.wait("push op completed", 15.0, |h| h.store.remote_ops("demo").iter().any(|o| o.id == push_op.id && o.status == loom_core::remote::RemoteOpStatus::Done));
    assert_eq!(git(&origin, &["rev-parse", &format!("refs/heads/{branch}")]), new_head);
}

#[test]
fn pr_attention_dedup_and_one_time_merged_worker_notice() {
    let (dir, state_file, gh_path) = setup_stateful_pr_view_gh("pr-attn-gh", 55);
    let rules = json!([
        quiet_reports(),
        thread_rule("job one", work_script("a.txt", "First commit")),
        thread_rule("follow up", json!({ "say": "Noted.", "report": { "status": "done", "summary": "Follow up done" } })),
        thread_rule("third turn", json!({ "say": "All clear.", "report": { "status": "done", "summary": "Third turn done" } })),
    ]);
    let mut h = H::with_gh_bin("pr-attn", rules, gh_path);
    let root = h.repo.parent().unwrap().to_path_buf();
    let origin = root.join("origin.git");
    git(&root, &["init", "-q", "--bare", origin.to_str().unwrap()]);
    git(&h.repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PullRequests(true) });
    h.wait("prs on", 5.0, |h| h.eff().pull_requests);
    h.cmd(Command::StartThread { slug: "demo".into(), title: "Attn".into(), prompt: "job one".into(), repo: Some("demo".into()) });
    h.wait("ready", 25.0, |h| h.state("t-0001") == Some(ReadyForReview));

    let head = h.thread("t-0001").unwrap().git.head.clone().unwrap();
    let pr_json = |state: &str, review: &str, failing: &str| format!(r#"{{"number":55,"url":"https://github.example.com/you/demo/pull/55","state":"{state}","isDraft":false,"reviewDecision":"{review}","headRefOid":"{head}","mergeable":"MERGEABLE","baseRefName":"main","statusCheckRollup":[{failing}]}}"#);

    std::fs::write(&state_file, pr_json("OPEN", "REVIEW_REQUIRED", "")).unwrap();
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    h.wait("pr opened", 15.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some());

    std::fs::write(&state_file, pr_json("OPEN", "CHANGES_REQUESTED", r#"{"name":"clippy","status":"COMPLETED","conclusion":"FAILURE"}"#)).unwrap();
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Refresh { tid: "t-0001".into() } });
    h.wait("attention noted", 15.0, |h| h.transcript("t-0001").iter().any(|i| i.text().contains("CI failing: clippy") && i.text().contains("Changes requested")));

    let views_before = gh_log(&dir).matches("pr view").count();
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Refresh { tid: "t-0001".into() } });
    h.wait("second refresh ran", 15.0, |_| gh_log(&dir).matches("pr view").count() > views_before);
    std::thread::sleep(std::time::Duration::from_millis(150));
    assert_eq!(h.transcript("t-0001").iter().filter(|i| i.text().contains("PR #55 needs attention")).count(), 1);

    std::fs::write(&state_file, pr_json("MERGED", "APPROVED", "")).unwrap();
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Refresh { tid: "t-0001".into() } });
    h.wait("merged noted", 15.0, |h| h.transcript("t-0001").iter().any(|i| i.text().contains("Pull request #55 was merged on GitHub")));
    assert!(h.thread("t-0001").unwrap().pr_notices.pending_worker_notice.as_deref().is_some_and(|n| n.contains("#55")));

    let views_before2 = gh_log(&dir).matches("pr view").count();
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Refresh { tid: "t-0001".into() } });
    h.wait("merged refresh 2 ran", 15.0, |_| gh_log(&dir).matches("pr view").count() > views_before2);
    std::thread::sleep(std::time::Duration::from_millis(150));
    assert_eq!(h.transcript("t-0001").iter().filter(|i| i.text().contains("Pull request #55 was merged on GitHub")).count(), 1);

    h.send_thread("t-0001", "follow up");
    h.wait("follow up done", 25.0, |h| h.thread("t-0001").is_some_and(|t| t.turns >= 2 && t.pr_notices.pending_worker_notice.is_none()));
    assert!(h.thread_sent("t-0001").last().is_some_and(|p| p.contains("<pr_notice>") && p.contains("Pull request #55 is already merged on GitHub")));
    assert!(h.store.load_thread("demo", "t-0001").unwrap().pr_notices.pending_worker_notice.is_none());

    h.send_thread("t-0001", "third turn");
    h.wait("third turn done", 25.0, |h| h.thread("t-0001").is_some_and(|t| t.turns >= 3));
    assert!(h.thread_sent("t-0001").last().is_some_and(|p| !p.contains("<pr_notice>")));
}

#[test]
fn merged_pr_with_autopilot_active_still_delivers_one_time_coordinator_notice() {
    let (_dir, state_file, gh_path) = setup_stateful_pr_view_gh("pr-ap-merged-gh", 88);
    let rules = json!([quiet_reports(), thread_rule("job ap", work_script("ap.txt", "Committed"))]);
    let mut h = H::with_gh_bin("pr-ap-merged", rules, gh_path);
    let root = h.repo.parent().unwrap().to_path_buf();
    let origin = root.join("origin.git");
    git(&root, &["init", "-q", "--bare", origin.to_str().unwrap()]);
    git(&h.repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PullRequests(true) });
    h.wait("prs on", 5.0, |h| h.eff().pull_requests);
    h.cmd(Command::StartThread { slug: "demo".into(), title: "ApMerged".into(), prompt: "job ap".into(), repo: Some("demo".into()) });
    h.wait("ready", 25.0, |h| h.state("t-0001") == Some(ReadyForReview));

    let head = h.thread("t-0001").unwrap().git.head.clone().unwrap();
    let pr_json = |state: &str| format!(r#"{{"number":88,"url":"https://github.example.com/you/demo/pull/88","state":"{state}","isDraft":false,"reviewDecision":"APPROVED","headRefOid":"{head}","mergeable":"MERGEABLE","baseRefName":"main","statusCheckRollup":[]}}"#);
    std::fs::write(&state_file, pr_json("OPEN")).unwrap();
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    h.wait("pr opened", 15.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some());
    h.cmd(Command::SetThreadAutopilot { slug: "demo".into(), tid: "t-0001".into(), autopilot: Some(true) });
    h.wait("autopilot on", 5.0, |h| h.thread("t-0001").is_some_and(|t| t.autopilot == Some(true)));

    std::fs::write(&state_file, pr_json("MERGED")).unwrap();
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Refresh { tid: "t-0001".into() } });
    let is_merged_notice = |p: &String| p.contains("PR #88 was merged on GitHub") || p.contains("Pull request #88 is already merged on GitHub");
    h.wait("coordinator got merged notice", 20.0, |h| h.coordinator_prompts().iter().any(is_merged_notice));
    std::thread::sleep(std::time::Duration::from_millis(200));
    h.drain();
    assert_eq!(h.coordinator_prompts().iter().filter(|p| is_merged_notice(p)).count(), 1);
}

#[test]
fn new_ci_failure_with_autopilot_active_while_advisor_pending_notifies_coordinator() {
    let (_dir, state_file, gh_path) = setup_stateful_pr_view_gh("pr-ap-ci-gh", 91);
    let rules = json!([quiet_reports(), thread_rule("job ci", work_script("ci.txt", "Committed"))]);
    let mut h = H::with_gh_bin("pr-ap-ci", rules, gh_path);
    let root = h.repo.parent().unwrap().to_path_buf();
    let origin = root.join("origin.git");
    git(&root, &["init", "-q", "--bare", origin.to_str().unwrap()]);
    git(&h.repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PullRequests(true) });
    h.wait("prs on", 5.0, |h| h.eff().pull_requests);
    h.cmd(Command::StartThread { slug: "demo".into(), title: "ApCi".into(), prompt: "job ci".into(), repo: Some("demo".into()) });
    h.wait("ready", 25.0, |h| h.state("t-0001") == Some(ReadyForReview));

    let head = h.thread("t-0001").unwrap().git.head.clone().unwrap();
    let pr_json = |failing: &str| format!(r#"{{"number":91,"url":"https://github.example.com/you/demo/pull/91","state":"OPEN","isDraft":false,"reviewDecision":"REVIEW_REQUIRED","headRefOid":"{head}","mergeable":"MERGEABLE","baseRefName":"main","statusCheckRollup":[{failing}]}}"#);
    std::fs::write(&state_file, pr_json("")).unwrap();
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    h.wait("pr opened", 15.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some());
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Check edge case".into() });
    h.wait("check added", 5.0, |h| !h.store.checks("demo", "t-0001").is_empty());
    h.cmd(Command::SetThreadAutopilot { slug: "demo".into(), tid: "t-0001".into(), autopilot: Some(true) });
    h.wait("autopilot active", 5.0, |h| h.thread("t-0001").is_some_and(|t| t.autopilot == Some(true)));

    std::fs::write(&state_file, pr_json(r#"{"name":"lint","status":"COMPLETED","conclusion":"FAILURE"}"#)).unwrap();
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Refresh { tid: "t-0001".into() } });
    h.wait("coordinator got ci attention notice", 20.0, |h| h.coordinator_prompts().iter().any(|p| p.contains("PR #91 needs attention") && p.contains("CI failing: lint")));
}

#[test]
fn sign_and_push_pr_gates_safeguards_signs_opens_ready_pr_and_merge_skips_resigning() {
    let (mut h, ghdir, origin) = ready_with_origin("sign-and-push-pr-two-step");
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PrLandingMode(loom_core::model::PrLandingMode::SignAndPushPr) });
    h.wait("two-step mode on", 5.0, |h| h.eff().pr_landing_mode == loom_core::model::PrLandingMode::SignAndPushPr);

    let t = h.thread("t-0001").unwrap();
    let (branch, wt) = (t.branch().unwrap().to_owned(), std::path::PathBuf::from(t.cwd));
    let unsigned_head = git(&wt, &["rev-parse", "HEAD"]);
    let unsigned_tree = git(&wt, &["rev-parse", "HEAD^{tree}"]);
    let signer_log = enable_fake_signing(&h.repo, &ghdir);

    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Run full gate".into() });
    h.wait("safeguard added", 5.0, |h| !h.store.checks("demo", "t-0001").is_empty());
    let mark = h.events.len();
    h.cmd(Command::SignAndPushPr { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("sign-push refused", 5.0, |h| progress(h, mark).iter().any(|p| matches!(p, PrProgress::Failed(m) if m.contains("Run full gate"))));
    assert!(h.thread("t-0001").and_then(|t| t.pr).is_none() && !signer_log.exists());

    let check = loom_core::checks::Check {
        id: 1, text: "Run full gate".into(), created: T0, origin: loom_core::checks::Origin::User, why: None,
        status: loom_core::checks::Status::Verified,
        evidence: Some(loom_core::checks::Evidence { text: "gate ok".into(), turn: 1, head: Some(unsigned_head.clone()), seen: loom_core::checks::Seen::Ran, ..Default::default() }),
        source: None, updated: T0,
    };
    h.store.save_checks("demo", "t-0001", &[check]).unwrap();
    std::fs::write(ghdir.join("on_merge"), format!("git --git-dir='{}' update-ref refs/heads/main refs/heads/{branch}\n", origin.display())).unwrap();

    let mark2 = h.events.len();
    h.cmd(Command::SignAndPushPr { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("pr opened ready", 15.0, |h| {
        h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Open)
            && progress(h, mark2).iter().any(|p| matches!(p, PrProgress::Done { number: 1, opened: true, .. }))
    });
    assert_eq!((h.state("t-0001"), h.thread("t-0001").unwrap().git.landed), (Some(ReadyForReview), false));
    let signed_head = git(&wt, &["rev-parse", "HEAD"]);
    assert_ne!(signed_head, unsigned_head);
    assert_eq!((git(&wt, &["rev-parse", "HEAD^{tree}"]), git(&origin, &["rev-parse", &format!("refs/heads/{branch}")])), (unsigned_tree, signed_head.clone()));
    assert!(git(&origin, &["cat-file", "-p", &signed_head]).contains("gpgsig "));
    let log_after_push = gh_log(&ghdir);
    assert!(log_after_push.contains("pr create") && !log_after_push.contains("--draft") && !log_after_push.contains("pr merge"));
    assert_eq!(h.store.checks("demo", "t-0001")[0].evidence.as_ref().and_then(|e| e.head.as_deref()), Some(signed_head.as_str()));
    let sign_count_after_push = std::fs::read_to_string(&signer_log).unwrap().lines().count();
    assert_eq!(sign_count_after_push, 1);

    std::fs::write(ghdir.join("pr.json"), format!(r#"{{"number":1,"url":"https://github.com/o/r/pull/1","state":"OPEN","isDraft":false,"mergeable":"MERGEABLE","headRefOid":"{signed_head}"}}"#)).unwrap();
    let mark3 = h.events.len();
    merge(&h);
    h.wait("merged", 15.0, |h| h.state("t-0001") == Some(Resolved));
    assert_eq!(std::fs::read_to_string(&signer_log).unwrap().lines().count(), sign_count_after_push);
    assert!(!progress(&h, mark3).iter().any(|p| matches!(p, PrProgress::Signing { .. })));
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), signed_head);
}

#[test]
fn sign_and_push_pr_promotes_draft_pr_and_leaves_thread_open() {
    let (mut h, ghdir, origin) = ready_with_origin("sign-push-draft-promote");
    h.cmd(Command::UpdateProject {
        slug: "demo".into(),
        edit: ProjectEdit::PrLandingMode(loom_core::model::PrLandingMode::SignAndPushPr),
    });
    h.wait("two-step mode on", 5.0, |h| {
        h.eff().pr_landing_mode == loom_core::model::PrLandingMode::SignAndPushPr
    });

    let t = h.thread("t-0001").unwrap();
    let (branch, wt) = (t.branch().unwrap().to_owned(), std::path::PathBuf::from(t.cwd));

    // Create a Draft PR first (simulating Auto-pilot Stage 6 Draft-only or manual Draft push).
    h.cmd(Command::AddCheck { slug: "demo".into(), tid: "t-0001".into(), text: "Check edge case".into() });
    h.wait("check added", 5.0, |h| !h.store.checks("demo", "t-0001").is_empty());
    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    h.wait("draft pr opened", 15.0, |h| h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Draft));

    // Confirm safeguard, enable signing, and run SignAndPushPr -> signs, lease-pushes, and calls gh pr ready.
    h.cmd(Command::UpdateCheck {
        slug: "demo".into(),
        tid: "t-0001".into(),
        id: 1,
        patch: loom_core::checks::CheckPatch { done: Some(true), ..Default::default() },
    });
    h.wait("safeguard confirmed", 5.0, |h| h.store.checks("demo", "t-0001")[0].status == loom_core::checks::Status::Confirmed);
    let signer_log = enable_fake_signing(&h.repo, &ghdir);
    let mark = h.events.len();
    h.cmd(Command::SignAndPushPr { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("draft promoted to open", 15.0, |h| {
        h.thread("t-0001").and_then(|t| t.pr).is_some_and(|p| p.state == PrState::Open)
            && progress(h, mark).iter().any(|p| matches!(p, PrProgress::Done { number: 1, .. }))
    });
    assert_eq!(h.state("t-0001"), Some(ReadyForReview));
    let signed_head = git(&wt, &["rev-parse", "HEAD"]);
    assert_eq!(git(&origin, &["rev-parse", &format!("refs/heads/{branch}")]), signed_head);
    assert_eq!(std::fs::read_to_string(&signer_log).unwrap().lines().count(), 1);
    let log = gh_log(&ghdir);
    assert!(log.contains("pr ready"), "SignAndPushPr must call gh pr ready on Draft PR: {log}");
    assert!(!log.contains("pr merge"), "must not merge: {log}");
}

#[test]
fn coordinator_push_remote_op_in_sign_and_push_pr_mode_signs_and_opens_ready_pr() {
    let rules = json!([
        coord("open PR", "Ready to sign and push.", json!([{"type": "propose_remote", "op": "push", "thread": "t-0001", "reason": "Safeguards clear; ready for review"}])),
        quiet_reports(),
        thread_rule("job one", work_script("one.txt", "Done one")),
    ]);
    let ghdir = temp_dir("coord-sign-push-gh");
    let gh_path = fake_gh(&ghdir);
    let mut h = H::with_gh_bin("coord-sign-push-op", rules, gh_path);
    let root = h.repo.parent().unwrap().to_path_buf();
    let origin = root.join("origin.git");
    git(&root, &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
    git(&h.repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&h.repo, &["push", "-q", "-u", "origin", "main"]);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PullRequests(true) });
    h.cmd(Command::UpdateProject {
        slug: "demo".into(),
        edit: ProjectEdit::PrLandingMode(loom_core::model::PrLandingMode::SignAndPushPr),
    });
    h.wait("two-step mode on", 5.0, |h| {
        h.eff().pull_requests && h.eff().pr_landing_mode == loom_core::model::PrLandingMode::SignAndPushPr
    });

    h.cmd(Command::StartThread { slug: "demo".into(), title: "Job one".into(), prompt: "job one".into(), repo: Some("demo".into()) });
    h.wait("ready", 15.0, |h| h.state("t-0001") == Some(ReadyForReview));

    let t = h.thread("t-0001").unwrap();
    let (branch, wt) = (t.branch().unwrap().to_owned(), std::path::PathBuf::from(t.cwd));
    let signer_log = enable_fake_signing(&h.repo, &ghdir);

    // Ask Coordinator to emit propose_remote(op: "push") for t-0001.
    h.send("open PR");
    h.wait("remote op preview posted", 15.0, |h| {
        h.store.remote_ops("demo").iter().any(|o| o.op == loom_core::remote::RemoteOpKind::Push && o.sign_and_ready && o.can_approve())
    });

    let op_id = h.store.remote_ops("demo").into_iter().find(|o| o.op == loom_core::remote::RemoteOpKind::Push).unwrap().id;
    h.cmd(Command::RespondRemote { slug: "demo".into(), op_id: op_id.clone(), approve: true });
    h.wait("remote op done", 15.0, |h| {
        h.store.remote_ops("demo").iter().any(|o| o.id == op_id && o.status == loom_core::remote::RemoteOpStatus::Done)
    });

    assert_eq!(h.state("t-0001"), Some(ReadyForReview), "approved push op must keep thread open");
    assert_eq!(h.thread("t-0001").and_then(|t| t.pr).map(|p| p.state), Some(PrState::Open));
    let signed_head = git(&wt, &["rev-parse", "HEAD"]);
    assert_eq!(git(&origin, &["rev-parse", &format!("refs/heads/{branch}")]), signed_head);
    assert_eq!(std::fs::read_to_string(&signer_log).unwrap().lines().count(), 1);
    assert!(!gh_log(&ghdir).contains("pr merge"));
}

#[cfg(test)]
fn seed_stacked_checkout_prs(root: &std::path::Path, origin: &std::path::Path, ghdir: &std::path::Path) {
    let scratch = root.join("scratch");
    git(root, &["clone", "-q", origin.to_str().expect("origin"), scratch.to_str().expect("scratch")]);
    let push_layer = |branch: &str, file: &str, body: &str, msg: &str, num: u64, title: &str, base: &str| {
        git(&scratch, &["checkout", "-q", "-b", branch]);
        std::fs::write(scratch.join(file), body).expect("write layer");
        git(&scratch, &["add", "-A"]);
        git(&scratch, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", msg]);
        let head = git(&scratch, &["rev-parse", "HEAD"]);
        git(&scratch, &["push", "-q", "origin", &format!("HEAD:refs/pull/{num}/head")]);
        std::fs::write(
            ghdir.join(format!("pr-{num}.json")),
            serde_json::to_string(&json!({
                "number": num, "title": title, "url": format!("https://github.com/derektraini/loom/pull/{num}"),
                "state": "OPEN", "isDraft": false, "headRefName": branch, "baseRefName": base, "headRefOid": head,
                "reviewDecision": "APPROVED", "mergeable": "MERGEABLE"
            })).expect("json"),
        ).expect("write pr json");
    };
    push_layer("feat/layer-1", "layer1.txt", "one\n", "layer 1", 42, "Auth schema layer 1", "main");
    push_layer("feat/layer-2", "layer2.txt", "two\n", "layer 2", 43, "Token issuer layer 2", "feat/layer-1");
}

#[test]
fn checkout_pr_fetches_ref_deduplicates_auto_stacks_and_guards_foreign_push_and_sign_at_land() {
    let ghdir = temp_dir("pr-checkout-gh");
    let gh = ghdir.join("gh");
    let script = format!(
        "#!/bin/sh\nD='{d}'\necho \"$*\" >> \"$D/gh.log\"\ncase \"$1 $2\" in\n  \"auth status\") exit 0 ;;\n  \"pr view\")\n    num=\"$3\"\n    if [ -f \"$D/pr-$num.json\" ]; then cat \"$D/pr-$num.json\"; exit 0; fi\n    echo \"no pull requests found\" >&2; exit 1 ;;\nesac\necho \"unexpected: $*\" >&2; exit 2\n",
        d = ghdir.display()
    );
    std::fs::write(&gh, script).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut h = H::with_gh_bin("pr-checkout-stack", json!([quiet_reports()]), gh);
    let root = h.repo.parent().unwrap().to_path_buf();
    let origin = root.join("origin.git");
    git(&root, &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
    git(&h.repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&h.repo, &["push", "-q", "-u", "origin", "main"]);
    seed_stacked_checkout_prs(&root, &origin, &ghdir);

    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::PullRequests(true) });
    h.wait("prs enabled", 5.0, |h| h.eff().pull_requests);

    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Checkout { repo: None, pr_ref: "#42".into(), prompt: None } });
    h.wait("pr 42 checked out", 15.0, |h| h.thread("t-0001").is_some_and(|t| t.prepared));
    let t1 = h.thread("t-0001").unwrap();
    assert_eq!((t1.origin.clone(), t1.branch(), t1.pr.as_ref().map(|p| p.number), t1.pr.as_ref().and_then(|p| p.head_ref.as_deref())), (loom_core::model::ThreadOrigin::PullRequest, Some("loom/demo/t-0001-pr-42"), Some(42), Some("feat/layer-1")));
    assert!(std::path::Path::new(&t1.cwd).join("layer1.txt").is_file());
    h.wait("start checkpoint created", 5.0, |h| std::fs::read_to_string(h.store.thread_dir("demo", "t-0001").join("checkpoints.jsonl")).is_ok_and(|s| s.contains("Start of the thread")));

    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Checkout { repo: None, pr_ref: "42".into(), prompt: None } });
    h.wait("dedup toast", 5.0, |h| h.toasts().iter().any(|t| t.contains("already open")));
    assert!(h.thread("t-0002").is_none());

    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Open { tid: "t-0001".into() } });
    h.wait("fork guard toast", 5.0, |h| h.toasts().iter().any(|t| t.contains("tracks branch `feat/layer-1`")));

    h.cmd(Command::Pr { slug: "demo".into(), op: PrOp::Checkout { repo: None, pr_ref: "#43".into(), prompt: None } });
    h.wait("pr 43 checked out", 15.0, |h| h.thread("t-0002").is_some_and(|t| t.prepared));
    h.wait("pr 43 stacked on pr 42", 5.0, |h| h.thread("t-0002").unwrap().after.iter().any(|l| l.on == "t-0001" && l.source == loom_core::model::LinkSource::Base));

    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0002".into(), target: loom_core::hub::MergeTarget::GitHubPr });
    h.wait("held merge refused", 5.0, |h| h.toasts().iter().any(|t| t.contains("Not merged: land Auth schema layer 1 first")));
}
