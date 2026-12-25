//! Settings → Advanced → Developer: Local ToT Build & Swap + Revert to Latest Release.
//!
//! Two-phase pipeline keeping `/Applications/Loom.app` untouched on every failure:
//! - Phase 1 runs while Loom stays open and cancellable (`scripts/bundle.sh` for Local ToT,
//!   `loomctl update --force --stage-to` for Official Release revert, or `ditto` for pre-swap
//!   backup restore), staging the verified bundle to `/Applications/.Loom.app.staging.<pid>`.
//! - Phase 2 spawns detached `loomctl swap --wait-pid <pid> --staged <path> --app <path> --home <dir>`
//!   in its own process group (`process_group(0)`) from a temp copy of `loomctl`, then calls
//!   `tx.quit()`. `loomctl swap` waits for exit, atomically swaps on APFS, polls `hub.lock` for
//!   up to 15 s, archives 1 backup to `$LOOM_HOME/backups/Loom.app.prev`, or auto-rolls back and
//!   writes `$LOOM_HOME/tot-swap-result.json`.
//!
//! Kept outside `view/` so filesystem and process operations obey `scripts/check_boundaries.py`.

use crate::state::{Confirm, UiState};
use loom_core::build_identity::{
    BuildIdentity, DEFAULT_APP_PATH, SwapOutcome, SwapResult, backup_app_path, take_swap_result,
};
use loom_core::model::DisplayState;
use rune::Tx;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

const KEEP_LINES: usize = 600;
const EXPECTED_BUNDLE_ID: &str = "dev.loom.app";
/// Seconds after startup to keep polling for a post-health `Swapped` receipt written by detached
/// `loomctl swap` (covers 15 s health check + settle + backup archival).
const RECEIPT_POLL_WINDOW_SECS: f64 = 25.0;

/// Which swap operation the user requested from Settings → Advanced → Developer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TotAction {
    BuildTot,
    RevertRelease,
    RestoreBackup,
}

/// How the local Loom checkout path was resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepoSource {
    Configured,
    OpenProject,
    DefaultDeveloper,
}

/// Git and bundle-script inspection of a local Loom checkout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoProbe {
    pub path: PathBuf,
    pub source: RepoSource,
    pub valid: bool,
    pub branch: Option<String>,
    pub sha: Option<String>,
    pub dirty_count: usize,
    pub ahead_of_tag: Option<(usize, String)>,
    pub error: Option<String>,
}

/// Inspection of the single pre-swap backup at `$LOOM_HOME/backups/Loom.app.prev`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupInfo {
    pub path: PathBuf,
    pub identity: BuildIdentity,
    pub size_bytes: Option<u64>,
}

/// Active thread surfaced in the swap confirmation guard (by title, never raw `t-NNNN` ID).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveThread {
    pub title: String,
    pub state: DisplayState,
}

/// Current lifecycle phase of the Advanced Settings ToT Build & Swap card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TotPhase {
    StandingBy,
    Building,
    Reverting,
    RestoringBackup,
    /// Phase 1 finished staging, but active threads started in the meantime.
    StagedWaitingConfirm { kind: TotAction, staged_path: PathBuf },
    /// Phase 2 detached `loomctl swap` has been spawned and `tx.quit()` was requested.
    Swapping,
    /// Phase 1 failed; running Loom and `/Applications/Loom.app` were not modified.
    Failed {
        kind: TotAction,
        headline: String,
        excerpt: String,
        error_loc: Option<String>,
        full_log: String,
    },
}

#[derive(Default)]
struct TotJob {
    lines: Vec<String>,
    pct: u8,
    step: String,
    sha256_verified: bool,
    child_pgid: Option<u32>,
    cancelled: bool,
    staging_path: Option<PathBuf>,
    result: Option<Result<PathBuf, String>>,
}

type ProbeSlot = Arc<Mutex<Option<(Option<RepoProbe>, Option<BackupInfo>)>>>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum ProbeCache {
    #[default]
    Unprobed,
    Probed(Option<String>),
}

/// Disclosure toggles inside Advanced Settings → Developer → Local ToT.
#[derive(Clone, Copy, Debug, Default)]
pub struct TotDisclosures {
    pub log_open: bool,
    pub backup_open: bool,
}

/// Per-window state for Advanced Settings → Developer → Local ToT build.
pub struct TotState {
    pub identity: BuildIdentity,
    pub app_path: PathBuf,
    pub repo_probe: Option<RepoProbe>,
    pub backup: Option<BackupInfo>,
    pub phase: TotPhase,
    pub started: f64,
    pub pct: u8,
    pub step: String,
    pub sha256_verified: bool,
    pub disclosures: TotDisclosures,
    pub approved: bool,
    pub last_rollback: Option<SwapResult>,
    pub pid: u32,
    pub log_lines: Vec<String>,
    /// UI clock deadline until which `tick` polls `$LOOM_HOME/tot-swap-result.json` once per
    /// second so a post-health `Swapped` receipt surfaces in the exact session it describes.
    pub receipt_poll_until: Option<f64>,
    job: Arc<Mutex<TotJob>>,
    probe_slot: ProbeSlot,
    probed_cfg: ProbeCache,
}

impl Default for TotState {
    fn default() -> Self {
        Self {
            identity: BuildIdentity::default(),
            app_path: PathBuf::from(DEFAULT_APP_PATH),
            repo_probe: None,
            backup: None,
            phase: TotPhase::StandingBy,
            started: 0.0,
            pct: 0,
            step: String::new(),
            sha256_verified: false,
            disclosures: TotDisclosures::default(),
            approved: false,
            last_rollback: None,
            pid: std::process::id(),
            log_lines: Vec::new(),
            receipt_poll_until: None,
            job: Arc::default(),
            probe_slot: Arc::default(),
            probed_cfg: ProbeCache::Unprobed,
        }
    }
}

impl TotState {
    /// Detect the running bundle's build identity (real app launches).
    pub fn detect_live() -> Self {
        Self {
            identity: BuildIdentity::detect_current(),
            ..Default::default()
        }
    }

