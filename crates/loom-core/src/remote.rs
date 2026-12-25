//! Gated remote Git/GitHub operations (`push`, `merge_pr`, `land`, `sync_base`) proposed by the
//! Coordinator or opened via the in-place Land preview.
//!
//! Every operation follows one flow: **preview** (read-only + bounded fetch) → **confirmation**
//! (card in the Coordinator conversation or recessed preview well under Ready to land) → **approve**
//! (Hub re-verifies every pinned OID and hard Safeguards gate) → **execute** off the hub thread.
//!
//! Invariants:
//! - Explicit leases only (`--force-with-lease=refs/heads/<branch>:<oid>`), never bare `--force`
//!   or `+refspec`, and never on base/protected branches.
//! - Non-interactive git/gh env (`GIT_EDITOR=true`, `GIT_TERMINAL_PROMPT=0`, `BatchMode=yes`) with
//!   a bounded process-group timeout so hangs never stall Loom.
//! - Hard safeguard gating on `merge_pr` and `land` with zero bypass.

use crate::git;
use crate::pr::{self, Mergeable, PrState, PullRequest};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Default timeout for remote git operations (push/fetch).
pub const DEFAULT_REMOTE_TIMEOUT: Duration = Duration::from_secs(120);

/// Which gated remote operation a [`RemoteOpRecord`] represents.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteOpKind {
    Push,
    MergePr,
    Land,
    SyncBase,
}

impl RemoteOpKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "push" => Some(Self::Push),
            "merge_pr" => Some(Self::MergePr),
            "land" => Some(Self::Land),
            "sync_base" => Some(Self::SyncBase),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Push => "push",
            Self::MergePr => "merge_pr",
            Self::Land => "land",
            Self::SyncBase => "sync_base",
        }
    }

}

/// Lifecycle state of a persisted [`RemoteOpRecord`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteOpStatus {
    Open,
    Running,
    Done,
    Dismissed,
    Stale,
    Failed,
    Uncertain,
    Replaced,
}

impl RemoteOpStatus {
    pub fn is_open(self) -> bool {
        matches!(self, Self::Open)
    }
}

/// Relationship between local `refs/heads/<branch>` and `refs/remotes/origin/<branch>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PushRelation {
    New,
    UpToDate,
    FastForward,
    Rewrite,
}

/// Explicit remote-ref pin for `--force-with-lease`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "oid", rename_all = "snake_case")]
pub enum Lease {
    Absent,
    Oid(String),
}

/// One commit summary shown in the preview.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitLine {
    pub oid: String,
    pub subject: String,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// Snapshot of a thread's PR captured at preview time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrPreview {
    pub number: u64,
    pub url: String,
    pub state: PrState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mergeable: Option<Mergeable>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_oid: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failing_checks: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_checks: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub passed_checks: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unresolved_threads: usize,
}

impl PrPreview {
    pub fn ci_total(&self) -> usize {
        self.passed_checks + self.pending_checks.len() + self.failing_checks.len()
    }

    pub fn is_ready_to_merge(&self) -> bool {
        self.state == PrState::Open
            && !matches!(self.mergeable, Some(Mergeable::Conflicting | Mergeable::Unknown))
            && self.failing_checks.is_empty()
            && self.pending_checks.is_empty()
            && self.unresolved_threads == 0
            && !matches!(self.review.as_deref(), Some("Changes requested" | "Review required"))
    }
}

impl From<&PullRequest> for PrPreview {
    fn from(pr: &PullRequest) -> Self {
        Self {
            number: pr.number,
            url: pr.url.clone(),
            state: pr.state,
            review: pr.review.clone(),
            mergeable: pr.mergeable,
            head_oid: pr.head.clone(),
            failing_checks: pr.failing_checks.clone(),
            pending_checks: pr.pending_checks.clone(),
            passed_checks: pr.passed_checks,
            unresolved_threads: pr.unresolved_threads,
        }
    }
}

/// Snapshot of local `<base>` vs `origin/<base>` captured at preview time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncPreview {
    pub local_oid: String,
    pub remote_oid: String,
    pub to_pull: usize,
    pub local_only: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker: Option<String>,
}

