//! Loom Dev › Rebuild & Relaunch, step 0: bring the Loom Dev checkout to the newer of its local
//! branch and that branch on its remote, before the build.
//!
//! - Fetch the branch's upstream (or `origin/<branch>`), with a timeout. It moves only the
//!   remote-tracking ref, so it is safe in any state.
//! - Remote strictly ahead and no uncommitted changes: `git merge --ff-only`.
//! - Local ahead or equal: build local as-is.
//! - Uncommitted changes, diverged history, a refused fast-forward, or an unreachable remote:
//!   leave the checkout as-is and report the block so the app can stop and ask before building a
//!   stale local checkout.
//! - Detached HEAD, no remote, or no such remote branch: skip sync and build local as-is.
//!
//! Nothing here resets, rebases, stashes, checks out or forces. The only change to the checkout is
//! the fast-forward, and git refuses that itself if it would overwrite a file.

use crate::git;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// How long the fetch may take before it counts as offline.
pub const FETCH_TIMEOUT: Duration = git::FETCH_TIMEOUT;

/// What the sync did. Every outcome except [`Synced::Pulled`] leaves the checkout as it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Synced {
    /// Fast-forwarded `commits` commits from `upstream`.
    Pulled {
        branch: String,
        upstream: String,
        commits: usize,
    },
    UpToDate {
        branch: String,
        upstream: String,
    },
    /// Local has `commits` commits the remote does not, and lacks none of the remote's.
    LocalAhead {
        branch: String,
        upstream: String,
        commits: usize,
    },
    /// The remote is `behind` commits ahead, but `changes` tracked files have uncommitted changes.
    Dirty {
        branch: String,
        upstream: String,
        behind: usize,
        changes: usize,
        files: Vec<String>,
    },
    /// Each side has commits the other does not.
    Diverged {
        branch: String,
        upstream: String,
        ahead: usize,
        behind: usize,
    },
    /// The remote is ahead and the tree is clean, but git refused the fast-forward.
    Refused {
        branch: String,
        upstream: String,
        behind: usize,
        reason: String,
    },
    /// The fetch failed or timed out.
    Offline {
        branch: String,
        remote: String,
        reason: String,
    },
    /// Nothing to compare with (detached HEAD, no remote, no such remote branch, not a checkout).
    Skipped {
        reason: String,
    },
}

impl Synced {
    /// True when the remote could not be checked or fast-forwarded, so proceeding would build a
    /// stale local checkout without the user's consent.
    pub fn is_blocked(&self) -> bool {
        matches!(
            self,
            Synced::Dirty { .. }
                | Synced::Diverged { .. }
                | Synced::Refused { .. }
                | Synced::Offline { .. }
        )
    }

    /// Format up to two dirty file names for a concise status message.
    pub fn dirty_files_note(changes: usize, files: &[String]) -> String {
        let count = crate::words::plural(changes, "file");
        match files {
            [] => format!("{count} uncommitted"),
            [one] => format!("{count} uncommitted ({one})"),
            [a, b] => format!("{count} uncommitted ({a}, {b})"),
            [a, b, rest @ ..] => {
                format!("{count} uncommitted ({a}, {b}, and {} more)", rest.len())
            }
        }
    }

    /// The toast's sync note.
    pub fn summary(&self) -> String {
        let n = |k: usize| crate::words::plural(k, "commit");
        match self {
            Synced::Pulled {
                upstream, commits, ..
            } => format!("Pulled {} from {upstream}.", n(*commits)),
            Synced::UpToDate { upstream, .. } => format!("Up to date with {upstream}."),
            Synced::LocalAhead {
                branch,
                upstream,
                commits,
            } => format!(
                "Building local {branch}: {} ahead of {upstream}.",
                n(*commits)
            ),
            Synced::Dirty {
                branch,
                upstream,
                behind,
                changes,
                files,
            } => format!(
                "Kept local {branch}: {}. {upstream} is {} ahead.",
                Self::dirty_files_note(*changes, files),
                n(*behind)
            ),
            Synced::Diverged {
                branch,
                upstream,
                ahead,
                behind,
            } => format!(
                "Kept local {branch}: it has diverged from {upstream} ({ahead} local, {behind} remote)."
            ),
            Synced::Refused {
                branch,
                upstream,
                reason,
                ..
            } => {
                format!("Kept local {branch}: git would not fast-forward to {upstream} ({reason}).")
            }
            Synced::Offline {
                branch,
                remote,
                reason,
            } => format!("Kept local {branch}: could not reach {remote} ({reason})."),
            Synced::Skipped { reason } => format!("Kept local commits: {reason}."),
        }
    }
}