    pub fn is_running(&self) -> bool {
        matches!(
            self.phase,
            TotPhase::Building | TotPhase::Reverting | TotPhase::RestoringBackup | TotPhase::Swapping
        )
    }
}

/// Consume `$LOOM_HOME/tot-swap-result.json` on startup (arming a 25 s post-startup poll window
/// if none is on disk yet so a post-health `Swapped` receipt surfaces in the session it describes),
/// and prune any stale `$TMPDIR/loomctl-swap-*` copies left by dead processes.
pub fn consume_startup_receipt(s: &mut UiState) {
    cleanup_stale_swapper_copies();
    if !try_consume_receipt(s) {
        s.tot.receipt_poll_until = Some(s.clock + RECEIPT_POLL_WINDOW_SECS);
    }
}

/// Read and consume `$LOOM_HOME/tot-swap-result.json` if present. Returns true when a receipt was
/// surfaced.
pub fn try_consume_receipt(s: &mut UiState) -> bool {
    let Some(res) = take_swap_result(&s.home) else {
        return false;
    };
    s.tot.receipt_poll_until = None;
    match res.outcome {
        SwapOutcome::Swapped => {
            s.toast(res.message);
        }
        SwapOutcome::RolledBack | SwapOutcome::Failed => {
            let toast_msg = match &res.detail {
                Some(d) => format!("{}\n{d}", res.message),
                None => res.message.clone(),
            };
            s.tot.last_rollback = Some(res);
            s.toast(toast_msg);
        }
    }
    true
}

