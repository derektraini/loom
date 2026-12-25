//! `loomctl swap --wait-pid <pid> --staged <path> --app <path> --home <dir>`:
//! detached Phase 2 atomic swapper for Local ToT builds, Release reverts, and pre-swap backup
//! restores.
//!
//! Runs in its own process group after Loom calls `tx.quit()`:
//! 1. Validates `CFBundleIdentifier == dev.loom.app` on both `--staged` and `--app` (refusing
//!    any other app's bundle).
//! 2. Waits for `--wait-pid` to exit cleanly so the old Hub releases `hub.lock`.
//! 3. Atomically swaps `--app` with `--staged` on APFS while retaining a same-volume backup.
//! 4. Relaunches via `open -a <app>` and verifies startup health for up to 15 s via `<home>/hub.lock`
//!    or (for older release bundles that predate `hub.lock`) a steady live process at
//!    `<app>/Contents/MacOS/loom`.
//! 5. If healthy, archives 1 pre-swap backup to `<home>/backups/Loom.app.prev` and writes a
//!    `Swapped` receipt to `<home>/tot-swap-result.json`.
//! 6. If launch fails or crashes before healthy, terminates any lingering process from the
//!    swapped-in bundle, atomically restores the pre-swap backup, relaunches the best available
//!    Loom bundle, and always writes a `RolledBack` or `Failed` receipt to
//!    `<home>/tot-swap-result.json`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use loom_core::build_identity::{
    BuildChannel, BuildIdentity, DEFAULT_APP_PATH, SwapOutcome, SwapResult, backup_app_path,
    write_swap_result,
};
use loom_core::store::{default_home, hub_lock_holder_pid, pid_alive, signal_pid};

use crate::args::Args;
use crate::cmd::update::{
    clear_quarantine, copy_app_bundle, inspect_installed_app, loom_pids_u32, relaunch_loom,
    swap_app_bundle_keep_backup,
};

const DEFAULT_WAIT_TIMEOUT_SECS: u64 = 20;
const DEFAULT_HEALTH_TIMEOUT_SECS: u64 = 15;
const DEFAULT_SETTLE_MS: u64 = 1500;
const POLL_INTERVAL: Duration = Duration::from_millis(100);
const TERM_GRACE: Duration = Duration::from_secs(5);
const KILL_GRACE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub(crate) struct SwapOptions {
    pub wait_pid: u32,
    pub staged: PathBuf,
    pub app_path: PathBuf,
    pub home: PathBuf,
    pub wait_timeout: Duration,
    pub health_timeout: Duration,
    pub settle: Duration,
    pub json: bool,
}

/// OS interaction boundary for [`execute_swap`], allowing deterministic tests without launching
/// real macOS windows or killing unrelated host processes.
pub(crate) trait SwapEnv {
    fn launch(&mut self, app_path: &Path) -> Result<()>;
    /// Live PIDs currently executing `<app_path>/Contents/MacOS/loom`.
    fn running_pids(&mut self, app_path: &Path) -> Vec<u32>;
    /// Stop lingering processes from the swapped-in bundle before restoring backup.
    fn terminate_pids(&mut self, pids: &[u32]);
    /// Atomically replace an unhealthy `target` with `temp_backup`.
    fn restore_backup(
        &mut self,
        temp_backup: &Path,
        target: &Path,
        parent_dir: &Path,
        pid: u32,
    ) -> Result<()> {
        restore_backup_atomic(temp_backup, target, parent_dir, pid)
    }
}

struct OsSwapEnv;

impl SwapEnv for OsSwapEnv {
    fn launch(&mut self, app_path: &Path) -> Result<()> {
        relaunch_loom(app_path)
    }

    fn running_pids(&mut self, app_path: &Path) -> Vec<u32> {
        loom_pids_u32(app_path)
    }

    fn terminate_pids(&mut self, pids: &[u32]) {
        if pids.is_empty() {
            return;
        }
        for &pid in pids {
            signal_pid(pid, false);
        }
        let term_deadline = Instant::now() + TERM_GRACE;
        while Instant::now() < term_deadline && pids.iter().any(|&p| pid_alive(p)) {
            std::thread::sleep(POLL_INTERVAL);
        }
        let stubborn: Vec<u32> = pids.iter().copied().filter(|&p| pid_alive(p)).collect();
        if !stubborn.is_empty() {
            for &pid in &stubborn {
                signal_pid(pid, true);
            }
            let kill_deadline = Instant::now() + KILL_GRACE;
            while Instant::now() < kill_deadline && stubborn.iter().any(|&p| pid_alive(p)) {
                std::thread::sleep(POLL_INTERVAL);
            }
        }
    }
}

/// RAII cleanup that unlinks a temporary `$TMPDIR/loomctl-swap-<pid>` copy created by
/// `totbuild::handoff_to_swapper` when this detached swapper exits.
struct TempSelfCleanup;

impl Drop for TempSelfCleanup {
    fn drop(&mut self) {
        if let Ok(exe) = std::env::current_exe()
            && is_temp_swapper_copy(&exe)
        {
            let _ = fs::remove_file(&exe);
        }
    }
}

fn is_temp_swapper_copy(exe: &Path) -> bool {
    let Some(name) = exe.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if !name.starts_with("loomctl-swap-") {
        return false;
    }
    let tmp = std::env::temp_dir();
    let exe_canon = exe.parent().and_then(|p| p.canonicalize().ok());
    let tmp_canon = tmp.canonicalize().ok();
    exe.parent() == Some(tmp.as_path()) || (exe_canon.is_some() && exe_canon == tmp_canon)
}

pub fn run(args: &mut Args) -> Result<i32> {
    let _self_cleanup = TempSelfCleanup;
    let opts = parse_options(args)?;
    let mut env = OsSwapEnv;
    let result = execute_swap(&opts, &mut env)?;
    if opts.json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else {
        println!("{}", result.message);
        if let Some(detail) = &result.detail {
            eprintln!("{detail}");
        }
    }
    Ok(if result.outcome == SwapOutcome::Swapped { 0 } else { 1 })
}