/// Persisted record of a gated remote operation (`remote_ops.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteOpRecord {
    pub id: String,
    pub op: RemoteOpKind,
    pub status: RemoteOpStatus,
    pub repo: String,
    #[serde(default)]
    pub remote_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub base: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// True when proposed by the Coordinator (`propose_remote`).
    #[serde(default)]
    pub suggested: bool,
    /// When true on a `Push` op (set in `PrLandingMode::SignAndPushPr`), approval enforces the
    /// hard Safeguards gate, signs commits with the host's signer, pushes with lease, and opens or marks
    /// the PR ready for review without merging.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sign_and_ready: bool,
    /// Pinned local HEAD commit OID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// Pinned remote ref value for `--force-with-lease`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease: Option<Lease>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relation: Option<PushRelation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<CommitLine>,
    #[serde(default)]
    pub added_total: usize,
    #[serde(default)]
    pub dropped_total: usize,
    #[serde(default)]
    pub behind_base: usize,
    #[serde(default)]
    pub unsigned_commits: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<PrPreview>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync: Option<SyncPreview>,
    /// Names of unsettled safeguards blocking merge/land (hard gate, no bypass).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unsettled_safeguards: Vec<String>,
    /// Blocking reason shown on the card; when `Some`, Approve is disabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker: Option<String>,
    pub previewed_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
}

impl RemoteOpRecord {
    /// True when the op is open, has no blocker, and (for merge/land or `sign_and_ready` push)
    /// has zero unsettled safeguards and (for merge/land) an Open PR.
    pub fn can_approve(&self) -> bool {
        if self.status != RemoteOpStatus::Open || self.blocker.is_some() {
            return false;
        }
        let gated_by_safeguards = matches!(self.op, RemoteOpKind::MergePr | RemoteOpKind::Land)
            || (self.op == RemoteOpKind::Push && self.sign_and_ready);
        if gated_by_safeguards && !self.unsettled_safeguards.is_empty() {
            return false;
        }
        if matches!(self.op, RemoteOpKind::MergePr | RemoteOpKind::Land)
            && !self.pr.as_ref().is_some_and(|p| p.state == PrState::Open)
        {
            return false;
        }
        true
    }

    /// True when this is a Coordinator-suggested Land whose gates are all green (D5 amber rule).
    pub fn is_due_suggested_land(&self) -> bool {
        self.suggested && self.op == RemoteOpKind::Land && self.can_approve()
    }
}

/// Protected branch names that Loom never force-pushes.
pub fn is_protected_branch(branch: &str, base: &str) -> bool {
    branch == base || matches!(branch, "main" | "master") || branch.starts_with("release/")
}

/// Build the exact `git push` argv for a pinned remote op.
/// Always uses an explicit `--force-with-lease=refs/heads/<branch>:<oid>` (or empty expected oid
/// for `New`), never bare `--force` or `+refspec`, and refuses protected branches on rewrite.
pub fn push_args(
    branch: &str,
    base: &str,
    head: &str,
    relation: PushRelation,
    lease: Option<&Lease>,
) -> Result<Vec<String>> {
    if head.trim().is_empty() {
        bail!("No commit OID is pinned for push.");
    }
    let local_ref = format!("refs/heads/{branch}");
    let refspec = format!("{head}:{local_ref}");
    match relation {
        PushRelation::UpToDate => Ok(Vec::new()),
        PushRelation::New => Ok(vec![
            "push".into(),
            "--porcelain".into(),
            "--set-upstream".into(),
            format!("--force-with-lease={local_ref}:"),
            "origin".into(),
            refspec,
        ]),
        PushRelation::FastForward => Ok(vec![
            "push".into(),
            "--porcelain".into(),
            "--set-upstream".into(),
            "origin".into(),
            refspec,
        ]),
        PushRelation::Rewrite => {
            if is_protected_branch(branch, base) {
                bail!("Refusing to force-push protected branch `{branch}`.");
            }
            let expected = match lease {
                Some(Lease::Oid(oid)) if !oid.is_empty() => oid.as_str(),
                _ => bail!("Force push requires an explicit pinned remote OID."),
            };
            Ok(vec![
                "push".into(),
                "--porcelain".into(),
                "--set-upstream".into(),
                format!("--force-with-lease={local_ref}:{expected}"),
                "origin".into(),
                refspec,
            ])
        }
    }
}

