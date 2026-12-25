//! First-launch Terminal helper and one-click `loomctl` PATH symlink installer.
//!
//! Kept outside `view/` so filesystem and process operations obey `scripts/check_boundaries.py`.

use crate::state::UiState;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

/// Default Homebrew binary directory on Apple Silicon Macs.
pub const HOMEBREW_BIN: &str = "/opt/homebrew/bin";

/// Result of inspecting whether this Loom bundle's `loomctl` is linked on `PATH`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoomctlStatus {
    /// Already symlinked at `link`, pointing to this Loom's `loomctl`.
    Installed { link: PathBuf, target: PathBuf },
    /// Not installed yet; ready to symlink at `dest`. `fallback` is true when `~/.local/bin` is
    /// used instead of `/opt/homebrew/bin`.
    NotInstalled { dest: PathBuf, fallback: bool },
    /// A different file or symlink (for example another app's `loomctl`) already
    /// occupies `existing`. Loom will not overwrite it.
    Conflict { existing: PathBuf, points_to: Option<PathBuf> },
    /// No `loomctl` executable was found beside the running `loom` binary.
    SourceMissing,
    /// Neither `/opt/homebrew/bin` nor `$HOME/.local/bin` is available to install into.
    NoWritableDir,
}

impl LoomctlStatus {
    /// Short human-readable summary for Loom Settings > General.
    pub fn summary(&self) -> String {
        match self {
            LoomctlStatus::Installed { link, target } => {
                format!("Installed at {} → {}", link.display(), target.display())
            }
            LoomctlStatus::NotInstalled { dest, fallback: false } => {
                format!("Not installed. Creates a symlink at {}.", dest.display())
            }
            LoomctlStatus::NotInstalled { dest, fallback: true } => {
                format!("Not installed. /opt/homebrew/bin is not writable. Creates a symlink at {}.", dest.display())
            }
            LoomctlStatus::Conflict { existing, points_to: Some(target) } => {
                format!("Another loomctl is already at {} (points to {}). Loom will not overwrite it.", existing.display(), target.display())
            }
            LoomctlStatus::Conflict { existing, points_to: None } => {
                format!("Another loomctl is already at {}. Loom will not overwrite it.", existing.display())
            }
            LoomctlStatus::SourceMissing => "Bundled loomctl was not found next to this app.".to_owned(),
            LoomctlStatus::NoWritableDir => "/opt/homebrew/bin is not writable and HOME is not set. Cannot choose a PATH folder.".to_owned(),
        }
    }
}

/// System Settings > Privacy & Security.
pub const PRIVACY_SETTINGS_URL: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy";

/// Launch a known setup command in macOS Terminal without Apple Events / Automation prompts, by
/// writing an executable `.command` file in the temp folder and opening it with `open -a Terminal`.
/// Headless tests and fixture scenes toast without launching Terminal.
pub fn run_in_terminal(s: &mut UiState, cmd: &str) {
    s.onboarding.cli_step = crate::state::OnboardingCliStep::WaitingTerminal;
    s.toast("Opened in Terminal");
    if s.harness.fixture || !crate::prose::SYSTEM_OPEN.load(Ordering::Relaxed) {
        return;
    }
    let command = cmd.to_owned();
    std::thread::spawn(move || {
        let path = std::env::temp_dir().join("loom-setup.command");
        let script = format!("#!/bin/sh\n{command}\n");
        if std::fs::write(&path, script).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700));
            }
            let _ = loom_engine::proc::output_locked(std::process::Command::new("/usr/bin/open").arg("-a").arg("Terminal").arg(&path));
        }
    });
}

/// Open System Settings > Privacy & Security (off the UI thread). Tests and fixture scenes toast
/// without launching System Settings.
pub fn open_privacy_settings(s: &mut UiState) {
    s.toast("Opening Privacy & Security in System Settings.");
    if s.harness.fixture || !crate::prose::SYSTEM_OPEN.load(Ordering::Relaxed) {
        return;
    }
    std::thread::spawn(|| {
        let _ = loom_engine::proc::output_locked(std::process::Command::new("/usr/bin/open").arg(PRIVACY_SETTINGS_URL));
    });
}