/// Remove any leftover `$TMPDIR/loomctl-swap-<pid>` copies whose originating PID is no longer alive.
fn cleanup_stale_swapper_copies() {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(pid_str) = name.strip_prefix("loomctl-swap-") else {
            continue;
        };
        let stale = pid_str.parse::<u32>().ok().is_none_or(|pid| !loom_core::store::pid_alive(pid));
        if stale {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Active threads across all projects that would be interrupted by quitting Loom.
/// Returns thread titles (never raw `t-NNNN` IDs).
pub fn active_threads(s: &UiState) -> Vec<ActiveThread> {
    let mut out = Vec::new();
    for v in s.views.values() {
        for t in &v.threads {
            let ds = t.display_state();
            if matches!(ds, DisplayState::Working | DisplayState::Queued | DisplayState::Merging) {
                let title = if t.title.trim().is_empty() {
                    "Untitled thread".to_owned()
                } else {
                    t.title.clone()
                };
                out.push(ActiveThread { title, state: ds });
            }
        }
    }
    out
}

/// Check whether `dir` looks like a local Loom checkout (`Cargo.toml` + `scripts/bundle.sh`).
pub fn is_loom_checkout(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("Cargo.toml")).is_ok_and(|c| c.contains("loom-app") && c.contains("loomctl"))
        && std::fs::read_to_string(dir.join("scripts/bundle.sh")).is_ok_and(|b| b.contains("dev.loom.app"))
}

/// Resolve the local Loom checkout path:
/// 1. Explicit `tot_repo_path` in `Config`.
/// 2. Open Loom project repository (current project first, then other projects).
/// 3. `~/Developer/loom` when it exists as a directory.
pub fn resolve_repo_candidate(
    cfg_path: Option<&str>,
    project_repos: &[PathBuf],
    home_dir: Option<&Path>,
) -> Option<(PathBuf, RepoSource)> {
    if let Some(raw) = cfg_path.map(str::trim).filter(|s| !s.is_empty()) {
        let expanded = expand_tilde(raw, home_dir);
        return Some((expanded, RepoSource::Configured));
    }
    for repo in project_repos {
        if is_loom_checkout(repo) {
            return Some((repo.clone(), RepoSource::OpenProject));
        }
    }
    if let Some(home) = home_dir {
        let default_dev = home.join("Developer").join("loom");
        if default_dev.is_dir() {
            return Some((default_dev, RepoSource::DefaultDeveloper));
        }
    }
    None
}

fn expand_tilde(raw: &str, home_dir: Option<&Path>) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = home_dir
    {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

fn collect_project_repos(s: &UiState) -> Vec<PathBuf> {
    let mut repos = Vec::new();
    if let Some(cur) = s.project() {
        for r in &cur.repos {
            repos.push(PathBuf::from(&r.path));
        }
    }
    for p in &s.projects {
        if s.current.as_deref() == Some(p.slug.as_str()) {
            continue;
        }
        for r in &p.repos {
            repos.push(PathBuf::from(&r.path));
        }
    }
    repos
}

/// Kick off an off-thread probe of the local Loom checkout and `$LOOM_HOME/backups/Loom.app.prev`.
pub fn refresh_async(s: &mut UiState) {
    if s.harness.fixture {
        return;
    }
    let cfg_path = s.app_settings.as_ref().and_then(|a| a.cfg.tot_repo_path.clone());
    s.tot.probed_cfg = ProbeCache::Probed(cfg_path.clone());
    let project_repos = collect_project_repos(s);
    let home_dir = std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from);
    let loom_home = s.home.clone();
    let slot = s.tot.probe_slot.clone();
    let waker = s.waker.clone();

    std::thread::Builder::new()
        .name("loom-tot-probe".into())
        .spawn(move || {
            let repo = resolve_repo_candidate(cfg_path.as_deref(), &project_repos, home_dir.as_deref())
                .map(|(path, source)| probe_repo(&path, source));
            let backup = probe_backup(&loom_home);
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((repo, backup));
            let w = waker.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(w) = w {
                w();
            }
        })
        .ok();
}

/// Inspect a candidate local Loom checkout (off the UI thread).
pub fn probe_repo(path: &Path, source: RepoSource) -> RepoProbe {
    if !path.is_dir() {
        return RepoProbe {
            path: path.to_path_buf(),
            source,
            valid: false,
            branch: None,
            sha: None,
            dirty_count: 0,
            ahead_of_tag: None,
            error: Some("Folder does not exist.".to_owned()),
        };
    }
    if !is_loom_checkout(path) {
        return RepoProbe {
            path: path.to_path_buf(),
            source,
            valid: false,
            branch: None,
            sha: None,
            dirty_count: 0,
            ahead_of_tag: None,
            error: Some("Not a Loom checkout (missing Cargo.toml or scripts/bundle.sh).".to_owned()),
        };
    }

    let git_out = |args: &[&str]| -> Option<String> {
        let mut cmd = Command::new("git");
        cmd.args(args)
            .current_dir(path)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .stdin(Stdio::null());
        let out = loom_engine::proc::output_locked(&mut cmd).ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
            .filter(|s| !s.is_empty())
    };

    let branch = git_out(&["rev-parse", "--abbrev-ref", "HEAD"]);
    let sha = git_out(&["rev-parse", "--short=7", "HEAD"]);
    let dirty_count = git_out(&["status", "--porcelain"])
        .map(|s| s.lines().filter(|l| !l.trim().is_empty()).count())
        .unwrap_or(0);
    let ahead_of_tag = git_out(&["describe", "--tags", "--abbrev=0"]).and_then(|tag| {
        let range = format!("{tag}..HEAD");
        let n = git_out(&["rev-list", "--count", &range])?.parse::<usize>().ok()?;
        (n > 0).then_some((n, tag))
    });

    RepoProbe {
        path: path.to_path_buf(),
        source,
        valid: true,
        branch,
        sha,
        dirty_count,
        ahead_of_tag,
        error: None,
    }
}

/// Inspect `$LOOM_HOME/backups/Loom.app.prev` if present (off the UI thread).
pub fn probe_backup(loom_home: &Path) -> Option<BackupInfo> {
    let path = backup_app_path(loom_home);
    if !path.is_dir() {
        return None;
    }
    let identity = BuildIdentity::from_app_bundle(&path)?;
    let size_bytes = dir_size_bytes(&path);
    Some(BackupInfo { path, identity, size_bytes })
}

fn dir_size_bytes(path: &Path) -> Option<u64> {
    let out = Command::new("/usr/bin/du")
        .args(["-sk"])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let kib: u64 = String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    Some(kib.saturating_mul(1024))
}

/// User pressed Build & Swap to ToT…, Revert to latest release…, or Restore backup….
/// Always opens the confirmation guard modal so active threads and dirty trees are visible first.
pub fn request(s: &mut UiState, kind: TotAction) {
    if s.tot.is_running() {
        return;
    }
    match kind {
        TotAction::BuildTot => {
            if !s.tot.repo_probe.as_ref().is_some_and(|r| r.valid) {
                s.toast("Choose a valid local Loom checkout before building.");
                return;
            }
        }
        TotAction::RestoreBackup => {
            if s.tot.backup.is_none() {
                s.toast("No pre-swap backup is available.");
                return;
            }
        }
        TotAction::RevertRelease => {}
    }
    s.confirm = Some(Confirm::TotSwap { kind });
}

/// User confirmed the modal swap guard dialog.
pub fn accept_confirm(s: &mut UiState, tx: &mut Tx) {
    let Some(Confirm::TotSwap { kind }) = s.confirm.take() else {
        return;
    };
    if s.harness.fixture {
        simulate_fixture_accept(s, kind);
        return;
    }
    // Second-gate confirmation after Phase 1 already staged the bundle:
    if let TotPhase::StagedWaitingConfirm { kind: staged_kind, staged_path } = s.tot.phase.clone() {
        s.tot.approved = true;
        handoff_to_swapper(s, staged_kind, staged_path, tx);
        return;
    }

    let busy = !active_threads(s).is_empty() || !crate::terminal::busy_sessions(s).is_empty();
    s.tot.approved = busy;
    s.tot.last_rollback = None;
    s.tot.started = s.clock;
    s.tot.pct = 6;
    s.tot.sha256_verified = false;
    s.tot.log_lines.clear();

    match kind {
        TotAction::BuildTot => start_build_tot(s),
        TotAction::RevertRelease => start_revert_release(s),
        TotAction::RestoreBackup => start_restore_backup(s),
    }
}

fn simulate_fixture_accept(s: &mut UiState, kind: TotAction) {
    match kind {
        TotAction::BuildTot => {
            s.tot.phase = TotPhase::Building;
            s.tot.started = s.clock;
            s.tot.pct = 42;
            s.tot.step = "Compiling loom-app (release)…".to_owned();
            s.tot.log_lines = vec![
                "$ ./scripts/bundle.sh".to_owned(),
                "   Compiling loom-core".to_owned(),
                "   Compiling loom-app".to_owned(),
            ];
        }
        TotAction::RevertRelease => {
            s.tot.phase = TotPhase::Reverting;
            s.tot.started = s.clock;
            s.tot.pct = 75;
            s.tot.sha256_verified = true;
            s.tot.step = "Verified SHA-256 · Staging official release…".to_owned();
        }
        TotAction::RestoreBackup => {
            s.tot.phase = TotPhase::StandingBy;
            s.tot.identity.channel = loom_core::build_identity::BuildChannel::Release;
            s.toast("Restored pre-swap backup.");
        }
    }
}

/// User cancelled the modal confirmation dialog.
pub fn cancel_confirm(s: &mut UiState) {
    s.confirm = None;
    if let TotPhase::StagedWaitingConfirm { staged_path, .. } = s.tot.phase.clone() {
        let _ = std::fs::remove_dir_all(&staged_path);
        s.tot.phase = TotPhase::StandingBy;
    }
}

/// User pressed Cancel build / Cancel revert during Phase 1.
/// Terminates the child process group, removes any partial staging bundle, and leaves the
/// installed `/Applications/Loom.app` untouched.
pub fn cancel_running(s: &mut UiState) {
    if !matches!(
        s.tot.phase,
        TotPhase::Building | TotPhase::Reverting | TotPhase::RestoringBackup
    ) {
        return;
    }
    let was_revert = s.tot.phase == TotPhase::Reverting;
    {
        let mut job = s.tot.job.lock().unwrap_or_else(|e| e.into_inner());
        job.cancelled = true;
        if let Some(pgid) = job.child_pgid.take() {
            loom_core::store::terminate_process_group(pgid);
        }
        if let Some(stage) = job.staging_path.take() {
            let _ = std::fs::remove_dir_all(stage);
        }
    }
    s.tot.phase = TotPhase::StandingBy;
    s.tot.pct = 0;
    s.tot.step.clear();
    s.tot.sha256_verified = false;
    s.toast(if was_revert {
        "Revert canceled. Running Loom was not modified."
    } else {
        "Build canceled. Running Loom was not modified."
    });
}

/// Open the configured/detected local Loom checkout in macOS Terminal.
pub fn open_repo_in_terminal(s: &mut UiState) {
    let Some(repo) = s.tot.repo_probe.as_ref().map(|r| r.path.clone()) else {
        s.toast("No local Loom checkout selected.");
        return;
    };
    let escaped = repo.display().to_string().replace('\'', "'\\''");
    crate::cli_install::run_in_terminal(s, &format!("cd '{escaped}' && exec $SHELL -l"));
}

/// Dismiss a failed Phase 1 card state and return to the resting card.
pub fn dismiss_failure(s: &mut UiState) {
    if matches!(s.tot.phase, TotPhase::Failed { .. }) {
        s.tot.phase = TotPhase::StandingBy;
    }
}

/// Retry the last failed Phase 1 operation directly.
pub fn retry_failed(s: &mut UiState) {
    let TotPhase::Failed { kind, .. } = s.tot.phase else {
        return;
    };
    s.tot.phase = TotPhase::StandingBy;
    request(s, kind);
}

/// Validate an app bundle's `CFBundleIdentifier`, enforcing `dev.loom.app` before building
/// or quitting Loom, so another app named Loom is never overwritten.
pub fn validate_bundle_id(app_path: &Path, must_exist: bool) -> Result<(), String> {
    if !app_path.exists() {
        return if must_exist {
            Err(format!("Bundle does not exist: {}", app_path.display()))
        } else {
            Ok(())
        };
    }
    let id = BuildIdentity::from_app_bundle(app_path).and_then(|b| b.bundle_id);
    match id.as_deref() {
        Some(EXPECTED_BUNDLE_ID) => Ok(()),
        Some(other) => Err(format!(
            "{} has unexpected CFBundleIdentifier `{other}` (expected `{EXPECTED_BUNDLE_ID}`). Refusing to overwrite it.",
            app_path.display()
        )),
        None => Err(format!(
            "{} exists but has no readable CFBundleIdentifier in Contents/Info.plist. Refusing to overwrite it.",
            app_path.display()
        )),
    }
}

fn staging_path_for(app_path: &Path, pid: u32) -> Result<PathBuf, String> {
    validate_bundle_id(app_path, false)?;
    let parent = app_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| format!("Invalid app path: {}", app_path.display()))?;
    if !parent.is_dir() {
        return Err(format!("Target folder does not exist: {}", parent.display()));
    }
    Ok(parent.join(format!(".Loom.app.staging.{pid}")))
}