fn spawn_string_reader<R: Read + Send + 'static>(pipe: Option<R>) -> Option<std::thread::JoinHandle<String>> {
    pipe.map(|mut s| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = s.read_to_string(&mut buf);
            buf
        })
    })
}

fn wait_bounded(child: &mut std::process::Child, args: &[&str], timeout: Duration) -> Result<std::process::ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(s)) => return Ok(s),
            Ok(None) if Instant::now() >= deadline => {
                #[cfg(unix)]
                {
                    let pid = child.id() as libc::pid_t;
                    // SAFETY: child was spawned with process_group(0), so -pid targets only its group.
                    unsafe { libc::kill(-pid, libc::SIGKILL) };
                }
                let _ = child.wait();
                bail!("git {} timed out after {} s", args.first().copied().unwrap_or("command"), timeout.as_secs());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(e) => return Err(e).with_context(|| format!("wait git {}", args.join(" "))),
        }
    }
}

/// Run a non-interactive git command with a bounded timeout and process-group kill on timeout.
pub fn run_git_bounded(dir: &Path, args: &[&str], timeout: Duration) -> Result<git::Out> {
    let mut cmd = Command::new(loom_engine::resolve::git_program());
    cmd.arg("-C")
        .arg(dir)
        .args(["-c", "core.hooksPath=/dev/null", "-c", "advice.detachedHead=false"])
        .args(args)
        .env("PATH", loom_engine::resolve::child_path_env())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_EDITOR", "true")
        .env("GIT_SEQUENCE_EDITOR", "true")
        .env("GIT_MERGE_AUTOEDIT", "no")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = loom_engine::proc::spawn_locked(&mut cmd).with_context(|| format!("spawn git {}", args.join(" ")))?;
    let out_reader = spawn_string_reader(child.stdout.take());
    let err_reader = spawn_string_reader(child.stderr.take());
    let status = match wait_bounded(&mut child, args, timeout) {
        Ok(s) => s,
        Err(e) => {
            if let Some(h) = out_reader { let _ = h.join(); }
            if let Some(h) = err_reader { let _ = h.join(); }
            return Err(e);
        }
    };
    let stdout = out_reader.and_then(|h| h.join().ok()).unwrap_or_default();
    let stderr = err_reader.and_then(|h| h.join().ok()).unwrap_or_default();
    Ok(git::Out { ok: status.success(), stdout, stderr })
}

fn origin_url_and_host(dir: &Path) -> Result<(String, Option<String>)> {
    let remote_url = git::git(dir, &["remote", "get-url", "origin"])
        .ok()
        .filter(|o| o.ok)
        .map(|o| o.stdout.trim().to_owned())
        .unwrap_or_default();
    if remote_url.is_empty() {
        bail!("The repository has no `origin` remote.");
    }
    let host = pr::gh_repo(&remote_url).map(|(h, _)| h);
    Ok((remote_url, host))
}