/// Copyable manual symlink command for installing `loomctl` into `~/.local/bin/loomctl` when
/// `/opt/homebrew/bin/loomctl` is occupied by a foreign installation.
pub fn loomctl_manual_cmd(fixture: bool) -> String {
    let fallback = || "/Applications/Loom.app/Contents/MacOS/loomctl".to_owned();
    let src = if fixture { fallback() } else { bundled_loomctl().map(|p| p.display().to_string()).unwrap_or_else(fallback) };
    if src.contains(' ') { format!("ln -sf '{src}' ~/.local/bin/loomctl") } else { format!("ln -sf {src} ~/.local/bin/loomctl") }
}

/// Inspect `path` (or any ancestor directory, matching `git::toplevel`) for a `.git` repository
/// (normal checkout or linked worktree) and return its current branch name (or short detached SHA).
pub fn detect_git_branch(path: &Path) -> Option<String> {
    let git_dir = path.ancestors().find_map(|dir| {
        let dot_git = dir.join(".git");
        if dot_git.is_dir() { return Some(dot_git); }
        let content = dot_git.is_file().then(|| std::fs::read_to_string(&dot_git).ok())??;
        let p = PathBuf::from(content.trim().strip_prefix("gitdir:")?.trim());
        Some(if p.is_absolute() { p } else { dir.join(p) })
    })?;
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let line = head.trim();
    if let Some(branch) = line.strip_prefix("ref: refs/heads/") { Some(branch.to_owned()) }
    else if let Some(rest) = line.strip_prefix("ref: ") { Some(rest.rsplit('/').next().unwrap_or(rest).to_owned()) }
    else if line.len() >= 7 { Some(line[..7].to_owned()) }
    else if !line.is_empty() { Some(line.to_owned()) }
    else { None }
}

/// Cache git branch detection for a folder added to `s.new_project.repos` (skipped for fixtures
/// that pre-seed `s.onboarding.repo_git`).
pub fn inspect_new_project_repo(s: &mut UiState, path: &Path) {
    if s.harness.fixture && s.onboarding.repo_git.contains_key(path) {
        return;
    }
    let branch = detect_git_branch(path);
    s.onboarding.repo_git.insert(path.to_path_buf(), branch);
}

/// Path to the `loomctl` binary bundled next to the running `loom` executable, if present.
pub fn bundled_loomctl() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let sibling = exe.with_file_name("loomctl");
    sibling.is_file().then_some(sibling)
}

/// `~/.local/bin`, or `None` if `HOME` is unset or empty.
pub fn local_bin_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(|h| PathBuf::from(h).join(".local").join("bin"))
}

/// Probe the current `loomctl` PATH installation status on this Mac.
pub fn probe() -> LoomctlStatus {
    let source = bundled_loomctl();
    let local = local_bin_dir();
    probe_in(source.as_deref(), Path::new(HOMEBREW_BIN), local.as_deref())
}

/// Start an off-thread `loomctl` probe whenever Loom Settings > General is opened (skipped for
/// fixture scenes). The answer lands in `s.loomctl_answer` and is drained by `bridge::poll`.
pub fn refresh_async(s: &mut UiState) {
    if s.harness.fixture {
        return;
    }
    let slot = s.loomctl_answer.clone();
    let waker = s.waker.clone();
    std::thread::spawn(move || {
        let status = probe();
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(status);
        let w = waker.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(w) = w {
            w();
        }
    });
}

/// Drain any completed background `loomctl` probe into `UiState`. Returns true when changed.
pub fn poll(s: &mut UiState) -> bool {
    let Some(status) = s.loomctl_answer.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return false;
    };
    let changed = s.loomctl_status.as_ref() != Some(&status);
    s.loomctl_status = Some(status);
    changed
}