/// Fetch, compare and maybe fast-forward `repo`, which must be the top of a work tree. `log`
/// receives the commands as they run.
pub fn sync(repo: &Path, timeout: Duration, log: impl FnMut(String)) -> Synced {
    sync_with_path(repo, None, timeout, log)
}

struct SyncTarget {
    branch: String,
    remote: String,
    remote_branch: String,
    upstream: String,
    tracking: String,
}

fn resolve_sync_target(repo: &Path, path: Option<&str>) -> Result<SyncTarget, Synced> {
    let skip = |reason: &str| Synced::Skipped { reason: reason.to_owned() };
    match git::toplevel(repo) {
        // Never act on a repository the checkout merely sits inside.
        Ok(top) if same_dir(&top, repo) => {}
        _ => return Err(skip("not a git checkout")),
    }
    let Some(branch) = out(repo, path, &["symbolic-ref", "--quiet", "--short", "HEAD"]) else {
        return Err(skip("HEAD is detached"));
    };
    if out(repo, path, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]).is_none() {
        return Err(skip("the branch has no commits"));
    }
    let remote = match out(repo, path, &["config", &format!("branch.{branch}.remote")]) {
        Some(r) if r != "." => r,
        Some(_) => return Err(skip(&format!("{branch} tracks a local branch"))),
        None if out(repo, path, &["remote"]).is_some_and(|r| r.lines().any(|l| l == "origin")) => "origin".to_owned(),
        None => return Err(skip("the checkout has no remote")),
    };
    let remote_branch = out(repo, path, &["config", &format!("branch.{branch}.merge")])
        .map(|m| m.strip_prefix("refs/heads/").unwrap_or(&m).to_owned())
        .unwrap_or_else(|| branch.clone());
    let upstream = format!("{remote}/{remote_branch}");
    let tracking = format!("refs/remotes/{remote}/{remote_branch}");
    Ok(SyncTarget { branch, remote, remote_branch, upstream, tracking })
}

fn ahead_behind(repo: &Path, path: Option<&str>, tracking: &str) -> Option<(usize, usize)> {
    out(repo, path, &["rev-list", "--left-right", "--count", &format!("HEAD...{tracking}")]).and_then(|s| {
        let mut it = s.split_whitespace().map(|v| v.parse::<usize>().ok());
        Some((it.next()??, it.next()??))
    })
}