fn branch_op_blocker(
    spec: &BranchPreviewSpec,
    head: &str,
    relation: PushRelation,
    unsigned_commits: usize,
    pr_preview: Option<&PrPreview>,
) -> Option<String> {
    if git::git(spec.worktree, &["status", "--porcelain"]).is_ok_and(|o| o.ok && !o.stdout.trim().is_empty()) {
        return Some("The thread has uncommitted changes; ask it to commit first.".into());
    }
    if matches!(spec.op, RemoteOpKind::MergePr | RemoteOpKind::Land) {
        if !spec.unsettled_safeguards.is_empty() {
            let list = spec.unsettled_safeguards.iter().map(|s| format!("\"{s}\"")).collect::<Vec<_>>().join(", ");
            return Some(format!("Land waits for {}: {list}.", crate::words::plural(spec.unsettled_safeguards.len(), "safeguard")));
        }
        let Some(p) = pr_preview else {
            return Some("No open pull request found for this branch. Open a PR first.".into());
        };
        return match p.state {
            PrState::Draft => Some(format!("Pull request #{} is still a draft. Mark it ready for review before merging.", p.number)),
            PrState::Merged => Some(format!("Pull request #{} is already merged on GitHub.", p.number)),
            PrState::Closed => Some(format!("Pull request #{} is closed on GitHub.", p.number)),
            PrState::Open if p.mergeable == Some(Mergeable::Conflicting) => {
                Some(format!("Pull request #{} has merge conflicts; ask the thread to rebase.", p.number))
            }
            PrState::Open if spec.op == RemoteOpKind::MergePr && p.head_oid.as_deref() != Some(head) => {
                Some(format!("Local branch has commits PR #{} does not have. Push first.", p.number))
            }
            PrState::Open => None,
        };
    }
    if spec.op == RemoteOpKind::Push && spec.sign_and_ready {
        if !spec.unsettled_safeguards.is_empty() {
            let list = spec.unsettled_safeguards.iter().map(|s| format!("\"{s}\"")).collect::<Vec<_>>().join(", ");
            return Some(format!("Sign & push PR waits for {}: {list}.", crate::words::plural(spec.unsettled_safeguards.len(), "safeguard")));
        }
        if let Some(p) = pr_preview {
            return match p.state {
                PrState::Merged => Some(format!("Pull request #{} is already merged on GitHub.", p.number)),
                PrState::Closed => Some(format!("Pull request #{} is closed on GitHub.", p.number)),
                PrState::Open if relation == PushRelation::UpToDate && unsigned_commits == 0 => {
                    Some(format!("Pull request #{} is already signed and up to date with origin.", p.number))
                }
                PrState::Open | PrState::Draft => None,
            };
        }
        return None;
    }
    (spec.op == RemoteOpKind::Push && relation == PushRelation::UpToDate).then(|| "Branch is already up to date with origin.".into())
}

/// Inputs for computing a branch push/merge/land preview off the hub thread.
pub struct BranchPreviewSpec<'a> {
    pub id: String,
    pub op: RemoteOpKind,
    pub repo_name: String,
    pub repo_path: &'a Path,
    pub worktree: &'a Path,
    pub thread_id: String,
    pub thread_title: String,
    pub branch: &'a str,
    pub base: &'a str,
    pub reason: Option<String>,
    pub suggested: bool,
    pub sign_and_ready: bool,
    pub unsettled_safeguards: Vec<String>,
    pub known_pr: Option<PullRequest>,
    pub gh_bin: Option<&'a Path>,
    pub now: i64,
    pub timeout: Duration,
}

/// Compute a pinned preview for `push`, `merge_pr`, or `land`.
pub fn preview_branch_op(spec: &BranchPreviewSpec) -> Result<RemoteOpRecord> {
    let (remote_url, host) = origin_url_and_host(spec.worktree)?;
    let _ = git::fetch_base(spec.worktree, spec.base, spec.timeout);
    let branch_refspec = format!("refs/heads/{0}:refs/remotes/origin/{0}", spec.branch);
    let _ = run_git_bounded(spec.worktree, &["fetch", "--quiet", "origin", &branch_refspec], spec.timeout);

    let head = git::resolve_oid(spec.worktree, &format!("refs/heads/{}", spec.branch)).context("Could not resolve branch HEAD.")?;
    let remote_oid = git::resolve_oid(spec.worktree, &format!("refs/remotes/origin/{}", spec.branch)).ok();
    let (relation, lease, dropped_total) = match remote_oid.as_deref() {
        None => (PushRelation::New, Lease::Absent, 0),
        Some(rem) if rem == head => (PushRelation::UpToDate, Lease::Oid(rem.to_owned()), 0),
        Some(rem) if git::is_ancestor(spec.worktree, rem, &head) => (PushRelation::FastForward, Lease::Oid(rem.to_owned()), 0),
        Some(rem) => (PushRelation::Rewrite, Lease::Oid(rem.to_owned()), rev_count(spec.worktree, &format!("{head}..{rem}"))),
    };
    let base_ref = format!("refs/remotes/origin/{}", spec.base);
    let base_target = if git::resolve_oid(spec.worktree, &base_ref).is_ok() { base_ref.as_str() } else { spec.base };
    let behind_base = rev_count(spec.worktree, &format!("{head}..{base_target}"));
    let merge_base = git::git_ok(spec.worktree, &["merge-base", &head, base_target]).unwrap_or_else(|_| base_target.to_owned());
    let added_total = rev_count(spec.worktree, &format!("{merge_base}..{head}"));
    let added = commit_lines(spec.worktree, &format!("{merge_base}..{head}"), 10);
    let unsigned_commits = pr::unsigned_commit_count(spec.worktree, spec.branch, spec.base);
    let pr_live = if let Some(ref known) = spec.known_pr {
        pr::status_with_bin(spec.worktree, &known.url, spec.now, spec.gh_bin).ok().or_else(|| Some(known.clone()))
    } else {
        pr::branch_pr(spec.repo_path, spec.branch, spec.now, spec.gh_bin).ok().flatten()
    };
    let pr_preview = pr_live.as_ref().map(PrPreview::from);
    let blocker = branch_op_blocker(spec, &head, relation, unsigned_commits, pr_preview.as_ref());

    Ok(RemoteOpRecord {
        id: spec.id.clone(),
        op: spec.op,
        status: RemoteOpStatus::Open,
        repo: spec.repo_name.clone(),
        remote_url,
        host,
        thread: Some(spec.thread_id.clone()),
        thread_title: Some(spec.thread_title.clone()),
        branch: Some(spec.branch.to_owned()),
        base: spec.base.to_owned(),
        reason: spec.reason.clone(),
        suggested: spec.suggested,
        sign_and_ready: spec.op == RemoteOpKind::Push && spec.sign_and_ready,
        head: Some(head),
        lease: Some(lease),
        relation: Some(relation),
        added,
        added_total,
        dropped_total,
        behind_base,
        unsigned_commits,
        pr: pr_preview,
        sync: None,
        unsettled_safeguards: spec.unsettled_safeguards.clone(),
        blocker,
        previewed_at: spec.now,
        result: None,
    })
}

