//! The opt-in "Open PR" path: push a thread's branch to `origin` and open (or find) its pull
//! request with the GitHub CLI, then read the PR's state back.
//!
//! This is the one place Loom pushes, and only when the project turned pull requests on and the
//! user pressed the button. The local merge on Review stays the default. Everything here runs off
//! the hub thread; failures come back as plain sentences the UI can show as they are.
//!
//! `gh` is found like the agent CLIs (`LOOM_GH_BIN`, `PATH`, the login shell's `PATH`, common
//! prefixes), because a Finder-launched app has a minimal `PATH`.

use crate::git;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Override for the `gh` binary (tests point it at a fake).
pub const GH_BIN_ENV: &str = "LOOM_GH_BIN";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrState {
    Open,
    Draft,
    Merged,
    Closed,
}

/// A thread's pull request as last read from GitHub.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PullRequest {
    pub number: u64,
    pub url: String,
    pub state: PrState,
    /// GitHub's review decision in words ("Approved", "Changes requested", "Review required").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<String>,
    /// Unix seconds this was last read from GitHub.
    #[serde(default)]
    pub checked: i64,
}

impl PullRequest {
    /// Short text for a pill: "PR #12 open", "PR #12 merged".
    pub fn label(&self) -> String {
        let s = match self.state {
            PrState::Open => "open",
            PrState::Draft => "draft",
            PrState::Merged => "merged",
            PrState::Closed => "closed",
        };
        format!("PR #{} {s}", self.number)
    }

    /// The label plus the review decision while the PR is still open.
    pub fn summary(&self) -> String {
        match (&self.review, self.state) {
            (Some(r), PrState::Open | PrState::Draft) => format!("{} · {r}", self.label()),
            _ => self.label(),
        }
    }

    pub fn is_live(&self) -> bool {
        matches!(self.state, PrState::Open | PrState::Draft)
    }
}

/// What `gh pr view --json number,url,state,isDraft,reviewDecision` prints.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ViewJson {
    number: u64,
    url: String,
    state: String,
    #[serde(default)]
    is_draft: bool,
    #[serde(default)]
    review_decision: Option<String>,
}

const VIEW_FIELDS: &str = "number,url,state,isDraft,reviewDecision";

pub fn parse_view(json: &str, now: i64) -> Result<PullRequest> {
    let v: ViewJson = serde_json::from_str(json.trim()).context("gh printed something that is not a pull request")?;
    let state = match v.state.to_ascii_uppercase().as_str() {
        "MERGED" => PrState::Merged,
        "CLOSED" => PrState::Closed,
        _ if v.is_draft => PrState::Draft,
        _ => PrState::Open,
    };
    let review = match v.review_decision.as_deref().unwrap_or("").to_ascii_uppercase().as_str() {
        "APPROVED" => Some("Approved".to_owned()),
        "CHANGES_REQUESTED" => Some("Changes requested".to_owned()),
        "REVIEW_REQUIRED" => Some("Review required".to_owned()),
        _ => None,
    };
    Ok(PullRequest { number: v.number, url: v.url, state, review, checked: now })
}

/// Locate `gh`, or say plainly that it is missing.
pub fn find_gh() -> Result<PathBuf> {
    match loom_engine::resolve::resolve_bin("gh", GH_BIN_ENV, None) {
        Some(r) if r.path.is_file() => Ok(r.path),
        Some(r) => bail!("The GitHub CLI was not found at {} ({}).", r.path.display(), r.source),
        None => bail!("The GitHub CLI (gh) is not installed. Install it (brew install gh), run gh auth login, then try again."),
    }
}

fn gh(bin: &Path, cwd: &Path, args: &[&str]) -> Result<git::Out> {
    let mut cmd = Command::new(bin);
    cmd.current_dir(cwd)
        .args(args)
        .env("PATH", loom_engine::resolve::child_path_env())
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .env("GIT_TERMINAL_PROMPT", "0");
    let out = loom_engine::proc::output_locked(&mut cmd).with_context(|| format!("run gh {}", args.join(" ")))?;
    Ok(git::Out { ok: out.status.success(), stdout: String::from_utf8_lossy(&out.stdout).into_owned(), stderr: String::from_utf8_lossy(&out.stderr).into_owned() })
}