fn start_build_tot(s: &mut UiState) {
    let Some(repo) = s.tot.repo_probe.as_ref().filter(|r| r.valid).map(|r| r.path.clone()) else {
        s.toast("Choose a valid local Loom checkout before building.");
        return;
    };
    let staging = match staging_path_for(&s.tot.app_path, s.tot.pid) {
        Ok(p) => p,
        Err(e) => {
            s.tot.phase = TotPhase::Failed {
                kind: TotAction::BuildTot,
                headline: e.clone(),
                excerpt: e.clone(),
                error_loc: None,
                full_log: e,
            };
            return;
        }
    };

    let job: Arc<Mutex<TotJob>> = Arc::new(Mutex::new(TotJob {
        pct: 8,
        step: "Starting scripts/bundle.sh…".to_owned(),
        staging_path: Some(staging.clone()),
        ..Default::default()
    }));
    s.tot.job = job.clone();
    s.tot.phase = TotPhase::Building;
    s.tot.pct = 8;
    s.tot.step = "Starting scripts/bundle.sh…".to_owned();

    let waker = s.waker.clone();
    std::thread::Builder::new()
        .name("loom-tot-build".into())
        .spawn(move || {
            let res = run_bundle_and_stage(&repo, &staging, &job, &waker);
            let cancelled = {
                let mut g = job.lock().unwrap_or_else(|e| e.into_inner());
                if !g.cancelled {
                    g.result = Some(res);
                }
                g.cancelled
            };
            if cancelled {
                let _ = std::fs::remove_dir_all(&staging);
            }
            wake(&waker);
        })
        .ok();
}

fn bundle_command(repo: &Path) -> Command {
    let mut cmd = Command::new("/bin/bash");
    cmd.arg(repo.join("scripts/bundle.sh"))
        .current_dir(repo)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("CARGO_TERM_COLOR", "never")
        .env("LOOM_BUILD_CHANNEL", "tot")
        .env("PATH", loom_engine::resolve::child_path_env());
    for k in ["CARGO_TARGET_DIR", "LOOM_BUILD_ROOT", "LOOM_TARGET_DIR"] {
        cmd.env_remove(k);
    }
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd
}

fn validate_and_stage_bundle(
    repo: &Path,
    last_stdout_line: Option<String>,
    staging: &Path,
    job: &Arc<Mutex<TotJob>>,
    waker: &Arc<Mutex<Option<rune::Waker>>>,
) -> Result<PathBuf, String> {
    let built_app = last_stdout_line
        .map(PathBuf::from)
        .filter(|p| p.is_dir() && p.join("Contents/Info.plist").is_file())
        .unwrap_or_else(|| repo.join("target/Loom.app"));
    if !built_app.is_dir() {
        return Err(format!("Built bundle not found at {}", built_app.display()));
    }
    let id = BuildIdentity::from_app_bundle(&built_app)
        .ok_or_else(|| format!("Missing Info.plist in {}", built_app.display()))?;
    if id.bundle_id.as_deref() != Some(EXPECTED_BUNDLE_ID) {
        return Err(format!("Built bundle has unexpected CFBundleIdentifier {:?} (expected {EXPECTED_BUNDLE_ID})", id.bundle_id));
    }
    {
        let mut g = job.lock().unwrap_or_else(|e| e.into_inner());
        g.pct = 90;
        g.step = format!("Staging to {}…", staging.display());
    }
    wake(waker);
    stage_bundle_copy(&built_app, staging, job)?;
    {
        let mut g = job.lock().unwrap_or_else(|e| e.into_inner());
        g.pct = 100;
        g.step = "Staged local ToT bundle.".to_owned();
    }
    Ok(staging.to_path_buf())
}