/// Inputs for computing a `sync_base` preview off the hub thread.
pub struct SyncPreviewSpec<'a> {
    pub id: String,
    pub repo_name: String,
    pub repo_path: &'a Path,
    pub base: &'a str,
    pub reason: Option<String>,
    pub suggested: bool,
    pub now: i64,
    pub timeout: Duration,
}

/// Compute a pinned preview for `sync_base`.
pub fn preview_sync_base(spec: &SyncPreviewSpec) -> Result<RemoteOpRecord> {
    let (remote_url, host) = origin_url_and_host(spec.repo_path)?;
    if let Err(e) = git::fetch_base(spec.repo_path, spec.base, spec.timeout) {
        bail!("Could not fetch origin/{}: {e:?}", spec.base);
    }
    let local_ref = format!("refs/heads/{}", spec.base);
    let tracking = format!("refs/remotes/origin/{}", spec.base);
    let local_oid = git::resolve_oid(spec.repo_path, &local_ref).context("Could not resolve local base branch.")?;
    let remote_oid = git::resolve_oid(spec.repo_path, &tracking).context("Could not resolve origin base branch.")?;
    let to_pull = rev_count(spec.repo_path, &format!("{local_ref}..{tracking}"));
    let local_only = rev_count(spec.repo_path, &format!("{tracking}..{local_ref}"));
    let checkout_blocker = git::fast_forward_blocker(spec.repo_path, spec.base);
    let blocker = if local_only > 0 {
        Some(format!("Local `{}` has {} not on origin/{}; cannot fast-forward.", spec.base, crate::words::plural(local_only, "commit"), spec.base))
    } else if to_pull == 0 {
        Some(format!("Local `{}` is already up to date with origin/{}.", spec.base, spec.base))
    } else {
        checkout_blocker.clone()
    };
    Ok(RemoteOpRecord {
        id: spec.id.clone(),
        op: RemoteOpKind::SyncBase,
        status: RemoteOpStatus::Open,
        repo: spec.repo_name.clone(),
        remote_url,
        host,
        thread: None,
        thread_title: None,
        branch: None,
        base: spec.base.to_owned(),
        reason: spec.reason.clone(),
        suggested: spec.suggested,
        sign_and_ready: false,
        head: None,
        lease: None,
        relation: None,
        added: Vec::new(),
        added_total: 0,
        dropped_total: 0,
        behind_base: to_pull,
        unsigned_commits: 0,
        pr: None,
        sync: Some(SyncPreview { local_oid, remote_oid, to_pull, local_only, blocker: checkout_blocker }),
        unsettled_safeguards: Vec::new(),
        blocker,
        previewed_at: spec.now,
        result: None,
    })
}