/// Install a symlink for this app's `loomctl` into `/opt/homebrew/bin/loomctl` (or
/// `~/.local/bin/loomctl`) after checking `readlink` so foreign binaries are never overwritten.
pub fn install_for_ui(s: &mut UiState) {
    if s.harness.fixture {
        s.loomctl_status = Some(LoomctlStatus::Installed {
            link: PathBuf::from("/opt/homebrew/bin/loomctl"),
            target: PathBuf::from("/Applications/Loom.app/Contents/MacOS/loomctl"),
        });
        s.toast("Installed loomctl in PATH");
        return;
    }
    let Some(source) = bundled_loomctl() else {
        s.loomctl_status = Some(LoomctlStatus::SourceMissing);
        s.toast("Bundled loomctl was not found");
        return;
    };
    let local = local_bin_dir();
    let status = probe_in(Some(&source), Path::new(HOMEBREW_BIN), local.as_deref());
    match status {
        LoomctlStatus::Installed { .. } => {
            s.loomctl_status = Some(status);
            s.toast("loomctl is already installed in PATH");
        }
        LoomctlStatus::NotInstalled { dest, .. } => match install_in(&source, &dest) {
            Ok(installed) => {
                s.loomctl_status = Some(installed);
                s.toast(format!("Installed loomctl at {}", dest.display()));
            }
            Err(why) => {
                s.loomctl_status = Some(probe_in(Some(&source), Path::new(HOMEBREW_BIN), local.as_deref()));
                s.toast(why);
            }
        },
        LoomctlStatus::Conflict { .. } => {
            s.loomctl_status = Some(status);
            s.toast("Another loomctl is already installed. Loom will not overwrite it.");
        }
        LoomctlStatus::SourceMissing => {
            s.loomctl_status = Some(LoomctlStatus::SourceMissing);
            s.toast("Bundled loomctl was not found");
        }
        LoomctlStatus::NoWritableDir => {
            s.loomctl_status = Some(LoomctlStatus::NoWritableDir);
            s.toast("Could not find a writable PATH folder");
        }
    }
}

/// Remove the `loomctl` symlink only if `readlink` confirms it points to this app's `loomctl`.
pub fn remove_for_ui(s: &mut UiState) {
    if s.harness.fixture {
        s.loomctl_status = Some(LoomctlStatus::NotInstalled {
            dest: PathBuf::from("/opt/homebrew/bin/loomctl"),
            fallback: false,
        });
        s.toast("Removed loomctl from PATH");
        return;
    }
    let Some(source) = bundled_loomctl() else {
        s.loomctl_status = Some(LoomctlStatus::SourceMissing);
        return;
    };
    let local = local_bin_dir();
    let status = probe_in(Some(&source), Path::new(HOMEBREW_BIN), local.as_deref());
    if let LoomctlStatus::Installed { link, .. } = status {
        match remove_in(&source, &link) {
            Ok(()) => {
                s.loomctl_status = Some(probe_in(Some(&source), Path::new(HOMEBREW_BIN), local.as_deref()));
                s.toast(format!("Removed {}", link.display()));
            }
            Err(why) => {
                s.loomctl_status = Some(probe_in(Some(&source), Path::new(HOMEBREW_BIN), local.as_deref()));
                s.toast(why);
            }
        }
    } else {
        s.loomctl_status = Some(status);
    }
}

enum Entry {
    Absent,
    Ours(PathBuf),
    Foreign(Option<PathBuf>),
}