fn run_bundle_and_stage(
    repo: &Path,
    staging: &Path,
    job: &Arc<Mutex<TotJob>>,
    waker: &Arc<Mutex<Option<rune::Waker>>>,
) -> Result<PathBuf, String> {
    push_job_line(job, format!("$ cd {} && ./scripts/bundle.sh", repo.display()));
    let mut child = bundle_command(repo)
        .spawn()
        .map_err(|e| format!("Could not run scripts/bundle.sh: {e}"))?;
    job.lock().unwrap_or_else(|e| e.into_inner()).child_pgid = Some(child.id());

    let stderr = child.stderr.take().map(|e| {
        let (job, waker) = (job.clone(), waker.clone());
        std::thread::spawn(move || {
            for line in BufReader::new(e).lines().map_while(Result::ok) {
                update_build_progress(&job, &line);
                push_job_line(&job, line);
                wake(&waker);
            }
        })
    });
    let mut last_stdout_line = None;
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if !line.trim().is_empty() {
                last_stdout_line = Some(line.trim().to_owned());
            }
            update_build_progress(job, &line);
            push_job_line(job, line);
            wake(waker);
        }
    }
    if let Some(t) = stderr {
        let _ = t.join();
    }

    let status = child.wait().map_err(|e| format!("Waiting for scripts/bundle.sh failed: {e}"))?;
    {
        let mut g = job.lock().unwrap_or_else(|e| e.into_inner());
        g.child_pgid = None;
        if g.cancelled {
            return Err("Build canceled.".to_owned());
        }
    }
    if !status.success() {
        return Err(format!(
            "scripts/bundle.sh exited with code {}",
            status.code().map_or_else(|| "unknown".into(), |c| c.to_string())
        ));
    }
    validate_and_stage_bundle(repo, last_stdout_line, staging, job, waker)
}

fn update_build_progress(job: &Mutex<TotJob>, line: &str) {
    let trimmed = line.trim();
    let mut g = job.lock().unwrap_or_else(|e| e.into_inner());
    if trimmed.contains("Compiling loom-app") {
        g.pct = g.pct.max(48);
        g.step = "Compiling loom-app (release)…".to_owned();
    } else if trimmed.contains("Compiling loomctl") {
        g.pct = g.pct.max(68);
        g.step = "Compiling loomctl (release)…".to_owned();
    } else if trimmed.starts_with("Compiling ") {
        g.pct = (g.pct.max(14) + 1).min(46);
        let crate_name = trimmed.split_whitespace().nth(1).unwrap_or("crates");
        g.step = format!("Compiling {crate_name}…");
    } else if trimmed.starts_with("Finished ") {
        g.pct = g.pct.max(78);
        g.step = "Signing bundle with Apple Development identity…".to_owned();
    } else if trimmed.contains("codesign") || trimmed.contains("signed") {
        g.pct = g.pct.max(84);
        g.step = "Signing bundle with Apple Development identity…".to_owned();
    }
}

fn start_revert_release(s: &mut UiState) {
    let Some(loomctl) = crate::cli_install::bundled_loomctl() else {
        s.tot.phase = TotPhase::Failed {
            kind: TotAction::RevertRelease,
            headline: "Bundled loomctl not found next to this app.".to_owned(),
            excerpt: "Bundled loomctl was not found next to the running loom binary. Run `loomctl update --force` from Terminal.".to_owned(),
            error_loc: None,
            full_log: String::new(),
        };
        return;
    };
    let staging = match staging_path_for(&s.tot.app_path, s.tot.pid) {
        Ok(p) => p,
        Err(e) => {
            s.tot.phase = TotPhase::Failed {
                kind: TotAction::RevertRelease,
                headline: e.clone(),
                excerpt: e.clone(),
                error_loc: None,
                full_log: e,
            };
            return;
        }
    };

    let job: Arc<Mutex<TotJob>> = Arc::new(Mutex::new(TotJob {
        pct: 6,
        step: "Checking latest official release…".to_owned(),
        staging_path: Some(staging.clone()),
        ..Default::default()
    }));
    s.tot.job = job.clone();
    s.tot.phase = TotPhase::Reverting;
    s.tot.pct = 6;
    s.tot.step = "Checking latest official release…".to_owned();

    let app_path = s.tot.app_path.clone();
    let home = s.home.clone();
    let waker = s.waker.clone();

    std::thread::Builder::new()
        .name("loom-tot-revert".into())
        .spawn(move || {
            let res = run_revert_stage(&loomctl, &staging, &app_path, &home, &job, &waker);
            let cancelled = {
                let mut g = job.lock().unwrap_or_else(|e| e.into_inner());
                if !g.cancelled {
                    g.result = Some(res);
                }
                g.cancelled
            };
            if cancelled {
                let _ = std::fs::remove_dir_all(&staging);
            }
            wake(&waker);
        })
        .ok();
}