fn parse_options(args: &mut Args) -> Result<SwapOptions> {
    let wait_pid: u32 = args
        .opt("--wait-pid")?
        .ok_or_else(|| anyhow!("--wait-pid <pid> is required"))?
        .parse()
        .context("invalid --wait-pid (expected positive integer PID)")?;
    let staged = PathBuf::from(
        args.opt("--staged")?
            .ok_or_else(|| anyhow!("--staged <path> is required"))?,
    );
    let app_path = match args.opt("--app")? {
        Some(p) => PathBuf::from(p),
        None => PathBuf::from(DEFAULT_APP_PATH),
    };
    let home = match args.opt("--home")? {
        Some(p) => PathBuf::from(p),
        None => default_home(),
    };
    let wait_timeout_secs: u64 = match args.opt("--wait-timeout-secs")? {
        Some(v) => v.parse().context("invalid --wait-timeout-secs")?,
        None => DEFAULT_WAIT_TIMEOUT_SECS,
    };
    let health_timeout_secs: u64 = match args.opt("--health-timeout-secs")? {
        Some(v) => v.parse().context("invalid --health-timeout-secs")?,
        None => DEFAULT_HEALTH_TIMEOUT_SECS,
    };
    let settle_ms: u64 = match args.opt("--settle-ms")? {
        Some(v) => v.parse().context("invalid --settle-ms")?,
        None => DEFAULT_SETTLE_MS,
    };
    let json = args.flag("--json");
    let rest = std::mem::replace(args, Args::new(Vec::new())).positionals()?;
    if !rest.is_empty() {
        bail!("unexpected positional argument(s): {}", rest.join(" "));
    }
    Ok(SwapOptions {
        wait_pid,
        staged,
        app_path,
        home,
        wait_timeout: Duration::from_secs(wait_timeout_secs),
        health_timeout: Duration::from_secs(health_timeout_secs),
        settle: Duration::from_millis(settle_ms),
        json,
    })
}

fn preflight_stage(opts: &SwapOptions, pid: u32) -> Result<(BuildIdentity, PathBuf, PathBuf, bool)> {
    if !opts.staged.is_dir() {
        bail!("staged bundle does not exist: {}", opts.staged.display());
    }
    let staged_ver = inspect_installed_app(&opts.staged)
        .with_context(|| format!("validating staged bundle {}", opts.staged.display()))?
        .ok_or_else(|| anyhow!("staged bundle missing: {}", opts.staged.display()))?;
    let staged_id = BuildIdentity::from_app_bundle(&opts.staged).unwrap_or_else(|| BuildIdentity {
        version: staged_ver.to_string(),
        ..Default::default()
    });

    // Enforce dev.loom.app guard on existing target bundle (refusing any other app's bundle).
    let _existing_ver = inspect_installed_app(&opts.app_path)?;

    let parent_dir = opts
        .app_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| anyhow!("invalid app path: {}", opts.app_path.display()))?
        .to_path_buf();
    if !parent_dir.is_dir() {
        bail!("target directory does not exist: {}", parent_dir.display());
    }

    // Ensure staging lives in `parent_dir` for an atomic same-volume APFS rename.
    let mut created_sibling_stage = false;
    let sibling_staging = if opts.staged.parent() == Some(parent_dir.as_path()) {
        opts.staged.clone()
    } else {
        let dest = parent_dir.join(format!(".Loom.app.staging.{pid}"));
        let _ = fs::remove_dir_all(&dest);
        copy_app_bundle(&opts.staged, &dest)?;
        clear_quarantine(&dest);
        created_sibling_stage = true;
        dest
    };

    Ok((staged_id, parent_dir, sibling_staging, created_sibling_stage))
}

fn cleanup_ephemeral_stage(created_sibling_stage: bool, sibling_staging: &Path) {
    if created_sibling_stage || is_ephemeral_staging(sibling_staging) {
        let _ = fs::remove_dir_all(sibling_staging);
    }
}

fn finish_healthy_swap(
    opts: &SwapOptions,
    staged_id: BuildIdentity,
    temp_backup: &Path,
    had_backup: bool,
) -> SwapResult {
    // Healthy: archive 1 pre-swap backup to $LOOM_HOME/backups/Loom.app.prev.
    let mut backup_available = backup_app_path(&opts.home).is_dir();
    let mut archive_note = None;
    if had_backup && temp_backup.is_dir() {
        match archive_backup(temp_backup, &opts.home) {
            Ok(()) => backup_available = true,
            Err(e) => {
                let _ = fs::remove_dir_all(temp_backup);
                archive_note = Some(format!("warning: could not archive pre-swap backup: {e:#}"));
            }
        }
    }
    let message = match staged_id.channel {
        BuildChannel::Tot => match &staged_id.sha {
            Some(sha) => format!("Swapped to Local ToT ({sha})."),
            None => format!("Swapped to Local ToT ({}).", staged_id.version),
        },
        BuildChannel::Release => format!("Swapped to Loom {} (Official Release).", staged_id.version),
    };
    let res = SwapResult {
        outcome: SwapOutcome::Swapped,
        message,
        detail: archive_note,
        target_channel: Some(staged_id.channel),
        target_sha: staged_id.sha,
        target_version: Some(staged_id.version),
        backup_available,
        ts: loom_core::now(),
    };
    let _ = write_swap_result(&opts.home, &res);
    res
}

fn rollback_unhealthy_swap(
    opts: &SwapOptions,
    staged_id: BuildIdentity,
    temp_backup: &Path,
    had_backup: bool,
    reason: String,
    env: &mut dyn SwapEnv,
) -> SwapResult {
    // Unhealthy: terminate any lingering swapped-in process BEFORE restoring backup and
    // relaunching so two hubs never contend on one LOOM_HOME.
    stop_swapped_in_processes(&opts.home, &opts.app_path, opts.wait_pid, env);
    let Some(parent_dir) = temp_backup.parent().filter(|_| had_backup && temp_backup.is_dir()) else {
        return fail_post_quit(
            opts,
            &staged_id,
            temp_backup,
            "New Loom build failed to start and no pre-swap backup was available.",
            reason,
            RelaunchPriority::BackupFirst,
            env,
        );
    };
    match env.restore_backup(temp_backup, &opts.app_path, parent_dir, std::process::id()) {
        Ok(()) => {
            // Write receipt BEFORE relaunching so the restored Loom reads it immediately on startup.
            let mut res = SwapResult {
                outcome: SwapOutcome::RolledBack,
                message: "New Loom build failed to start. Loom restored the previous build.".into(),
                detail: Some(reason.clone()),
                target_channel: Some(staged_id.channel),
                target_sha: staged_id.sha,
                target_version: Some(staged_id.version),
                backup_available: backup_app_path(&opts.home).is_dir(),
                ts: loom_core::now(),
            };
            let _ = write_swap_result(&opts.home, &res);
            if let Err(e) = env.launch(&opts.app_path) {
                res.detail = Some(format!("{reason}. Relaunching the restored app also failed: {e:#}"));
                let _ = write_swap_result(&opts.home, &res);
            }
            res
        }
        Err(restore_err) => fail_post_quit(
            opts,
            &staged_id,
            temp_backup,
            "New Loom build failed to start and restoring the pre-swap backup also failed.",
            format!("{reason}. Rollback failed: {restore_err:#}"),
            RelaunchPriority::BackupFirst,
            env,
        ),
    }
}