/// Re-verify pinned OIDs right before execution (Invariant 2: what you approved is what runs).
/// Returns `Ok(())` when all pins still match, or `Err(reason)` if anything moved.
pub fn verify_pins(record: &RemoteOpRecord, worktree_or_repo: &Path) -> Result<()> {
    match record.op {
        RemoteOpKind::SyncBase => {
            let Some(sync) = record.sync.as_ref() else {
                bail!("Sync preview is missing pinned refs.");
            };
            let local_now = git::resolve_oid(worktree_or_repo, &format!("refs/heads/{}", record.base))?;
            let remote_now = git::resolve_oid(worktree_or_repo, &format!("refs/remotes/origin/{}", record.base))?;
            if local_now != sync.local_oid || remote_now != sync.remote_oid {
                bail!("Base branch `{}` moved since preview; refresh before updating.", record.base);
            }
            Ok(())
        }
        RemoteOpKind::Push | RemoteOpKind::MergePr | RemoteOpKind::Land => {
            let Some(branch) = record.branch.as_deref() else {
                bail!("Remote op is missing branch.");
            };
            let Some(pinned_head) = record.head.as_deref() else {
                bail!("Remote op is missing pinned HEAD.");
            };
            let head_now = git::resolve_oid(worktree_or_repo, &format!("refs/heads/{branch}"))?;
            if head_now != pinned_head {
                let s_now = &head_now[..head_now.len().min(7)];
                let s_pin = &pinned_head[..pinned_head.len().min(7)];
                bail!("Branch `{branch}` moved to {s_now} (card pinned {s_pin}). Refresh before running.");
            }
            let tracking = format!("refs/remotes/origin/{branch}");
            let remote_now = git::resolve_oid(worktree_or_repo, &tracking).ok();
            match (&record.lease, remote_now.as_deref()) {
                (Some(Lease::Absent), Some(rem)) => {
                    let s_rem = &rem[..rem.len().min(7)];
                    bail!("Remote branch `{branch}` now exists at {s_rem}; refresh before pushing.");
                }
                (Some(Lease::Oid(pinned_rem)), Some(rem)) if rem != pinned_rem => {
                    let s_rem = &rem[..rem.len().min(7)];
                    let s_pin = &pinned_rem[..pinned_rem.len().min(7)];
                    bail!("Remote branch `{branch}` moved to {s_rem} (card pinned {s_pin}); refresh before running.");
                }
                _ => {}
            }
            Ok(())
        }
    }
}

/// Execute a pinned `push` op after `verify_pins`.
pub fn execute_push(record: &RemoteOpRecord, worktree: &Path, timeout: Duration) -> Result<String> {
    verify_pins(record, worktree)?;
    let branch = record.branch.as_deref().context("Missing branch for push")?;
    let head = record.head.as_deref().context("Missing pinned head for push")?;
    let relation = record.relation.context("Missing push relation")?;
    if relation == PushRelation::UpToDate {
        return Ok(format!("Branch `{branch}` is already up to date with origin."));
    }
    let argv = push_args(branch, &record.base, head, relation, record.lease.as_ref())?;
    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    let out = run_git_bounded(worktree, &refs, timeout)?;
    if !out.ok {
        bail!("git push failed: {}", pr::push_error_line(&out.stderr));
    }
    let short = &head[..head.len().min(7)];
    if relation == PushRelation::Rewrite {
        Ok(format!("Force-pushed `{branch}` ({short}) to origin with lease."))
    } else {
        Ok(format!("Pushed `{branch}` ({short}) to origin."))
    }
}

/// Execute a pinned `sync_base` op after `verify_pins`.
pub fn execute_sync_base(record: &RemoteOpRecord, repo: &Path, timeout: Duration) -> Result<String> {
    verify_pins(record, repo)?;
    let out = git::sync_base(repo, &record.base, timeout);
    match out {
        git::BaseSync::FastForwarded { .. } | git::BaseSync::UpToDate { .. } => Ok(out.summary()),
        git::BaseSync::LocalAhead { .. }
        | git::BaseSync::Diverged { .. }
        | git::BaseSync::Blocked { .. }
        | git::BaseSync::Offline { .. }
        | git::BaseSync::Skipped { .. } => bail!("{}", out.summary()),
    }
}