fn run_revert_stage(
    loomctl: &Path,
    staging: &Path,
    app_path: &Path,
    home: &Path,
    job: &Arc<Mutex<TotJob>>,
    waker: &Arc<Mutex<Option<rune::Waker>>>,
) -> Result<PathBuf, String> {
    let mut cmd = Command::new(loomctl);
    cmd.args(["update", "--force", "--stage-to"]).arg(staging).arg("--app").arg(app_path).arg("--home").arg(home)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .env("PATH", loom_engine::resolve::child_path_env());
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(|e| format!("Could not run loomctl update: {e}"))?;
    job.lock().unwrap_or_else(|e| e.into_inner()).child_pgid = Some(child.id());

    let stderr = child.stderr.take().map(|e| {
        let (job, waker) = (job.clone(), waker.clone());
        std::thread::spawn(move || {
            for line in BufReader::new(e).lines().map_while(Result::ok) {
                if let Some((phase, pct, detail)) = parse_stage_progress_line(&line) {
                    let mut g = job.lock().unwrap_or_else(|e| e.into_inner());
                    g.pct = pct;
                    g.step = detail;
                    if phase == "verified" || phase == "staged" {
                        g.sha256_verified = true;
                    }
                } else {
                    push_job_line(&job, line);
                }
                wake(&waker);
            }
        })
    });
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            push_job_line(job, line);
        }
    }
    if let Some(t) = stderr {
        let _ = t.join();
    }
    let status = child.wait().map_err(|e| format!("Waiting for loomctl update failed: {e}"))?;
    {
        let mut g = job.lock().unwrap_or_else(|e| e.into_inner());
        g.child_pgid = None;
        if g.cancelled {
            return Err("Revert canceled.".to_owned());
        }
    }
    if !status.success() {
        return Err("loomctl update failed while fetching the official release.".to_owned());
    }
    if !staging.is_dir() {
        return Err(format!("Staged release bundle missing at {}", staging.display()));
    }
    Ok(staging.to_path_buf())
}

fn start_restore_backup(s: &mut UiState) {
    let Some(backup_path) = s.tot.backup.as_ref().map(|b| b.path.clone()) else {
        s.toast("No pre-swap backup is available.");
        return;
    };
    let staging = match staging_path_for(&s.tot.app_path, s.tot.pid) {
        Ok(p) => p,
        Err(e) => {
            s.tot.phase = TotPhase::Failed {
                kind: TotAction::RestoreBackup,
                headline: e.clone(),
                excerpt: e.clone(),
                error_loc: None,
                full_log: e,
            };
            return;
        }
    };

    let job: Arc<Mutex<TotJob>> = Arc::new(Mutex::new(TotJob {
        pct: 25,
        step: "Staging pre-swap backup…".to_owned(),
        staging_path: Some(staging.clone()),
        ..Default::default()
    }));
    s.tot.job = job.clone();
    s.tot.phase = TotPhase::RestoringBackup;
    s.tot.pct = 25;
    s.tot.step = "Staging pre-swap backup…".to_owned();

    let waker = s.waker.clone();
    std::thread::Builder::new()
        .name("loom-tot-restore".into())
        .spawn(move || {
            let res = stage_bundle_copy(&backup_path, &staging, &job).map(|()| staging.clone());
            let cancelled = {
                let mut g = job.lock().unwrap_or_else(|e| e.into_inner());
                if !g.cancelled {
                    g.result = Some(res);
                }
                g.cancelled
            };
            if cancelled {
                let _ = std::fs::remove_dir_all(&staging);
            }
            wake(&waker);
        })
        .ok();
}