/// `gh` is installed and signed in, or the sentence that says what to do.
pub fn check_gh() -> Result<PathBuf> {
    let bin = find_gh()?;
    let o = gh(&bin, Path::new("/"), &["auth", "status"])?;
    if !o.ok {
        bail!("The GitHub CLI is not signed in. Run gh auth login in a terminal, then try again.");
    }
    Ok(bin)
}

/// The PR for `branch`, if GitHub has one (any state). `None` when there is none.
fn view(bin: &Path, cwd: &Path, target: &str, now: i64) -> Result<Option<PullRequest>> {
    let o = gh(bin, cwd, &["pr", "view", target, "--json", VIEW_FIELDS])?;
    if !o.ok {
        let err = o.stderr.to_ascii_lowercase();
        if err.contains("no pull requests found") || err.contains("could not find") {
            return Ok(None);
        }
        bail!("gh pr view failed: {}", first_line(&o.stderr));
    }
    parse_view(&o.stdout, now).map(Some)
}

/// What Open PR needs about the thread.
pub struct OpenSpec<'a> {
    pub worktree: &'a Path,
    pub branch: &'a str,
    pub base: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    pub now: i64,
}

/// Push the branch to `origin` (setting its upstream) and return its open PR, creating one when
/// it has none. Pressing it again after more commits pushes them to the same PR.
pub fn push_and_open(spec: &OpenSpec) -> Result<PullRequest> {
    let bin = check_gh()?;
    let remote = git::git(spec.worktree, &["remote", "get-url", "origin"])?;
    if !remote.ok || remote.stdout.trim().is_empty() {
        bail!("The repository has no `origin` remote to push to.");
    }
    // Hooks stay off here like every other git call Loom makes (see `git::git`).
    let push = git::git(spec.worktree, &["push", "--set-upstream", "origin", &format!("refs/heads/{0}:refs/heads/{0}", spec.branch)])?;
    if !push.ok {
        bail!("git push to origin failed: {}", first_line(&push.stderr));
    }
    if let Some(pr) = view(&bin, spec.worktree, spec.branch, spec.now)? {
        if pr.is_live() {
            return Ok(pr);
        }
    }
    let o = gh(&bin, spec.worktree, &["pr", "create", "--head", spec.branch, "--base", spec.base, "--title", spec.title, "--body", spec.body])?;
    if !o.ok {
        bail!("gh pr create failed: {}", first_line(&o.stderr));
    }
    // `gh pr create` prints the new PR's URL last; read its state back by that URL.
    let url = o.stdout.lines().rev().map(str::trim).find(|l| l.starts_with("http")).map(str::to_owned);
    let target = url.as_deref().unwrap_or(spec.branch);
    view(&bin, spec.worktree, target, spec.now)?.context("The pull request was created but gh could not read it back.")
}

/// Re-read a known PR's state.
pub fn status(worktree: &Path, url: &str, now: i64) -> Result<PullRequest> {
    let bin = find_gh()?;
    // A worktree archived or removed since: gh only needs some directory for a full URL.
    let cwd = if worktree.is_dir() { worktree } else { Path::new("/") };
    view(&bin, cwd, url, now)?.context("GitHub no longer has this pull request.")
}

fn first_line(s: &str) -> String {
    let line = s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("no details");
    crate::model::clip(line, 240)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_states_and_review_decisions() {
        let pr = parse_view(r#"{"number":7,"url":"https://github.com/o/r/pull/7","state":"OPEN","isDraft":false,"reviewDecision":"CHANGES_REQUESTED"}"#, 5).unwrap();
        assert_eq!((pr.number, pr.state, pr.review.as_deref(), pr.checked), (7, PrState::Open, Some("Changes requested"), 5));
        assert_eq!(pr.summary(), "PR #7 open · Changes requested");
        let d = parse_view(r#"{"number":8,"url":"u","state":"OPEN","isDraft":true,"reviewDecision":""}"#, 0).unwrap();
        assert_eq!((d.state, d.review), (PrState::Draft, None));
        let m = parse_view(r#"{"number":9,"url":"u","state":"MERGED","isDraft":false,"reviewDecision":"APPROVED"}"#, 0).unwrap();
        assert_eq!(m.state, PrState::Merged);
        assert_eq!(m.summary(), "PR #9 merged");
        assert!(!m.is_live());
        assert!(parse_view("not json", 0).is_err());
    }
}