fn abort_wait_timeout(opts: &SwapOptions, staged_id: &BuildIdentity) -> SwapResult {
    let res = SwapResult {
        outcome: SwapOutcome::Failed,
        message: format!(
            "Loom (pid {}) did not quit within {}s. Swap aborted without modifying {}.",
            opts.wait_pid,
            opts.wait_timeout.as_secs(),
            opts.app_path.display()
        ),
        detail: None,
        target_channel: Some(staged_id.channel),
        target_sha: staged_id.sha.clone(),
        target_version: Some(staged_id.version.clone()),
        backup_available: backup_app_path(&opts.home).is_dir(),
        ts: loom_core::now(),
    };
    let _ = write_swap_result(&opts.home, &res);
    res
}

/// Core detached swap pipeline, parameterized by [`SwapEnv`] so tests can verify atomic rename,
/// `hub.lock` + lock-less process health checks, lingering-process termination, post-quit error
/// recovery, and crash auto-rollback deterministically.
pub(crate) fn execute_swap(opts: &SwapOptions, env: &mut dyn SwapEnv) -> Result<SwapResult> {
    let pid = std::process::id();

    // 1. Pre-flight bundle ID guards & staging validation.
    let (staged_id, parent_dir, sibling_staging, created_sibling_stage) = match preflight_stage(opts, pid) {
        Ok(v) => v,
        Err(err) => {
            if opts.wait_pid != 0 {
                let _ = wait_for_exit(opts.wait_pid, opts.wait_timeout);
                let fallback_id = BuildIdentity::from_app_bundle(&opts.staged).unwrap_or_default();
                return Ok(fail_post_quit(opts, &fallback_id, Path::new(""), "Swap aborted during pre-flight validation. Relaunching installed Loom.", format!("{err:#}"), RelaunchPriority::InstalledFirst, env));
            }
            return Err(err);
        }
    };

    // 2. Wait for the previous Loom process to exit cleanly so it releases hub.lock.
    if opts.wait_pid != 0 && !wait_for_exit(opts.wait_pid, opts.wait_timeout) {
        cleanup_ephemeral_stage(created_sibling_stage, &sibling_staging);
        return Ok(abort_wait_timeout(opts, &staged_id));
    }

    // --- POST-QUIT PHASE ---
    // Old Loom has exited. From here on, NEVER bail via `?`: every error path MUST write a
    // `tot-swap-result.json` receipt and attempt to relaunch the best available bundle.
    let temp_backup = parent_dir.join(format!(".Loom.app.prev.{pid}"));
    let _ = fs::remove_dir_all(&temp_backup);

    // 3. Re-verify target bundle ID guard and perform atomic APFS swap.
    if let Err(err) = inspect_installed_app(&opts.app_path) {
        cleanup_ephemeral_stage(created_sibling_stage, &sibling_staging);
        return Ok(fail_post_quit(opts, &staged_id, &temp_backup, "Swap aborted after quit because target bundle validation failed.", format!("{err:#}"), RelaunchPriority::InstalledFirst, env));
    }
    let had_backup = match swap_app_bundle_keep_backup(&sibling_staging, &opts.app_path, &temp_backup) {
        Ok(b) => b,
        Err(err) => {
            if !opts.app_path.exists() && temp_backup.exists() {
                let _ = fs::rename(&temp_backup, &opts.app_path);
            }
            cleanup_ephemeral_stage(created_sibling_stage, &sibling_staging);
            return Ok(fail_post_quit(opts, &staged_id, &temp_backup, "Atomic bundle swap failed after Loom quit. Relaunching previous Loom.", format!("{err:#}"), RelaunchPriority::InstalledFirst, env));
        }
    };

    // 4. Relaunch and health-check up to `health_timeout`.
    let health_mode = if staged_id.expects_hub_lock() { HealthMode::RequireHubLock } else { HealthMode::HubLockOrLiveProcess };
    let health_err = match env.launch(&opts.app_path) {
        Ok(()) => wait_for_healthy_app(&opts.home, &opts.app_path, opts.wait_pid, opts.health_timeout, opts.settle, health_mode, env).err(),
        Err(e) => Some(format!("relaunch failed: {e:#}")),
    };
    match health_err {
        None => Ok(finish_healthy_swap(opts, staged_id, &temp_backup, had_backup)),
        Some(reason) => Ok(rollback_unhealthy_swap(opts, staged_id, &temp_backup, had_backup, reason, env)),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RelaunchPriority {
    /// Target `app_path` was never proven unhealthy (pre-wait or rename error): prefer `app_path`.
    InstalledFirst,
    /// Target `app_path` already failed health check: prefer `temp_backup` or archived backup over
    /// the known-bad `app_path`.
    BackupFirst,
}

/// Write a `Failed` receipt and attempt to relaunch the best available `dev.loom.app` bundle after
/// a swap or rollback error so the user is never left with Loom closed and silent.
fn fail_post_quit(
    opts: &SwapOptions,
    staged_id: &BuildIdentity,
    temp_backup: &Path,
    message: &str,
    mut detail: String,
    priority: RelaunchPriority,
    env: &mut dyn SwapEnv,
) -> SwapResult {
    let archived = backup_app_path(&opts.home);
    let order = match priority {
        RelaunchPriority::InstalledFirst => [opts.app_path.as_path(), temp_backup, archived.as_path()],
        RelaunchPriority::BackupFirst => [temp_backup, archived.as_path(), opts.app_path.as_path()],
    };
    let best = order
        .into_iter()
        .find(|p| p.is_dir() && inspect_installed_app(p).is_ok());

    if best.is_none() {
        detail.push_str("; no runnable dev.loom.app bundle remained to relaunch");
    }

    // Write receipt BEFORE relaunching so the reopened Loom sees it immediately on startup.
    let mut res = SwapResult {
        outcome: SwapOutcome::Failed,
        message: message.to_owned(),
        detail: Some(detail.clone()),
        target_channel: Some(staged_id.channel),
        target_sha: staged_id.sha.clone(),
        target_version: Some(staged_id.version.clone()),
        backup_available: archived.is_dir(),
        ts: loom_core::now(),
    };
    let _ = write_swap_result(&opts.home, &res);

    if let Some(bundle) = best
        && let Err(e) = env.launch(bundle)
    {
        detail.push_str(&format!("; relaunching {} failed: {e:#}", bundle.display()));
        res.detail = Some(detail);
        let _ = write_swap_result(&opts.home, &res);
    }
    res
}

/// Find and stop any process running from the swapped-in bundle (or holding `hub.lock`) before
/// restoring the pre-swap backup and relaunching.
fn stop_swapped_in_processes(home: &Path, app_path: &Path, old_pid: u32, env: &mut dyn SwapEnv) {
    let self_pid = std::process::id();
    let mut pids: Vec<u32> = env
        .running_pids(app_path)
        .into_iter()
        .filter(|&p| p != 0 && p != old_pid && p != self_pid)
        .collect();
    if let Some(lock_pid) = hub_lock_holder_pid(home)
        && lock_pid != old_pid
        && lock_pid != self_pid
        && !pids.contains(&lock_pid)
    {
        pids.push(lock_pid);
    }
    if !pids.is_empty() {
        env.terminate_pids(&pids);
    }
}

fn is_ephemeral_staging(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with(".Loom.app.staging."))
}

fn wait_for_exit(pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if !pid_alive(pid) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HealthMode {
    /// Target bundle supports `hub.lock` (all ToT builds and future releases): require `<home>/hub.lock`.
    RequireHubLock,
    /// Legacy pre-`hub.lock` official release (absent `LOOM_BUILD_CHANNEL`): accept `hub.lock` or a
    /// steady live process running from `<app_path>/Contents/MacOS/loom`.
    HubLockOrLiveProcess,
}

/// Poll for a healthy launched Loom instance (distinct from `old_pid`) and verify it stays alive
/// across `settle`.
fn wait_for_healthy_app(
    home: &Path,
    app_path: &Path,
    old_pid: u32,
    timeout: Duration,
    settle: Duration,
    mode: HealthMode,
    env: &mut dyn SwapEnv,
) -> std::result::Result<u32, String> {
    let self_pid = std::process::id();
    let deadline = Instant::now() + timeout;
    let mut observed: Option<(u32, Instant)> = None;
    loop {
        let holder = match mode {
            HealthMode::RequireHubLock => hub_lock_holder_pid(home).filter(|&p| p != old_pid),
            HealthMode::HubLockOrLiveProcess => hub_lock_holder_pid(home)
                .filter(|&p| p != old_pid)
                .or_else(|| {
                    env.running_pids(app_path)
                        .into_iter()
                        .find(|&p| p != 0 && p != old_pid && p != self_pid)
                }),
        };

        match (observed, holder) {
            (None, Some(new_pid)) => {
                if settle.is_zero() {
                    return Ok(new_pid);
                }
                observed = Some((new_pid, Instant::now()));
            }
            (Some((prev_pid, since)), Some(cur_pid)) if cur_pid == prev_pid => {
                if since.elapsed() >= settle {
                    return Ok(cur_pid);
                }
            }
            (Some(_), Some(cur_pid)) => {
                observed = Some((cur_pid, Instant::now()));
            }
            (Some((prev_pid, _)), None) => {
                return Err(format!(
                    "new Loom (pid {prev_pid}) exited before completing startup health check"
                ));
            }
            (None, None) => {}
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "new Loom did not acquire {} or stay alive at {} within {}s",
                loom_core::store::hub_lock_path(home).display(),
                app_path.display(),
                timeout.as_secs()
            ));
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Move `temp_backup` into `$LOOM_HOME/backups/Loom.app.prev` (single-slot retention).
/// Uses atomic `rename` on the same volume and falls back to `ditto` + cleanup across volumes.
fn archive_backup(temp_backup: &Path, home: &Path) -> Result<()> {
    let dest = backup_app_path(home);
    let backups_dir = dest
        .parent()
        .ok_or_else(|| anyhow!("invalid backup path {}", dest.display()))?;
    fs::create_dir_all(backups_dir)
        .with_context(|| format!("creating backups directory {}", backups_dir.display()))?;

    let old = backups_dir.join(format!(".Loom.app.prev.old.{}", std::process::id()));
    let _ = fs::remove_dir_all(&old);
    if dest.exists() {
        fs::rename(&dest, &old)
            .with_context(|| format!("rotating previous backup {}", dest.display()))?;
    }

    let moved = match fs::rename(temp_backup, &dest) {
        Ok(()) => Ok(()),
        Err(_) => {
            // Cross-device rename (EXDEV): copy via ditto and remove temp backup.
            copy_app_bundle(temp_backup, &dest).inspect(|()| {
                let _ = fs::remove_dir_all(temp_backup);
            })
        }
    };

    if let Err(err) = moved {
        if old.exists() && !dest.exists() {
            let _ = fs::rename(&old, &dest);
        }
        return Err(err);
    }
    if old.exists() {
        let _ = fs::remove_dir_all(&old);
    }
    Ok(())
}

/// Atomically replace an unhealthy `target` with `temp_backup`. If restoring `temp_backup` into
/// `target` fails after moving `target` aside, moves `.failed` back so `target` is never left empty.
fn restore_backup_atomic(
    temp_backup: &Path,
    target: &Path,
    parent_dir: &Path,
    pid: u32,
) -> Result<()> {
    let failed = parent_dir.join(format!(".Loom.app.failed.{pid}"));
    let _ = fs::remove_dir_all(&failed);
    let moved_target = if target.exists() {
        fs::rename(target, &failed)
            .with_context(|| format!("moving unhealthy {} aside for rollback", target.display()))?;
        true
    } else {
        false
    };
    if let Err(err) = fs::rename(temp_backup, target) {
        if moved_target && failed.exists() && !target.exists() {
            let _ = fs::rename(&failed, target);
        }
        bail!(
            "restoring backup {} to {} failed: {err}",
            temp_backup.display(),
            target.display()
        );
    }
    let _ = fs::remove_dir_all(&failed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom_core::build_identity::take_swap_result;
    use loom_core::store::HubLock;
    use std::sync::{Arc, Mutex};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "loomctl-swap-test-{}-{name}-{nonce}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_bundle(app_path: &Path, bundle_id: &str, version: &str, channel: &str, sha: &str, marker: &str) {
        let contents = app_path.join("Contents");
        fs::create_dir_all(contents.join("MacOS")).unwrap();
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>{bundle_id}</string>
  <key>CFBundleShortVersionString</key><string>{version}</string>
  <key>LOOM_BUILD_CHANNEL</key><string>{channel}</string>
  <key>LOOM_BUILD_SHA</key><string>{sha}</string>
  <key>LOOM_BUILD_BRANCH</key><string>main</string>
  <key>LOOM_BUILD_DIRTY</key><false/>
</dict>
</plist>
"#
        );
        fs::write(contents.join("Info.plist"), plist).unwrap();
        fs::write(contents.join("marker.txt"), marker).unwrap();
    }

    type LaunchHook = Box<dyn FnMut(&Path) -> Result<()>>;

    struct MockSwapEnv {
        on_launch: LaunchHook,
        pids: Arc<Mutex<Vec<u32>>>,
        terminated: Vec<u32>,
        fail_restore: bool,
    }

    impl MockSwapEnv {
        fn new(on_launch: impl FnMut(&Path) -> Result<()> + 'static) -> Self {
            Self {
                on_launch: Box::new(on_launch),
                pids: Arc::default(),
                terminated: Vec::new(),
                fail_restore: false,
            }
        }
    }

    impl SwapEnv for MockSwapEnv {
        fn launch(&mut self, app_path: &Path) -> Result<()> {
            (self.on_launch)(app_path)
        }

        fn running_pids(&mut self, _app_path: &Path) -> Vec<u32> {
            self.pids.lock().unwrap().clone()
        }

        fn terminate_pids(&mut self, pids: &[u32]) {
            self.terminated.extend_from_slice(pids);
            let mut cur = self.pids.lock().unwrap();
            cur.retain(|p| !pids.contains(p));
        }

        fn restore_backup(
            &mut self,
            temp_backup: &Path,
            target: &Path,
            parent_dir: &Path,
            pid: u32,
        ) -> Result<()> {
            if self.fail_restore {
                bail!("simulated restore rename error (EACCES)");
            }
            restore_backup_atomic(temp_backup, target, parent_dir, pid)
        }
    }

    #[test]
    fn healthy_atomic_swap_archives_backup_and_writes_receipt() {
        let dir = make_temp_dir("healthy");
        let apps = dir.join("Apps");
        let home = dir.join("Home");
        fs::create_dir_all(&apps).unwrap();
        fs::create_dir_all(&home).unwrap();

        let target = apps.join("Loom.app");
        let staged = apps.join(".Loom.app.staging.1");
        write_bundle(&target, "dev.loom.app", "0.10.0", "release", "1111111", "old-release");
        write_bundle(&staged, "dev.loom.app", "0.10.0", "tot", "3f8a9c1", "new-tot");

        let lock_holder: Arc<Mutex<Option<HubLock>>> = Arc::default();
        let lock_ref = lock_holder.clone();
        let home_ref = home.clone();
        let launched: Arc<Mutex<Vec<String>>> = Arc::default();
        let launched_ref = launched.clone();
        let mut env = MockSwapEnv::new(move |app: &Path| {
            launched_ref
                .lock()
                .unwrap()
                .push(fs::read_to_string(app.join("Contents/marker.txt")).unwrap());
            let lock = HubLock::try_acquire(&home_ref)?.expect("hub.lock should be free");
            *lock_ref.lock().unwrap() = Some(lock);
            Ok(())
        });

        let opts = SwapOptions {
            wait_pid: 0,
            staged: staged.clone(),
            app_path: target.clone(),
            home: home.clone(),
            wait_timeout: Duration::from_secs(2),
            health_timeout: Duration::from_secs(3),
            settle: Duration::from_millis(120),
            json: false,
        };

        let res = execute_swap(&opts, &mut env).unwrap();
        assert_eq!(res.outcome, SwapOutcome::Swapped);
        assert!(res.backup_available);
        assert_eq!(res.target_channel, Some(BuildChannel::Tot));
        assert_eq!(res.target_sha.as_deref(), Some("3f8a9c1"));
        assert_eq!(*launched.lock().unwrap(), vec!["new-tot"]);
        assert_eq!(fs::read_to_string(target.join("Contents/marker.txt")).unwrap(), "new-tot");
        assert!(!staged.exists());

        let archived = backup_app_path(&home);
        assert_eq!(fs::read_to_string(archived.join("Contents/marker.txt")).unwrap(), "old-release");
        let receipt = take_swap_result(&home).expect("swap receipt");
        assert_eq!(receipt.outcome, SwapOutcome::Swapped);

        drop(lock_holder);
        let _ = fs::remove_dir_all(&dir);
    }

    fn write_legacy_release_bundle(app_path: &Path, version: &str, marker: &str) {
        let contents = app_path.join("Contents");
        fs::create_dir_all(contents.join("MacOS")).unwrap();
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>dev.loom.app</string>
  <key>CFBundleShortVersionString</key><string>{version}</string>
</dict>
</plist>
"#
        );
        fs::write(contents.join("Info.plist"), plist).unwrap();
        fs::write(contents.join("marker.txt"), marker).unwrap();
    }

    #[test]
    fn revert_to_lockless_older_release_succeeds_via_live_process_fallback() {
        // Safeguard #4: an existing official release published before hub.lock support (no
        // LOOM_BUILD_CHANNEL key) never takes hub.lock, yet starts cleanly at `<app>/Contents/MacOS/loom`.
        let dir = make_temp_dir("lockless-release");
        let apps = dir.join("Apps");
        let home = dir.join("Home");
        fs::create_dir_all(&apps).unwrap();
        fs::create_dir_all(&home).unwrap();

        let target = apps.join("Loom.app");
        let staged = apps.join(".Loom.app.staging.lockless");
        write_bundle(&target, "dev.loom.app", "0.10.0", "tot", "3f8a9c1", "running-tot");
        write_legacy_release_bundle(&staged, "0.10.0", "older-release-no-lock");

        let pids: Arc<Mutex<Vec<u32>>> = Arc::default();
        let pids_ref = pids.clone();
        let mut env = MockSwapEnv::new(move |_app: &Path| {
            // Simulates pre-hub.lock release: process stays alive, never creates hub.lock.
            pids_ref.lock().unwrap().push(424242);
            Ok(())
        });
        env.pids = pids;

        let opts = SwapOptions {
            wait_pid: 0,
            staged,
            app_path: target.clone(),
            home: home.clone(),
            wait_timeout: Duration::from_secs(2),
            health_timeout: Duration::from_secs(2),
            settle: Duration::from_millis(150),
            json: false,
        };

        let res = execute_swap(&opts, &mut env).unwrap();
        assert_eq!(res.outcome, SwapOutcome::Swapped, "lock-less official release must pass health check: {res:?}");
        assert!(!loom_core::store::hub_lock_path(&home).exists());
        assert_eq!(
            fs::read_to_string(target.join("Contents/marker.txt")).unwrap(),
            "older-release-no-lock"
        );
        assert!(env.terminated.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tot_target_alive_without_hub_lock_rolls_back() {
        // Safeguard #7 / Advisor #2: a ToT bundle (with LOOM_BUILD_CHANNEL=tot) MUST acquire
        // hub.lock. If its process stays alive without acquiring hub.lock (e.g. hung before Hub
        // startup or refused second Hub), swapper rejects it, terminates it, and rolls back.
        let dir = make_temp_dir("tot-no-lock-rollback");
        let apps = dir.join("Apps");
        let home = dir.join("Home");
        fs::create_dir_all(&apps).unwrap();
        fs::create_dir_all(&home).unwrap();

        let target = apps.join("Loom.app");
        let staged = apps.join(".Loom.app.staging.tot-nolock");
        write_bundle(&target, "dev.loom.app", "0.10.0", "release", "1111111", "good-release");
        write_bundle(&staged, "dev.loom.app", "0.10.0", "tot", "bad0002", "hung-tot-no-lock");

        let pids: Arc<Mutex<Vec<u32>>> = Arc::default();
        let pids_ref = pids.clone();
        let mut launches = 0usize;
        let mut env = MockSwapEnv::new(move |_app: &Path| {
            launches += 1;
            if launches == 1 {
                // Process runs, but never acquires hub.lock (e.g. crashed/hung before hub or hub refused).
                pids_ref.lock().unwrap().push(515151);
            }
            Ok(())
        });
        env.pids = pids;

        let opts = SwapOptions {
            wait_pid: 0,
            staged,
            app_path: target.clone(),
            home: home.clone(),
            wait_timeout: Duration::from_secs(2),
            health_timeout: Duration::from_millis(350),
            settle: Duration::from_millis(100),
            json: false,
        };

        let res = execute_swap(&opts, &mut env).unwrap();
        assert_eq!(res.outcome, SwapOutcome::RolledBack, "ToT target without hub.lock must roll back: {res:?}");
        assert_eq!(env.terminated, vec![515151]);
        assert_eq!(fs::read_to_string(target.join("Contents/marker.txt")).unwrap(), "good-release");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rollback_terminates_lingering_swapped_in_process_before_restoring() {
        // Safeguard #5: if a swapped-in process is lingering when rollback begins (e.g. launch
        // returned an error after spawning or health check failed), rollback terminates it before
        // restoring the backup and relaunching previous Loom.
        let dir = make_temp_dir("terminate-lingering");
        let apps = dir.join("Apps");
        let home = dir.join("Home");
        fs::create_dir_all(&apps).unwrap();
        fs::create_dir_all(&home).unwrap();

        let target = apps.join("Loom.app");
        let staged = apps.join(".Loom.app.staging.linger");
        write_bundle(&target, "dev.loom.app", "0.10.0", "release", "1111111", "good-release");
        write_bundle(&staged, "dev.loom.app", "0.10.0", "tot", "bad0001", "lingering-tot");

        let pids: Arc<Mutex<Vec<u32>>> = Arc::default();
        let pids_ref = pids.clone();
        let mut attempt = 0usize;
        let mut env = MockSwapEnv::new(move |_app: &Path| {
            attempt += 1;
            if attempt == 1 {
                // First launch leaves a lingering process alive and returns an error.
                pids_ref.lock().unwrap().push(777777);
                bail!("open returned error after partial spawn");
            }
            // Second launch (rollback relaunch) must see the lingering PID already terminated.
            assert!(
                pids_ref.lock().unwrap().is_empty(),
                "lingering swapped-in process must be terminated before relaunching backup"
            );
            Ok(())
        });
        env.pids = pids;

        let opts = SwapOptions {
            wait_pid: 0,
            staged,
            app_path: target.clone(),
            home: home.clone(),
            wait_timeout: Duration::from_secs(2),
            health_timeout: Duration::from_millis(300),
            settle: Duration::from_millis(100),
            json: false,
        };

        let res = execute_swap(&opts, &mut env).unwrap();
        assert_eq!(res.outcome, SwapOutcome::RolledBack);
        assert_eq!(env.terminated, vec![777777]);
        assert_eq!(fs::read_to_string(target.join("Contents/marker.txt")).unwrap(), "good-release");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn crashed_launch_auto_rolls_back_and_relaunches_previous_loom() {
        let dir = make_temp_dir("rollback");
        let apps = dir.join("Apps");
        let home = dir.join("Home");
        fs::create_dir_all(&apps).unwrap();
        fs::create_dir_all(&home).unwrap();

        let target = apps.join("Loom.app");
        let staged = apps.join(".Loom.app.staging.2");
        write_bundle(&target, "dev.loom.app", "0.10.0", "release", "1111111", "good-release");
        write_bundle(&staged, "dev.loom.app", "0.10.0", "tot", "bad0000", "broken-tot");

        let launched: Arc<Mutex<Vec<String>>> = Arc::default();
        let launched_ref = launched.clone();
        let home_check = home.clone();
        let mut env = MockSwapEnv::new(move |app: &Path| {
            let marker = fs::read_to_string(app.join("Contents/marker.txt")).unwrap();
            if marker == "good-release" {
                assert!(
                    loom_core::build_identity::swap_result_path(&home_check).is_file(),
                    "tot-swap-result.json must be written BEFORE rollback relaunch"
                );
            }
            launched_ref.lock().unwrap().push(marker);
            Ok(())
        });

        let opts = SwapOptions {
            wait_pid: 0,
            staged,
            app_path: target.clone(),
            home: home.clone(),
            wait_timeout: Duration::from_secs(2),
            health_timeout: Duration::from_millis(350),
            settle: Duration::from_millis(100),
            json: false,
        };

        let res = execute_swap(&opts, &mut env).unwrap();
        assert_eq!(res.outcome, SwapOutcome::RolledBack);
        assert_eq!(*launched.lock().unwrap(), vec!["broken-tot", "good-release"]);
        assert_eq!(fs::read_to_string(target.join("Contents/marker.txt")).unwrap(), "good-release");

        let receipt = take_swap_result(&home).expect("rollback receipt");
        assert_eq!(receipt.outcome, SwapOutcome::RolledBack);
        assert!(receipt.detail.as_deref().unwrap_or("").contains("hub.lock"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn early_crash_during_settle_triggers_auto_rollback() {
        let dir = make_temp_dir("settle-crash");
        let apps = dir.join("Apps");
        let home = dir.join("Home");
        fs::create_dir_all(&apps).unwrap();
        fs::create_dir_all(&home).unwrap();

        let target = apps.join("Loom.app");
        let staged = apps.join(".Loom.app.staging.3");
        write_bundle(&target, "dev.loom.app", "0.10.0", "release", "1111111", "good-release");
        write_bundle(&staged, "dev.loom.app", "0.10.0", "tot", "crash99", "flaky-tot");

        let home_ref = home.clone();
        let launches: Arc<Mutex<usize>> = Arc::default();
        let launches_ref = launches.clone();
        let mut env = MockSwapEnv::new(move |app: &Path| {
            *launches_ref.lock().unwrap() += 1;
            let marker = fs::read_to_string(app.join("Contents/marker.txt")).unwrap();
            if marker == "flaky-tot" {
                let lock = HubLock::try_acquire(&home_ref)?.expect("free lock");
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(150));
                    drop(lock);
                });
            }
            Ok(())
        });

        let opts = SwapOptions {
            wait_pid: 0,
            staged,
            app_path: target.clone(),
            home: home.clone(),
            wait_timeout: Duration::from_secs(2),
            health_timeout: Duration::from_secs(2),
            settle: Duration::from_millis(500),
            json: false,
        };

        let res = execute_swap(&opts, &mut env).unwrap();
        assert_eq!(res.outcome, SwapOutcome::RolledBack);
        assert_eq!(*launches.lock().unwrap(), 2);
        assert_eq!(fs::read_to_string(target.join("Contents/marker.txt")).unwrap(), "good-release");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn post_quit_swap_error_writes_failed_receipt_and_relaunches_best_bundle() {
        // Safeguard #6: if swap fails AFTER old Loom quit (for example staging vanishes between
        // pre-flight and rename), execute_swap must NOT bail without writing tot-swap-result.json
        // and relaunching the surviving bundle.
        let dir = make_temp_dir("post-quit-err");
        let apps = dir.join("Apps");
        let home = dir.join("Home");
        fs::create_dir_all(&apps).unwrap();
        fs::create_dir_all(&home).unwrap();

        let target = apps.join("Loom.app");
        let staged = apps.join(".Loom.app.staging.vanish");
        write_bundle(&target, "dev.loom.app", "0.10.0", "release", "1111111", "surviving-release");
        write_bundle(&staged, "dev.loom.app", "0.10.0", "tot", "3f8a9c1", "vanishing-tot");

        // Spawn a short-lived child as wait_pid, and remove staged while it exits so post-quit
        // `swap_app_bundle_keep_backup` hits an error on step 2 (rename staged -> target).
        let mut child = std::process::Command::new("/bin/sleep").arg("0.2").spawn().unwrap();
        let wait_pid = child.id();
        let staged_del = staged.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            let _ = fs::remove_dir_all(&staged_del);
            let _ = child.wait();
        });

        let launched: Arc<Mutex<Vec<String>>> = Arc::default();
        let launched_ref = launched.clone();
        let mut env = MockSwapEnv::new(move |app: &Path| {
            launched_ref
                .lock()
                .unwrap()
                .push(fs::read_to_string(app.join("Contents/marker.txt")).unwrap());
            Ok(())
        });

        let opts = SwapOptions {
            wait_pid,
            staged,
            app_path: target.clone(),
            home: home.clone(),
            wait_timeout: Duration::from_secs(3),
            health_timeout: Duration::from_secs(1),
            settle: Duration::from_millis(50),
            json: false,
        };

        let res = execute_swap(&opts, &mut env).unwrap();
        assert_eq!(res.outcome, SwapOutcome::Failed);
        // Surviving previous Loom was restored and relaunched!
        assert_eq!(
            fs::read_to_string(target.join("Contents/marker.txt")).unwrap(),
            "surviving-release"
        );
        assert_eq!(*launched.lock().unwrap(), vec!["surviving-release"]);
        // Failed receipt was persisted to tot-swap-result.json.
        let receipt = take_swap_result(&home).expect("failed swap receipt must be written");
        assert_eq!(receipt.outcome, SwapOutcome::Failed);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_a_foreign_bundle_id_without_modifying_target() {
        let dir = make_temp_dir("bundle-guard");
        let apps = dir.join("Apps");
        let home = dir.join("Home");
        fs::create_dir_all(&apps).unwrap();
        fs::create_dir_all(&home).unwrap();

        let target = apps.join("Loom.app");
        let staged = apps.join(".Loom.app.staging.4");
        write_bundle(&target, "com.example.other.Loom", "1.0.0", "release", "aaaaaaa", "other-channel");
        write_bundle(&staged, "dev.loom.app", "0.10.0", "tot", "3f8a9c1", "new-tot");

        let called: Arc<Mutex<bool>> = Arc::default();
        let called_ref = called.clone();
        let mut env = MockSwapEnv::new(move |_: &Path| {
            *called_ref.lock().unwrap() = true;
            Ok(())
        });

        let opts = SwapOptions {
            wait_pid: 0,
            staged: staged.clone(),
            app_path: target.clone(),
            home: home.clone(),
            wait_timeout: Duration::from_secs(1),
            health_timeout: Duration::from_secs(1),
            settle: Duration::from_millis(50),
            json: false,
        };

        let err = execute_swap(&opts, &mut env).unwrap_err();
        assert!(err.to_string().contains("com.example.other.Loom"), "{err:#}");
        assert!(!*called.lock().unwrap());
        assert_eq!(fs::read_to_string(target.join("Contents/marker.txt")).unwrap(), "other-channel");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn wait_pid_timeout_aborts_without_modifying_target() {
        let dir = make_temp_dir("wait-timeout");
        let apps = dir.join("Apps");
        let home = dir.join("Home");
        fs::create_dir_all(&apps).unwrap();
        fs::create_dir_all(&home).unwrap();

        let target = apps.join("Loom.app");
        let staged = apps.join(".Loom.app.staging.5");
        write_bundle(&target, "dev.loom.app", "0.10.0", "release", "1111111", "existing");
        write_bundle(&staged, "dev.loom.app", "0.10.0", "tot", "3f8a9c1", "new-tot");

        let called: Arc<Mutex<bool>> = Arc::default();
        let called_ref = called.clone();
        let mut env = MockSwapEnv::new(move |_: &Path| {
            *called_ref.lock().unwrap() = true;
            Ok(())
        });

        let opts = SwapOptions {
            wait_pid: std::process::id(),
            staged: staged.clone(),
            app_path: target.clone(),
            home: home.clone(),
            wait_timeout: Duration::from_millis(0),
            health_timeout: Duration::from_secs(1),
            settle: Duration::from_millis(50),
            json: false,
        };

        let res = execute_swap(&opts, &mut env).unwrap();
        assert_eq!(res.outcome, SwapOutcome::Failed);
        assert!(!*called.lock().unwrap());
        assert_eq!(fs::read_to_string(target.join("Contents/marker.txt")).unwrap(), "existing");
        assert!(!staged.exists(), "ephemeral staging should be cleaned up on timeout");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pre_wait_error_with_quitting_pid_waits_writes_failed_receipt_and_relaunches_installed_app() {
        // Safeguard #8: when spawned by a quitting Loom (`wait_pid != 0`) and a pre-wait check
        // fails (e.g. missing staged bundle), swapper waits for old pid, writes Failed receipt,
        // and relaunches the installed dev.loom.app.
        let dir = make_temp_dir("pre-wait-quitting");
        let apps = dir.join("Apps");
        let home = dir.join("Home");
        fs::create_dir_all(&apps).unwrap();
        fs::create_dir_all(&home).unwrap();

        let target = apps.join("Loom.app");
        let missing_staged = apps.join(".Loom.app.staging.missing");
        write_bundle(&target, "dev.loom.app", "0.10.0", "release", "1111111", "installed-release");

        let mut child = std::process::Command::new("/bin/sleep").arg("0.15").spawn().unwrap();
        let wait_pid = child.id();
        std::thread::spawn(move || {
            let _ = child.wait();
        });

        let launched: Arc<Mutex<Vec<(PathBuf, String)>>> = Arc::default();
        let launched_ref = launched.clone();
        let mut env = MockSwapEnv::new(move |app: &Path| {
            // By the time relaunch fires, old pid must have exited.
            assert!(!pid_alive(wait_pid), "swapper must wait for old pid before relaunching");
            let marker = fs::read_to_string(app.join("Contents/marker.txt")).unwrap();
            launched_ref.lock().unwrap().push((app.to_path_buf(), marker));
            Ok(())
        });

        let opts = SwapOptions {
            wait_pid,
            staged: missing_staged,
            app_path: target.clone(),
            home: home.clone(),
            wait_timeout: Duration::from_secs(3),
            health_timeout: Duration::from_secs(1),
            settle: Duration::from_millis(50),
            json: false,
        };

        let res = execute_swap(&opts, &mut env).unwrap();
        assert_eq!(res.outcome, SwapOutcome::Failed);
        assert_eq!(*launched.lock().unwrap(), vec![(target, "installed-release".to_owned())]);
        let receipt = take_swap_result(&home).expect("failed receipt must be written");
        assert_eq!(receipt.outcome, SwapOutcome::Failed);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn restore_failure_after_unhealthy_launch_relaunches_backup_before_bad_app() {
        // Safeguard #9: if the new build fails health check AND restoring temp_backup -> target
        // fails, fail_post_quit must launch the known-good temp_backup rather than the known-bad
        // app_path.
        let dir = make_temp_dir("restore-fail-backup-first");
        let apps = dir.join("Apps");
        let home = dir.join("Home");
        fs::create_dir_all(&apps).unwrap();
        fs::create_dir_all(&home).unwrap();

        let target = apps.join("Loom.app");
        let staged = apps.join(".Loom.app.staging.bad");
        write_bundle(&target, "dev.loom.app", "0.10.0", "release", "1111111", "good-backup");
        write_bundle(&staged, "dev.loom.app", "0.10.0", "tot", "bad9999", "crashing-tot");

        let launched: Arc<Mutex<Vec<(PathBuf, String)>>> = Arc::default();
        let launched_ref = launched.clone();
        let home_check = home.clone();
        let mut env = MockSwapEnv::new(move |app: &Path| {
            let marker = fs::read_to_string(app.join("Contents/marker.txt")).unwrap();
            if marker == "good-backup" {
                assert!(
                    loom_core::build_identity::swap_result_path(&home_check).is_file(),
                    "tot-swap-result.json must be written BEFORE backup relaunch"
                );
            }
            launched_ref.lock().unwrap().push((app.to_path_buf(), marker));
            Ok(())
        });
        env.fail_restore = true;

        let opts = SwapOptions {
            wait_pid: 0,
            staged,
            app_path: target.clone(),
            home: home.clone(),
            wait_timeout: Duration::from_secs(2),
            health_timeout: Duration::from_millis(250),
            settle: Duration::from_millis(50),
            json: false,
        };

        let res = execute_swap(&opts, &mut env).unwrap();
        assert_eq!(res.outcome, SwapOutcome::Failed);
        let calls = launched.lock().unwrap().clone();
        assert_eq!(calls.len(), 2, "expected initial attempt + backup relaunch: {calls:?}");
        assert_eq!(calls[0].1, "crashing-tot");
        // Second launch MUST prefer temp_backup ("good-backup"), NOT the crashing target!
        assert_ne!(calls[1].0, target, "must not relaunch known-bad app_path when backup exists");
        assert_eq!(calls[1].1, "good-backup");
        let receipt = take_swap_result(&home).expect("failed receipt must be written");
        assert_eq!(receipt.outcome, SwapOutcome::Failed);

        let _ = fs::remove_dir_all(&dir);
    }
}