fn stage_bundle_copy(src: &Path, dst: &Path, job: &Arc<Mutex<TotJob>>) -> Result<(), String> {
    if job.lock().unwrap_or_else(|e| e.into_inner()).cancelled {
        return Err("Canceled.".to_owned());
    }
    let _ = std::fs::remove_dir_all(dst);
    let mut cmd = Command::new("/usr/bin/ditto");
    cmd.arg(src)
        .arg(dst)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let child = cmd.spawn().map_err(|e| format!("Could not run ditto: {e}"))?;
    {
        let mut g = job.lock().unwrap_or_else(|e| e.into_inner());
        if g.cancelled {
            loom_core::store::terminate_process_group(child.id());
        } else {
            g.child_pgid = Some(child.id());
        }
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("Waiting for ditto failed: {e}"))?;
    let cancelled = {
        let mut g = job.lock().unwrap_or_else(|e| e.into_inner());
        g.child_pgid = None;
        g.cancelled
    };
    if cancelled {
        let _ = std::fs::remove_dir_all(dst);
        return Err("Canceled.".to_owned());
    }
    if !out.status.success() {
        let _ = std::fs::remove_dir_all(dst);
        return Err(format!(
            "Could not stage bundle to {}: {}",
            dst.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let _ = Command::new("/usr/bin/xattr")
        .args(["-dr", "com.apple.quarantine"])
        .arg(dst)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    Ok(())
}

fn fail_swap(s: &mut UiState, kind: TotAction, staged_path: &Path, headline: String, excerpt: String, full_log: String) {
    let _ = std::fs::remove_dir_all(staged_path);
    s.tot.phase = TotPhase::Failed { kind, headline, excerpt, error_loc: None, full_log };
}

fn prepare_swapper_bin(s: &mut UiState, kind: TotAction, staged_path: &Path) -> Option<PathBuf> {
    if let Err(e) = validate_bundle_id(staged_path, true).and_then(|()| validate_bundle_id(&s.tot.app_path, false)) {
        fail_swap(s, kind, staged_path, e.clone(), e.clone(), e);
        return None;
    }
    let source_loomctl = crate::cli_install::bundled_loomctl().or_else(|| {
        let candidate = staged_path.join("Contents/MacOS/loomctl");
        candidate.is_file().then_some(candidate)
    });
    let Some(source_loomctl) = source_loomctl else {
        fail_swap(s, kind, staged_path, "Could not find loomctl to perform the swap.".into(), "Neither the running bundle nor the staged bundle contains Contents/MacOS/loomctl.".into(), String::new());
        return None;
    };
    let swapper_bin = std::env::temp_dir().join(format!("loomctl-swap-{}", s.tot.pid));
    if let Err(e) = std::fs::copy(&source_loomctl, &swapper_bin) {
        fail_swap(s, kind, staged_path, format!("Could not prepare detached swapper: {e}"), format!("Copying {} to {} failed: {e}", source_loomctl.display(), swapper_bin.display()), String::new());
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&swapper_bin, std::fs::Permissions::from_mode(0o700));
    }
    Some(swapper_bin)
}

/// Spawn detached `loomctl swap` in its own process group, then call `tx.quit()`.
fn handoff_to_swapper(s: &mut UiState, kind: TotAction, staged_path: PathBuf, tx: &mut Tx) {
    let Some(swapper_bin) = prepare_swapper_bin(s, kind, &staged_path) else {
        return;
    };
    let log_file = std::fs::File::create(std::env::temp_dir().join("loom-tot-swap.log")).ok();
    let mut cmd = Command::new(&swapper_bin);
    cmd.arg("swap")
        .arg("--wait-pid").arg(s.tot.pid.to_string())
        .arg("--staged").arg(&staged_path)
        .arg("--app").arg(&s.tot.app_path)
        .arg("--home").arg(&s.home)
        .stdin(Stdio::null())
        .stdout(log_file.as_ref().and_then(|f| f.try_clone().ok()).map_or(Stdio::null(), Stdio::from))
        .stderr(log_file.map_or(Stdio::null(), Stdio::from));
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    match cmd.spawn() {
        Ok(_) => {
            s.tot.phase = TotPhase::Swapping;
            s.tot.step = "Quitting Loom to complete atomic swap…".to_owned();
            s.window.quit_confirmed = true;
            tx.quit();
        }
        Err(e) => fail_swap(s, kind, &staged_path, format!("Could not start detached swapper: {e}"), format!("{e}"), String::new()),
    }
}

fn poll_tot_probes(s: &mut UiState, clock: f64, before: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    if !s.harness.fixture && let Some(until) = s.tot.receipt_poll_until {
        if clock >= until {
            s.tot.receipt_poll_until = None;
        } else {
            if (clock.floor() != before.floor() || clock == 0.0) && try_consume_receipt(s) {
                changed = true;
            }
            if s.tot.receipt_poll_until.is_some() {
                tx.wake_at(clock.floor() + 1.0);
            }
        }
    }
    if !s.harness.fixture && s.screen == crate::state::Screen::LoomSettings {
        let current_cfg_path = s.app_settings.as_ref().and_then(|a| a.cfg.tot_repo_path.clone());
        if s.tot.probed_cfg != ProbeCache::Probed(current_cfg_path) {
            refresh_async(s);
        }
    }
    if let Some((repo, backup)) = s.tot.probe_slot.lock().unwrap_or_else(|e| e.into_inner()).take()
        && (s.tot.repo_probe != repo || s.tot.backup != backup)
    {
        s.tot.repo_probe = repo;
        s.tot.backup = backup;
        changed = true;
    }
    changed
}

fn finish_tot_job(s: &mut UiState, kind: TotAction, res: Result<PathBuf, String>, tx: &mut Tx) {
    match res {
        Ok(staged_path) => {
            let busy = !active_threads(s).is_empty() || !crate::terminal::busy_sessions(s).is_empty();
            if busy && !s.tot.approved {
                s.tot.phase = TotPhase::StagedWaitingConfirm { kind, staged_path };
                s.confirm = Some(Confirm::TotSwap { kind });
            } else {
                handoff_to_swapper(s, kind, staged_path, tx);
            }
        }
        Err(reason) => {
            let lines = s.tot.log_lines.clone();
            let excerpt = if lines.is_empty() { reason.clone() } else { crate::devbuild::excerpt(&lines) };
            let error_loc = crate::devbuild::error_location(&lines);
            let headline = lines.iter().find(|l| l.starts_with("error")).map(|l| l.trim().to_owned()).unwrap_or(reason);
            s.tot.phase = TotPhase::Failed { kind, headline, excerpt, error_loc, full_log: lines.join("\n") };
        }
    }
}

/// `bridge::poll` hook: drain async probes, tick elapsed seconds, and advance Phase 1 → Phase 2.
pub fn tick(s: &mut UiState, clock: f64, before: f64, tx: &mut Tx) -> bool {
    let mut changed = poll_tot_probes(s, clock, before, tx);
    let running_kind = match s.tot.phase {
        TotPhase::Building => Some(TotAction::BuildTot),
        TotPhase::Reverting => Some(TotAction::RevertRelease),
        TotPhase::RestoringBackup => Some(TotAction::RestoreBackup),
        TotPhase::StandingBy | TotPhase::StagedWaitingConfirm { .. } | TotPhase::Swapping | TotPhase::Failed { .. } => None,
    };
    let Some(kind) = running_kind else { return changed };
    if s.harness.fixture {
        return changed;
    }
    tx.wake_at(clock.floor() + 1.0);
    if clock.floor() != before.floor() {
        changed = true;
    }
    let (pct, step, sha_ok, lines_snapshot, done) = {
        let mut g = s.tot.job.lock().unwrap_or_else(|e| e.into_inner());
        let done = g.result.take();
        let lines = (g.lines.len() != s.tot.log_lines.len() || done.is_some()).then(|| g.lines.clone());
        (g.pct, g.step.clone(), g.sha256_verified, lines, done)
    };
    if s.tot.pct != pct || s.tot.step != step || s.tot.sha256_verified != sha_ok {
        s.tot.pct = pct;
        s.tot.step = step;
        s.tot.sha256_verified = sha_ok;
        changed = true;
    }
    if let Some(lines) = lines_snapshot {
        s.tot.log_lines = lines;
        changed = true;
    }
    if let Some(res) = done {
        finish_tot_job(s, kind, res, tx);
        return true;
    }
    changed
}

/// Parse `LOOM_STAGE_PROGRESS phase=<phase> pct=<u8> detail=<rest>`.
pub fn parse_stage_progress_line(line: &str) -> Option<(String, u8, String)> {
    let rest = line.strip_prefix("LOOM_STAGE_PROGRESS ")?;
    let (phase_part, rest) = rest.split_once(' ')?;
    let phase = phase_part.strip_prefix("phase=")?.to_owned();
    let (pct_part, rest) = rest.split_once(' ')?;
    let pct: u8 = pct_part.strip_prefix("pct=")?.parse().ok()?;
    let detail = rest.strip_prefix("detail=")?.to_owned();
    Some((phase, pct.min(100), detail))
}

/// Format byte sizes compactly for backup metadata (e.g. `41.8 MiB`).
pub fn format_bytes_short(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn push_job_line(job: &Mutex<TotJob>, line: String) {
    let mut g = job.lock().unwrap_or_else(|e| e.into_inner());
    g.lines.push(line);
    let over = g.lines.len().saturating_sub(KEEP_LINES);
    g.lines.drain(..over);
}

fn wake(waker: &Mutex<Option<rune::Waker>>) {
    let w = waker.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(w) = w {
        w();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("loom-totbuild-test-{}-{name}-{nonce}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_fake_checkout(dir: &Path) {
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/loom-app\", \"crates/loomctl\"]\n",
        )
        .unwrap();
        std::fs::write(dir.join("scripts/bundle.sh"), "#!/bin/bash\n# dev.loom.app\nexit 0\n").unwrap();
    }

    #[test]
    fn repo_auto_detection_precedence_configured_then_project_then_developer() {
        let dir = make_temp_dir("detect");
        let fake_home = dir.join("home");
        let dev_loom = fake_home.join("Developer/loom");
        let proj_loom = dir.join("proj-loom");
        let non_loom = dir.join("other-proj");
        make_fake_checkout(&dev_loom);
        make_fake_checkout(&proj_loom);
        std::fs::create_dir_all(&non_loom).unwrap();

        // 1. Explicit config wins (and expands ~/).
        let (p, src) = resolve_repo_candidate(Some("~/Developer/loom"), std::slice::from_ref(&proj_loom), Some(&fake_home)).unwrap();
        assert_eq!((p, src), (dev_loom.clone(), RepoSource::Configured));

        // 2. Open Loom project wins over ~/Developer/loom when config is unset.
        let (p, src) = resolve_repo_candidate(None, &[non_loom.clone(), proj_loom.clone()], Some(&fake_home)).unwrap();
        assert_eq!((p, src), (proj_loom.clone(), RepoSource::OpenProject));

        // 3. Falls back to ~/Developer/loom when no open project is a Loom checkout.
        let (p, src) = resolve_repo_candidate(None, &[non_loom], Some(&fake_home)).unwrap();
        assert_eq!((p, src), (dev_loom, RepoSource::DefaultDeveloper));

        // 4. Unrelated Rust repo with a dummy scripts/bundle.sh is rejected by is_loom_checkout.
        let other_rust = dir.join("other-rust");
        std::fs::create_dir_all(other_rust.join("scripts")).unwrap();
        std::fs::write(other_rust.join("Cargo.toml"), "[package]\nname = \"other\"\n").unwrap();
        std::fs::write(other_rust.join("scripts/bundle.sh"), "#!/bin/bash\nexit 0\n").unwrap();
        assert!(!is_loom_checkout(&other_rust));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_stage_progress_lines() {
        let (phase, pct, detail) = parse_stage_progress_line(
            "LOOM_STAGE_PROGRESS phase=verified pct=75 detail=Verified SHA-256 · Mounting Loom-0.10.0.dmg…",
        )
        .unwrap();
        assert_eq!(phase, "verified");
        assert_eq!(pct, 75);
        assert_eq!(detail, "Verified SHA-256 · Mounting Loom-0.10.0.dmg…");
        assert_eq!(parse_stage_progress_line("plain stderr line"), None);
    }

    #[test]
    fn failed_bundle_script_leaves_installed_app_untouched() {
        let dir = make_temp_dir("fail-iso");
        let repo = dir.join("repo");
        let apps = dir.join("Apps");
        std::fs::create_dir_all(repo.join("scripts")).unwrap();
        std::fs::create_dir_all(&apps).unwrap();

        std::fs::write(repo.join("Cargo.toml"), "[workspace]\n").unwrap();
        std::fs::write(
            repo.join("scripts/bundle.sh"),
            "#!/bin/bash\necho 'error[E0425]: cannot find value `x` in this scope' >&2\necho ' --> crates/loom-app/src/lib.rs:10:5' >&2\nexit 1\n",
        )
        .unwrap();

        let installed = apps.join("Loom.app");
        std::fs::create_dir_all(installed.join("Contents")).unwrap();
        std::fs::write(installed.join("Contents/marker.txt"), "untouched-release").unwrap();

        let staging = apps.join(".Loom.app.staging.999");
        let job: Arc<Mutex<TotJob>> = Arc::default();
        let waker: Arc<Mutex<Option<rune::Waker>>> = Arc::default();

        let err = run_bundle_and_stage(&repo, &staging, &job, &waker).unwrap_err();
        assert!(err.contains("exited with code 1"), "{err}");
        assert!(!staging.exists(), "failed build must not stage an app");
        assert_eq!(
            std::fs::read_to_string(installed.join("Contents/marker.txt")).unwrap(),
            "untouched-release",
            "installed Loom.app must remain untouched on build failure"
        );
        let lines = job.lock().unwrap_or_else(|e| e.into_inner()).lines.clone();
        assert!(crate::devbuild::excerpt(&lines).contains("error[E0425]"));
        assert_eq!(
            crate::devbuild::error_location(&lines).as_deref(),
            Some("crates/loom-app/src/lib.rs:10:5")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_bundle_id_refuses_a_foreign_bundle_and_missing_staged() {
        let dir = make_temp_dir("bundle-id-check");
        let missing = dir.join("Missing.app");
        validate_bundle_id(&missing, false).unwrap();
        validate_bundle_id(&missing, true).unwrap_err();

        let foreign = dir.join("OtherLoom.app");
        std::fs::create_dir_all(foreign.join("Contents")).unwrap();
        std::fs::write(
            foreign.join("Contents/Info.plist"),
            "<plist><dict><key>CFBundleIdentifier</key><string>com.example.other.Loom</string></dict></plist>",
        )
        .unwrap();
        let err = validate_bundle_id(&foreign, false).unwrap_err();
        assert!(err.contains("com.example.other.Loom"), "{err}");

        let good = dir.join("Loom.app");
        std::fs::create_dir_all(good.join("Contents")).unwrap();
        std::fs::write(
            good.join("Contents/Info.plist"),
            "<plist><dict><key>CFBundleIdentifier</key><string>dev.loom.app</string></dict></plist>",
        )
        .unwrap();
        validate_bundle_id(&good, true).unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }
}