/// Like [`sync`], passing `path` as `PATH` to git and its credential helpers when provided (needed
/// when Loom Dev is launched via `open` or Finder, which gives it macOS's minimal launchd `PATH`).
pub fn sync_with_path(
    repo: &Path,
    path: Option<&str>,
    timeout: Duration,
    mut log: impl FnMut(String),
) -> Synced {
    let target = match resolve_sync_target(repo, path) {
        Ok(t) => t,
        Err(skipped) => return skipped,
    };
    let SyncTarget { branch, remote, remote_branch, upstream, tracking } = target;
    log(format!("git fetch {remote} {remote_branch}"));
    match git::fetch_ref(repo, path, &remote, &format!("+refs/heads/{remote_branch}:{tracking}"), timeout) {
        Ok(()) => {}
        Err(git::FetchError::NoBranch | git::FetchError::NoRemote) => {
            return Synced::Skipped { reason: format!("{remote} has no branch {remote_branch}") };
        }
        Err(git::FetchError::Failed(reason)) => {
            log(format!("fetch failed: {reason}"));
            return Synced::Offline { branch, remote, reason };
        }
    }
    let Some((ahead, behind)) = ahead_behind(repo, path, &tracking) else {
        return Synced::Skipped { reason: format!("could not compare {branch} with {upstream}") };
    };
    match (ahead, behind) {
        (0, 0) => return Synced::UpToDate { branch, upstream },
        (a, 0) => return Synced::LocalAhead { branch, upstream, commits: a },
        (a, b) if a > 0 => return Synced::Diverged { branch, upstream, ahead: a, behind: b },
        _ => {}
    }
    let files = dirty_tracked_files(repo, path);
    if !files.is_empty() {
        return Synced::Dirty { branch, upstream, behind, changes: files.len(), files };
    }
    log(format!("git merge --ff-only {upstream}"));
    match run_git(repo, path, &["merge", "--ff-only", "--quiet", &tracking]) {
        Ok(o) if o.ok => Synced::Pulled { branch, upstream, commits: behind },
        Ok(o) => Synced::Refused { branch, upstream, behind, reason: first_line(&o.stderr) },
        Err(e) => Synced::Refused { branch, upstream, behind, reason: format!("{e:#}") },
    }
}