fn rev_count(dir: &Path, range: &str) -> usize {
    git::git_ok(dir, &["rev-list", "--count", range])
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

fn commit_lines(dir: &Path, range: &str, max: usize) -> Vec<CommitLine> {
    let max_s = max.to_string();
    let Ok(raw) = git::git_ok(dir, &["log", "-n", &max_s, "--format=%h%x1f%s", range]) else {
        return Vec::new();
    };
    raw.lines()
        .filter_map(|l| {
            let (oid, subject) = l.split_once('\x1f')?;
            Some(CommitLine { oid: oid.to_owned(), subject: subject.to_owned() })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::temp_home;
    use std::fs;

    fn test_git(dir: &Path, args: &[&str]) -> git::Out {
        let mut cmd = Command::new(loom_engine::resolve::git_program());
        cmd.arg("-C")
            .arg(dir)
            .args(["-c", "core.hooksPath=/dev/null", "-c", "advice.detachedHead=false"])
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1");
        let out = loom_engine::proc::output_locked(&mut cmd).unwrap();
        git::Out { ok: out.status.success(), stdout: String::from_utf8_lossy(&out.stdout).into_owned(), stderr: String::from_utf8_lossy(&out.stderr).into_owned() }
    }

    #[test]
    fn push_args_always_uses_explicit_lease_and_refuses_protected_branches() {
        let new_args = push_args("feat", "main", "abc1234", PushRelation::New, Some(&Lease::Absent)).unwrap();
        assert!(new_args.contains(&"--force-with-lease=refs/heads/feat:".to_owned()), "{new_args:?}");
        assert!(new_args.contains(&"abc1234:refs/heads/feat".to_owned()), "{new_args:?}");
        assert!(!new_args.iter().any(|a| a == "--force" || a.starts_with('+')));

        let rw_args = push_args("feat", "main", "def5678", PushRelation::Rewrite, Some(&Lease::Oid("111aaaa".into()))).unwrap();
        assert!(rw_args.contains(&"--force-with-lease=refs/heads/feat:111aaaa".to_owned()), "{rw_args:?}");
        assert!(!rw_args.iter().any(|a| a == "--force" || a.starts_with('+')));

        // Protected branches refuse force-push rewrite.
        push_args("main", "main", "def5678", PushRelation::Rewrite, Some(&Lease::Oid("111aaaa".into()))).unwrap_err();
        push_args("release/1.0", "main", "def5678", PushRelation::Rewrite, Some(&Lease::Oid("111aaaa".into()))).unwrap_err();
        // Missing lease OID refuses rewrite.
        push_args("feat", "main", "def5678", PushRelation::Rewrite, None).unwrap_err();
    }

    #[test]
    fn can_approve_enforces_hard_safeguards_and_draft_pr_gating() {
        let mut rec = RemoteOpRecord {
            id: "op-1".into(),
            op: RemoteOpKind::Land,
            status: RemoteOpStatus::Open,
            repo: "loom".into(),
            remote_url: "https://github.com/derektraini/loom.git".into(),
            host: Some("github.com".into()),
            thread: Some("t-0001".into()),
            thread_title: Some("Fix test".into()),
            branch: Some("feat".into()),
            base: "main".into(),
            reason: None,
            suggested: true,
            sign_and_ready: false,
            head: Some("abc1234".into()),
            lease: Some(Lease::Oid("abc1234".into())),
            relation: Some(PushRelation::UpToDate),
            added: Vec::new(),
            added_total: 1,
            dropped_total: 0,
            behind_base: 0,
            unsigned_commits: 0,
            pr: Some(PrPreview { number: 10, url: "https://x/pull/10".into(), state: PrState::Open, review: None, mergeable: Some(Mergeable::Mergeable), head_oid: Some("abc1234".into()), failing_checks: Vec::new(), pending_checks: Vec::new(), passed_checks: 0, unresolved_threads: 0 }),
            sync: None,
            unsettled_safeguards: Vec::new(),
            blocker: None,
            previewed_at: 100,
            result: None,
        };
        assert!(rec.can_approve());
        assert!(rec.is_due_suggested_land());

        // Unsettled safeguard blocks approval hard.
        rec.unsettled_safeguards = vec!["Run gate".into()];
        assert!(!rec.can_approve());
        assert!(!rec.is_due_suggested_land());
        rec.unsettled_safeguards.clear();

        // Draft PR and missing PR both block Land approval.
        rec.pr.as_mut().unwrap().state = PrState::Draft;
        assert!(!rec.can_approve());
        let saved_pr = rec.pr.take();
        assert!(!rec.can_approve(), "Land with no PR must not be approvable");
        rec.pr = saved_pr;
        rec.pr.as_mut().unwrap().state = PrState::Open;
        assert!(rec.can_approve());

        // Sign-and-ready Push enforces hard Safeguards gate and allows Draft / missing PR.
        rec.op = RemoteOpKind::Push;
        rec.sign_and_ready = true;
        rec.pr = None;
        assert!(rec.can_approve(), "sign_and_ready push with no PR and settled safeguards is approvable");
        rec.unsettled_safeguards = vec!["Verify tests".into()];
        assert!(!rec.can_approve(), "unsettled safeguards hard-block sign_and_ready push");
        rec.unsettled_safeguards.clear();
        let json = serde_json::to_string(&rec).unwrap();
        assert!(json.contains("\"sign_and_ready\":true"));
        let back: RemoteOpRecord = serde_json::from_str(&json).unwrap();
        assert!(back.sign_and_ready);
    }

    #[test]
    fn preview_and_execute_push_and_sync_base_pin_exact_oids() {
        let dir = temp_home("remote-op-unit");
        let origin = dir.join("origin.git");
        let local = dir.join("local");
        fs::create_dir_all(&origin).unwrap();
        assert!(test_git(&origin, &["init", "-q", "--bare", "-b", "main"]).ok);
        crate::git::tests::init_repo(&local);
        assert!(test_git(&local, &["remote", "add", "origin", origin.to_str().unwrap()]).ok);
        assert!(test_git(&local, &["push", "-q", "-u", "origin", "main"]).ok);

        assert!(test_git(&local, &["checkout", "-q", "-b", "feat"]).ok);
        fs::write(local.join("f.txt"), "v1\n").unwrap();
        assert!(test_git(&local, &["add", "-A"]).ok);
        assert!(test_git(&local, &["commit", "-q", "-m", "feat v1"]).ok);
        let head1 = git::resolve_oid(&local, "refs/heads/feat").unwrap();

        let rec = preview_branch_op(&BranchPreviewSpec {
            id: "op-push".into(),
            op: RemoteOpKind::Push,
            repo_name: "demo".into(),
            repo_path: &local,
            worktree: &local,
            thread_id: "t-0001".into(),
            thread_title: "Feat".into(),
            branch: "feat",
            base: "main",
            reason: Some("Ready to push".into()),
            suggested: true,
            sign_and_ready: false,
            unsettled_safeguards: Vec::new(),
            known_pr: None,
            gh_bin: None,
            now: 100,
            timeout: Duration::from_secs(10),
        })
        .unwrap();
        assert_eq!(rec.relation, Some(PushRelation::New));
        assert_eq!(rec.head.as_deref(), Some(head1.as_str()));
        assert!(rec.can_approve());

        // Execute push updates origin to exact pinned OID.
        let msg = execute_push(&rec, &local, Duration::from_secs(10)).unwrap();
        assert!(msg.contains("Pushed `feat`"), "{msg}");
        assert_eq!(git::resolve_oid(&origin, "refs/heads/feat").unwrap(), head1);

        // Moving local HEAD after preview causes verify_pins to reject stale approval.
        fs::write(local.join("f.txt"), "v2\n").unwrap();
        assert!(test_git(&local, &["add", "-A"]).ok);
        assert!(test_git(&local, &["commit", "-q", "-m", "feat v2"]).ok);
        assert!(verify_pins(&rec, &local).is_err(), "moved HEAD must fail pin verification");
    }
}