fn same_target(link_path: &Path, link_target: &Path, source: &Path) -> bool {
    let resolved = if link_target.is_absolute() {
        link_target.to_path_buf()
    } else if let Some(parent) = link_path.parent() {
        parent.join(link_target)
    } else {
        link_target.to_path_buf()
    };
    if resolved == source {
        return true;
    }
    match (std::fs::canonicalize(&resolved), std::fs::canonicalize(source)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn inspect_entry(dest: &Path, source: &Path) -> Entry {
    match std::fs::symlink_metadata(dest) {
        Err(e) if e.kind() == ErrorKind::NotFound => Entry::Absent,
        Ok(meta) if meta.file_type().is_symlink() => match std::fs::read_link(dest) {
            Ok(target) if same_target(dest, &target, source) => Entry::Ours(target),
            Ok(target) => Entry::Foreign(Some(target)),
            Err(_) => Entry::Foreign(None),
        },
        Ok(_) | Err(_) => Entry::Foreign(None),
    }
}

/// Read-only writability check via POSIX `access(path, W_OK)` so probing never creates temp files.
#[cfg(unix)]
fn is_dir_writable(dir: &Path) -> bool {
    use std::ffi::{CString, c_char, c_int};
    use std::os::unix::ffi::OsStrExt;
    const W_OK: c_int = 2;
    unsafe extern "C" {
        fn access(path: *const c_char, amode: c_int) -> c_int;
    }
    if !dir.is_dir() {
        return false;
    }
    let Ok(cpath) = CString::new(dir.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `cpath` is a valid NUL-terminated C string; `access` only reads it.
    unsafe { access(cpath.as_ptr(), W_OK) == 0 }
}

#[cfg(not(unix))]
fn is_dir_writable(dir: &Path) -> bool {
    std::fs::metadata(dir).is_ok_and(|m| m.is_dir() && !m.permissions().readonly())
}

/// Pure testable probe against explicit `source`, `homebrew_bin`, and optional `local_bin` paths.
pub fn probe_in(source: Option<&Path>, homebrew_bin: &Path, local_bin: Option<&Path>) -> LoomctlStatus {
    let Some(source) = source else {
        return LoomctlStatus::SourceMissing;
    };
    let hb_link = homebrew_bin.join("loomctl");

    match inspect_entry(&hb_link, source) {
        Entry::Ours(target) => return LoomctlStatus::Installed { link: hb_link, target },
        Entry::Foreign(points_to) => {
            if let Some(local_bin) = local_bin {
                let local_link = local_bin.join("loomctl");
                if let Entry::Ours(target) = inspect_entry(&local_link, source) {
                    return LoomctlStatus::Installed { link: local_link, target };
                }
            }
            return LoomctlStatus::Conflict { existing: hb_link, points_to };
        }
        Entry::Absent => {}
    }

    if let Some(local_bin) = local_bin {
        let local_link = local_bin.join("loomctl");
        match inspect_entry(&local_link, source) {
            Entry::Ours(target) => return LoomctlStatus::Installed { link: local_link, target },
            Entry::Foreign(points_to) => {
                if is_dir_writable(homebrew_bin) {
                    return LoomctlStatus::NotInstalled { dest: hb_link, fallback: false };
                }
                return LoomctlStatus::Conflict { existing: local_link, points_to };
            }
            Entry::Absent => {}
        }
    }

    if is_dir_writable(homebrew_bin) {
        LoomctlStatus::NotInstalled { dest: hb_link, fallback: false }
    } else if let Some(local_bin) = local_bin {
        LoomctlStatus::NotInstalled { dest: local_bin.join("loomctl"), fallback: true }
    } else {
        LoomctlStatus::NoWritableDir
    }
}

/// Create the symlink at `dest -> source`, refusing to overwrite any existing foreign file or link.
pub fn install_in(source: &Path, dest: &Path) -> Result<LoomctlStatus, String> {
    match inspect_entry(dest, source) {
        Entry::Ours(target) => {
            return Ok(LoomctlStatus::Installed { link: dest.to_path_buf(), target });
        }
        Entry::Foreign(Some(target)) => {
            return Err(format!("Refused to overwrite {} (points to {})", dest.display(), target.display()));
        }
        Entry::Foreign(None) => {
            return Err(format!("Refused to overwrite existing file at {}", dest.display()));
        }
        Entry::Absent => {}
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(source, dest).map_err(|e| format!("Could not link {}: {e}", dest.display()))?;
    #[cfg(not(unix))]
    return Err("Symlink installation is only supported on macOS and Unix.".to_owned());

    Ok(LoomctlStatus::Installed { link: dest.to_path_buf(), target: source.to_path_buf() })
}

/// Remove the symlink at `link` only if `readlink` confirms it points to `source`.
pub fn remove_in(source: &Path, link: &Path) -> Result<(), String> {
    match inspect_entry(link, source) {
        Entry::Ours(_) => std::fs::remove_file(link).map_err(|e| format!("Could not remove {}: {e}", link.display())),
        Entry::Absent => Ok(()),
        Entry::Foreign(_) => Err(format!("Refused to remove {}: it does not point to this Loom.", link.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn tmp_root(label: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("loom-cli-install-{label}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn installs_into_homebrew_bin_when_writable_and_removes_safely() {
        let root = tmp_root("hb");
        let source = root.join("Loom.app/Contents/MacOS/loomctl");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(&source, b"bin").unwrap();
        let hb = root.join("homebrew/bin");
        let local = root.join("home/.local/bin");
        std::fs::create_dir_all(&hb).unwrap();

        assert_eq!(probe_in(Some(&source), &hb, Some(&local)), LoomctlStatus::NotInstalled { dest: hb.join("loomctl"), fallback: false });

        let installed = install_in(&source, &hb.join("loomctl")).unwrap();
        assert_eq!(installed, LoomctlStatus::Installed { link: hb.join("loomctl"), target: source.clone() });
        assert_eq!(probe_in(Some(&source), &hb, Some(&local)), LoomctlStatus::Installed { link: hb.join("loomctl"), target: source.clone() });

        remove_in(&source, &hb.join("loomctl")).unwrap();
        assert_eq!(probe_in(Some(&source), &hb, Some(&local)), LoomctlStatus::NotInstalled { dest: hb.join("loomctl"), fallback: false });
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn falls_back_to_local_bin_when_homebrew_bin_is_missing_and_rejects_unset_home() {
        let root = tmp_root("fallback");
        let source = root.join("loomctl");
        std::fs::write(&source, b"bin").unwrap();
        let hb = root.join("missing/homebrew/bin");
        let local = root.join("home/.local/bin");

        assert_eq!(probe_in(Some(&source), &hb, Some(&local)), LoomctlStatus::NotInstalled { dest: local.join("loomctl"), fallback: true });
        assert_eq!(probe_in(Some(&source), &hb, None), LoomctlStatus::NoWritableDir);

        let installed = install_in(&source, &local.join("loomctl")).unwrap();
        assert_eq!(installed, LoomctlStatus::Installed { link: local.join("loomctl"), target: source.clone() });
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn never_overwrites_another_loom_symlink_or_regular_file() {
        let root = tmp_root("conflict");
        let source = root.join("Loom.app/Contents/MacOS/loomctl");
        let other = root.join("OtherApp/Loom.app/Contents/MacOS/loomctl");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::write(&source, b"ours").unwrap();
        std::fs::write(&other, b"other").unwrap();

        let hb = root.join("homebrew/bin");
        let local = root.join("home/.local/bin");
        std::fs::create_dir_all(&hb).unwrap();
        let dest = hb.join("loomctl");
        std::os::unix::fs::symlink(&other, &dest).unwrap();

        assert_eq!(probe_in(Some(&source), &hb, Some(&local)), LoomctlStatus::Conflict { existing: dest.clone(), points_to: Some(other.clone()) });
        install_in(&source, &dest).unwrap_err();
        assert!(remove_in(&source, &dest).is_err());
        // The other symlink is untouched.
        assert_eq!(std::fs::read_link(&dest).unwrap(), other);

        // Regular file conflict is also never overwritten.
        std::fs::remove_file(&dest).unwrap();
        std::fs::write(&dest, b"foreign-binary").unwrap();
        assert_eq!(probe_in(Some(&source), &hb, Some(&local)), LoomctlStatus::Conflict { existing: dest.clone(), points_to: None });
        install_in(&source, &dest).unwrap_err();
        assert_eq!(std::fs::read(&dest).unwrap(), b"foreign-binary");

        // If our own symlink already exists in ~/.local/bin, it remains visible and removable
        // even when a foreign loomctl later appears in /opt/homebrew/bin.
        std::fs::create_dir_all(&local).unwrap();
        let local_link = local.join("loomctl");
        std::os::unix::fs::symlink(&source, &local_link).unwrap();
        assert_eq!(probe_in(Some(&source), &hb, Some(&local)), LoomctlStatus::Installed { link: local_link.clone(), target: source.clone() });
        remove_in(&source, &local_link).unwrap();
        assert_eq!(probe_in(Some(&source), &hb, Some(&local)), LoomctlStatus::Conflict { existing: dest.clone(), points_to: None });
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn detects_git_branch_worktree_and_plain_folders() {
        let root = tmp_root("git-detect");
        let plain = root.join("notes");
        std::fs::create_dir_all(&plain).unwrap();
        assert_eq!(detect_git_branch(&plain), None);

        let repo = root.join("storefront");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        assert_eq!(detect_git_branch(&repo).as_deref(), Some("main"));
        let nested = repo.join("crates/web");
        std::fs::create_dir_all(&nested).unwrap();
        assert_eq!(detect_git_branch(&nested).as_deref(), Some("main"));

        std::fs::write(repo.join(".git/HEAD"), "abcdef1234567890\n").unwrap();
        assert_eq!(detect_git_branch(&repo).as_deref(), Some("abcdef1"));

        let wt_git = root.join("wt-git");
        std::fs::create_dir_all(&wt_git).unwrap();
        std::fs::write(wt_git.join("HEAD"), "ref: refs/heads/feat/onboarding\n").unwrap();
        let wt = root.join("wt-checkout");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_git.display())).unwrap();
        assert_eq!(detect_git_branch(&wt).as_deref(), Some("feat/onboarding"));

        let _ = std::fs::remove_dir_all(&root);
    }
}