fn run_git(repo: &Path, path: Option<&str>, args: &[&str]) -> anyhow::Result<git::Out> {
    let Some(p) = path else {
        return git::git(repo, args);
    };
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "advice.detachedHead=false",
        ])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("PATH", p);
    let out = loom_engine::proc::output_locked(&mut cmd)?;
    Ok(git::Out {
        ok: out.status.success(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

/// Trimmed stdout of a git command that succeeded with output.
fn out(repo: &Path, path: Option<&str>, args: &[&str]) -> Option<String> {
    run_git(repo, path, args)
        .ok()
        .filter(|o| o.ok)
        .map(|o| o.stdout.trim().to_owned())
        .filter(|s| !s.is_empty())
}

/// Tracked files with uncommitted changes (`git status --porcelain --untracked-files=no`),
/// preserving leading status columns so paths are not clipped.
fn dirty_tracked_files(repo: &Path, path: Option<&str>) -> Vec<String> {
    run_git(repo, path, &["status", "--porcelain", "--untracked-files=no"])
        .ok()
        .filter(|o| o.ok)
        .map(|o| {
            o.stdout
                .lines()
                .filter(|l| !l.is_empty())
                .map(|l| l.get(3..).unwrap_or(l).trim().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

fn first_line(s: &str) -> String {
    let line = s
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("no details");
    line.strip_prefix("fatal: ")
        .or_else(|| line.strip_prefix("error: "))
        .unwrap_or(line)
        .chars()
        .take(160)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::Instant;

    /// git with no user or system config, so commits never open a signing prompt.
    fn sh(dir: &Path, args: &[&str]) -> String {
        let o = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).trim().to_owned()
    }

    fn commit(dir: &Path, file: &str) {
        std::fs::write(dir.join(file), file).unwrap();
        sh(dir, &["add", file]);
        sh(dir, &["commit", "-q", "-m", file]);
    }

    fn tmp(tag: &str) -> PathBuf {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let p = std::env::temp_dir().join(format!(
            "loom-devsync-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    /// A bare `origin` with one commit on main, a clone of it (`local`), and a second clone
    /// (`other`) that stands in for a merge on GitHub.
    fn setup(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let root = tmp(tag);
        let (origin, local, other) = (
            root.join("origin.git"),
            root.join("local"),
            root.join("other"),
        );
        sh(&root, &["init", "-q", "--bare", "origin.git"]);
        sh(&root, &["clone", "-q", origin.to_str().unwrap(), "local"]);
        commit(&local, "a");
        sh(&local, &["push", "-q", "-u", "origin", "main"]);
        sh(&root, &["clone", "-q", origin.to_str().unwrap(), "other"]);
        (origin, local, other)
    }

    fn remote_commit(other: &Path, file: &str) {
        commit(other, file);
        sh(other, &["push", "-q", "origin", "main"]);
    }

    fn run(repo: &Path) -> Synced {
        sync(repo, Duration::from_secs(10), |_| {})
    }

    #[test]
    fn remote_newer_fast_forwards() {
        let (_, local, other) = setup("remote-newer");
        remote_commit(&other, "b");
        remote_commit(&other, "c");
        let s = run(&local);
        assert_eq!(
            s,
            Synced::Pulled {
                branch: "main".into(),
                upstream: "origin/main".into(),
                commits: 2
            }
        );
        assert_eq!(s.summary(), "Pulled 2 commits from origin/main.");
        assert_eq!(
            sh(&local, &["rev-parse", "HEAD"]),
            sh(&other, &["rev-parse", "HEAD"])
        );
        assert!(local.join("c").is_file());
        // A second run has nothing to do.
        assert_eq!(
            run(&local),
            Synced::UpToDate {
                branch: "main".into(),
                upstream: "origin/main".into()
            }
        );
    }

    #[test]
    fn local_newer_is_kept() {
        let (_, local, _) = setup("local-newer");
        commit(&local, "mine");
        let head = sh(&local, &["rev-parse", "HEAD"]);
        let s = run(&local);
        assert_eq!(
            s,
            Synced::LocalAhead {
                branch: "main".into(),
                upstream: "origin/main".into(),
                commits: 1
            }
        );
        assert_eq!(
            s.summary(),
            "Building local main: 1 commit ahead of origin/main."
        );
        assert_eq!(sh(&local, &["rev-parse", "HEAD"]), head);
    }

    #[test]
    fn diverged_keeps_local_commits() {
        let (_, local, other) = setup("diverged");
        commit(&local, "mine");
        remote_commit(&other, "theirs");
        let head = sh(&local, &["rev-parse", "HEAD"]);
        let s = run(&local);
        assert_eq!(
            s,
            Synced::Diverged {
                branch: "main".into(),
                upstream: "origin/main".into(),
                ahead: 1,
                behind: 1
            }
        );
        assert!(
            s.summary().contains("diverged from origin/main"),
            "{}",
            s.summary()
        );
        assert_eq!(sh(&local, &["rev-parse", "HEAD"]), head);
        // The fetch still moved the remote-tracking ref, so a later manual merge sees it.
        assert_eq!(
            sh(&local, &["rev-parse", "origin/main"]),
            sh(&other, &["rev-parse", "HEAD"])
        );
    }

    #[test]
    fn uncommitted_changes_block_the_fast_forward() {
        let (_, local, other) = setup("dirty");
        remote_commit(&other, "b");
        std::fs::write(local.join("a"), "edited, not committed").unwrap();
        let head = sh(&local, &["rev-parse", "HEAD"]);
        let s = run(&local);
        assert_eq!(
            s,
            Synced::Dirty {
                branch: "main".into(),
                upstream: "origin/main".into(),
                behind: 1,
                changes: 1,
                files: vec!["a".into()],
            }
        );
        assert!(s.is_blocked());
        assert_eq!(
            s.summary(),
            "Kept local main: 1 file uncommitted (a). origin/main is 1 commit ahead."
        );
        assert_eq!(sh(&local, &["rev-parse", "HEAD"]), head);
        assert_eq!(
            std::fs::read_to_string(local.join("a")).unwrap(),
            "edited, not committed"
        );
    }

    #[test]
    fn sync_with_path_forwards_path_to_git_fetch() {
        use std::os::unix::fs::PermissionsExt;
        let (origin, local, other) = setup("with-path");
        remote_commit(&other, "b");
        // A helper binary only reachable via the explicit `path` argument (simulating a
        // Finder-launched app whose own PATH lacks Homebrew where `gh` lives).
        let bin = tmp("with-path-bin");
        let marker = bin.join("called");
        let helper = bin.join("loom-test-upload-pack");
        let script = format!(
            "#!/bin/sh\necho ok > '{}'\nexec git-upload-pack \"$@\"\n",
            marker.display()
        );
        std::fs::write(&helper, script).unwrap();
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
        sh(
            &local,
            &["config", "remote.origin.uploadpack", "loom-test-upload-pack"],
        );
        // Without `bin` on PATH, fetch fails as Offline.
        let offline = sync_with_path(
            &local,
            Some("/usr/bin:/bin"),
            Duration::from_secs(10),
            |_| {},
        );
        assert!(matches!(offline, Synced::Offline { .. }), "{offline:?}");
        assert!(offline.is_blocked());
        // With `bin` on PATH, fetch succeeds and fast-forwards.
        let full_path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into())
        );
        let pulled = sync_with_path(&local, Some(&full_path), Duration::from_secs(10), |_| {});
        assert_eq!(
            pulled,
            Synced::Pulled {
                branch: "main".into(),
                upstream: "origin/main".into(),
                commits: 1
            }
        );
        assert!(!pulled.is_blocked());
        assert!(marker.is_file(), "upload-pack helper on provided PATH ran");
        let _ = origin;
    }

    #[test]
    fn an_untracked_file_in_the_way_is_refused_not_overwritten() {
        let (_, local, other) = setup("untracked");
        remote_commit(&other, "b");
        std::fs::write(local.join("b"), "my own b").unwrap();
        let s = run(&local);
        assert!(matches!(s, Synced::Refused { behind: 1, .. }), "{s:?}");
        assert_eq!(
            std::fs::read_to_string(local.join("b")).unwrap(),
            "my own b"
        );
    }

    #[test]
    fn an_unreachable_remote_builds_local() {
        let (origin, local, _) = setup("offline");
        commit(&local, "mine");
        std::fs::rename(&origin, origin.with_extension("gone")).unwrap();
        let s = run(&local);
        assert!(
            matches!(&s, Synced::Offline { remote, .. } if remote == "origin"),
            "{s:?}"
        );
        assert!(
            s.summary()
                .starts_with("Kept local main: could not reach origin"),
            "{}",
            s.summary()
        );
    }

    #[test]
    fn a_hung_fetch_times_out() {
        let (_, local, _) = setup("hung");
        // A transport that never answers: git runs `sleep 30` as the remote end.
        sh(&local, &["remote", "set-url", "origin", "ext::sleep 30"]);
        sh(&local, &["config", "protocol.ext.allow", "always"]);
        let t = Instant::now();
        let s = sync(&local, Duration::from_millis(600), |_| {});
        assert!(
            matches!(&s, Synced::Offline { reason, .. } if reason.contains("no answer")),
            "{s:?}"
        );
        assert!(
            t.elapsed() < Duration::from_secs(10),
            "gave up in time: {:?}",
            t.elapsed()
        );
    }

    #[test]
    fn nothing_to_compare_is_skipped() {
        let root = tmp("skip");
        sh(&root, &["init", "-q", "solo"]);
        let solo = root.join("solo");
        commit(&solo, "a");
        assert_eq!(
            run(&solo).summary(),
            "Kept local commits: the checkout has no remote."
        );
        // A folder inside another checkout is not a checkout of its own.
        std::fs::create_dir_all(solo.join("sub")).unwrap();
        assert_eq!(
            run(&solo.join("sub")),
            Synced::Skipped {
                reason: "not a git checkout".into()
            }
        );
        let head = sh(&solo, &["rev-parse", "HEAD"]);
        sh(&solo, &["checkout", "-q", "--detach", &head]);
        assert_eq!(
            run(&solo),
            Synced::Skipped {
                reason: "HEAD is detached".into()
            }
        );
        let (_, local, _) = setup("no-branch");
        sh(&local, &["checkout", "-q", "-b", "topic"]);
        sh(&local, &["config", "branch.topic.remote", "origin"]);
        assert_eq!(
            run(&local),
            Synced::Skipped {
                reason: "origin has no branch topic".into()
            }
        );
    }
}
