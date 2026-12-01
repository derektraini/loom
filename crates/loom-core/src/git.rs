//! Local git only. Loom never fetches, resets, prunes or deletes a branch, and pushes only through
//! the opt-in Open PR action (`crate::pr`), when a project turned pull requests on.
//! Worktree creation disables hooks, pins the base to a commit OID once, and is serialized.
//!
//! The one forced operation is [`worktree_remove_archived`] (`git worktree remove --force`), used
//! only to archive a fan-out candidate that was not picked, and only after a checkpoint of the
//! worktree was taken and verified to equal it file for file: the checkpoint holds everything the
//! removal discards, the branch stays, and reopening restores the files from it.

use crate::model::GitFacts;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

/// One worktree mutation at a time across the app (git's own locking is per-repo and noisy).
static WORKTREE_LOCK: Mutex<()> = Mutex::new(());

pub struct Out {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

pub fn git(dir: &Path, args: &[&str]) -> Result<Out> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(["-c", "core.hooksPath=/dev/null", "-c", "advice.detachedHead=false"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0");
    // Spawns are serialized app-wide: see `loom_engine::proc::spawn_locked`.
    let out = loom_engine::proc::output_locked(&mut cmd)
        .with_context(|| format!("run git {}", args.join(" ")))?;
    Ok(Out { ok: out.status.success(), stdout: String::from_utf8_lossy(&out.stdout).into_owned(), stderr: String::from_utf8_lossy(&out.stderr).into_owned() })
}

fn git_ok(dir: &Path, args: &[&str]) -> Result<String> {
    let o = git(dir, args)?;
    if !o.ok {
        bail!("git {}: {}", args.join(" "), o.stderr.trim());
    }
    Ok(o.stdout.trim().to_owned())
}

/// The repository's top-level directory, or an error if `path` is not inside a work tree.
pub fn toplevel(path: &Path) -> Result<PathBuf> {
    Ok(PathBuf::from(git_ok(path, &["rev-parse", "--show-toplevel"]).context("not a git repository")?))
}

pub fn current_branch(repo: &Path) -> Result<String> {
    let b = git_ok(repo, &["symbolic-ref", "--quiet", "--short", "HEAD"]).unwrap_or_default();
    if b.is_empty() { bail!("repository is in detached HEAD state; set a base branch for it") } else { Ok(b) }
}

/// Resolve a ref to a commit OID. Fails clearly on an unborn HEAD (a repo with no commits).
pub fn resolve_oid(repo: &Path, reference: &str) -> Result<String> {
    git_ok(repo, &["rev-parse", "--verify", "--quiet", &format!("{reference}^{{commit}}")])
        .map_err(|_| anyhow::anyhow!("cannot resolve `{reference}` to a commit (does the repository have any commits?)"))
}

pub fn branch_exists(repo: &Path, branch: &str) -> bool {
    git(repo, &["show-ref", "--verify", "--quiet", &format!("refs/heads/{branch}")]).map(|o| o.ok).unwrap_or(false)
}

/// `git worktree add -b <branch> <path> <base_oid>`: hooks off, serialized, never forced.
pub fn worktree_add(repo: &Path, branch: &str, path: &Path, base_oid: &str) -> Result<()> {
    let _guard = WORKTREE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if path.exists() {
        bail!("worktree path already exists: {}", path.display());
    }
    if branch_exists(repo, branch) {
        bail!("branch {branch} already exists");
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let p = path.to_string_lossy();
    git_ok(repo, &["worktree", "add", "-b", branch, &p, base_oid]).with_context(|| format!("create worktree {p}"))?;
    Ok(())
}

/// `git worktree add <path> <branch>` for a branch that already exists (reopening an archived
/// fan-out candidate). Hooks off, serialized, never forced.
pub fn worktree_add_existing(repo: &Path, branch: &str, path: &Path) -> Result<()> {
    let _guard = WORKTREE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if path.exists() {
        bail!("worktree path already exists: {}", path.display());
    }
    if !branch_exists(repo, branch) {
        bail!("branch {branch} no longer exists");
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let p = path.to_string_lossy();
    git_ok(repo, &["worktree", "add", &p, branch]).with_context(|| format!("create worktree {p}"))?;
    Ok(())
}

/// Remove an archived candidate's worktree: `git worktree remove --force`. The caller must first
/// have checkpointed the worktree and verified the checkpoint equals it (see the module header).
/// The branch is kept. Serialized like every worktree mutation.
pub fn worktree_remove_archived(repo: &Path, path: &Path) -> Result<()> {
    let _guard = WORKTREE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let p = path.to_string_lossy();
    git_ok(repo, &["worktree", "remove", "--force", &p]).with_context(|| format!("remove worktree {p}"))?;
    Ok(())
}

/// Is `commit` reachable from `branch` (merged into it)?
pub fn is_ancestor(repo: &Path, commit: &str, branch: &str) -> bool {
    git(repo, &["merge-base", "--is-ancestor", commit, branch]).map(|o| o.ok).unwrap_or(false)
}

/// The unified diff between two commits, run in the main repository (an archived candidate has
/// no worktree; its last checkpoint is a commit there).
pub fn diff_commits(repo: &Path, from: &str, to: &str) -> Result<String> {
    Ok(git(repo, &["diff", "--no-color", "--no-ext-diff", from, to])?.stdout)
}

/// Ignored files in a worktree (what a checkpoint does not keep), as git lists them.
pub fn ignored_files(worktree: &Path) -> Vec<String> {
    git_ok(worktree, &["status", "--porcelain", "--ignored=matching", "--untracked-files=all"]).unwrap_or_default().lines().filter_map(|l| l.strip_prefix("!! ")).map(str::to_owned).collect()
}

/// Commits ahead of the pinned base, uncommitted changes, and whether the work has landed on
/// the base branch (observed, so a merge done outside the app is noticed too).
pub fn facts(worktree: &Path, base_oid: &str, repo: &Path, base_branch: &str) -> GitFacts {
    let ahead = git_ok(worktree, &["rev-list", "--count", &format!("{base_oid}..HEAD")]).ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    let dirty = git_ok(worktree, &["status", "--porcelain"]).map(|s| !s.is_empty()).unwrap_or(false);
    let landed = ahead > 0
        && !dirty
        && git_ok(worktree, &["rev-parse", "HEAD"]).ok().is_some_and(|head| git(repo, &["merge-base", "--is-ancestor", &head, base_branch]).map(|o| o.ok).unwrap_or(false));
    GitFacts { ahead, dirty, landed }
}

/// Everything the thread changed relative to its pinned base: commits, staged, unstaged and
/// untracked files, as one unified diff.
pub fn diff(worktree: &Path, base_oid: &str) -> Result<String> {
    let mut out = git(worktree, &["diff", "--no-color", "--no-ext-diff", base_oid])?.stdout;
    let untracked = git_ok(worktree, &["ls-files", "--others", "--exclude-standard"]).unwrap_or_default();
    for f in untracked.lines().filter(|l| !l.is_empty()).take(200) {
        // `--no-index` exits 1 when files differ; that is the success case here.
        if let Ok(o) = git(worktree, &["diff", "--no-color", "--no-ext-diff", "--no-index", "--", "/dev/null", f]) {
            out.push_str(&o.stdout);
        }
    }
    Ok(out)
}

pub fn changed_files(worktree: &Path, base_oid: &str) -> Vec<String> {
    let mut v: Vec<String> = git_ok(worktree, &["diff", "--name-only", base_oid]).unwrap_or_default().lines().map(str::to_owned).collect();
    v.extend(git_ok(worktree, &["ls-files", "--others", "--exclude-standard"]).unwrap_or_default().lines().map(str::to_owned));
    v.retain(|l| !l.is_empty());
    v.sort();
    v.dedup();
    v
}

pub enum MergeOutcome {
    Merged,
    Conflict(Vec<String>),
}

/// Why the in-app merge is unavailable, if it is. The Review screen shows this text.
pub fn merge_blocker(repo: &Path, base: &str) -> Option<String> {
    match current_branch(repo) {
        Ok(b) if b == base => {}
        Ok(b) => return Some(format!("The repository is on `{b}`, not `{base}`.")),
        Err(e) => return Some(e.to_string()),
    }
    match git_ok(repo, &["status", "--porcelain", "--untracked-files=no"]) {
        Ok(s) if s.is_empty() => None,
        Ok(_) => Some("The repository has uncommitted changes.".into()),
        Err(e) => Some(e.to_string()),
    }
}

/// `git merge --no-ff <branch>` in the main checkout. Only when it is clean and on `base`.
/// On conflict the merge is aborted and the conflicting paths are returned.
pub fn merge(repo: &Path, base: &str, branch: &str) -> Result<MergeOutcome> {
    if let Some(why) = merge_blocker(repo, base) {
        bail!("{why}");
    }
    let msg = format!("Merge {branch} (Loom)");
    let o = git(repo, &["-c", "user.name=Loom", "-c", "user.email=loom@localhost", "merge", "--no-ff", "--no-edit", "-m", &msg, branch])?;
    if o.ok {
        return Ok(MergeOutcome::Merged);
    }
    let conflicts: Vec<String> = git_ok(repo, &["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default().lines().map(str::to_owned).filter(|l| !l.is_empty()).collect();
    let _ = git(repo, &["merge", "--abort"]);
    if conflicts.is_empty() {
        bail!("merge failed: {}", o.stderr.trim());
    }
    Ok(MergeOutcome::Conflict(conflicts))
}

/// Is `name` an existing local branch with a well-formed name? A base supplied by the model must
/// pass this: a bare `rev-parse` would also accept revision expressions.
pub fn is_local_branch(repo: &Path, name: &str) -> bool {
    !name.is_empty() && !name.starts_with('-') && git(repo, &["check-ref-format", "--branch", name]).map(|o| o.ok).unwrap_or(false) && branch_exists(repo, name)
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// A command the user can paste into a terminal. Every argument is single-quoted.
pub fn merge_command(repo: &Path, base: &str, branch: &str) -> String {
    let r = sh_quote(&repo.to_string_lossy());
    format!("git -C {r} checkout {} && git -C {r} merge --no-ff {}", sh_quote(base), sh_quote(branch))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::store::temp_home;
    use std::fs;

    pub(crate) fn init_repo(dir: &Path) {
        fs::create_dir_all(dir).unwrap();
        let run = |args: &[&str]| assert!(git(dir, args).unwrap().ok, "git {args:?}");
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "user.name", "Test"]);
        run(&["config", "user.email", "test@example.invalid"]);
        fs::write(dir.join("README.md"), "hello\n").unwrap();
        run(&["add", "-A"]);
        run(&["commit", "-q", "-m", "init"]);
    }

    fn commit(dir: &Path, file: &str, content: &str, msg: &str) {
        fs::write(dir.join(file), content).unwrap();
        assert!(git(dir, &["add", "-A"]).unwrap().ok);
        assert!(git(dir, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "commit", "-q", "-m", msg]).unwrap().ok);
    }

    #[test]
    fn worktrees_are_isolated_branches_from_a_pinned_base() {
        let home = temp_home("git1");
        let repo = home.join("repo");
        init_repo(&repo);
        // A dirty main checkout is neither the base nor disturbed.
        fs::write(repo.join("dirty.txt"), "wip").unwrap();
        let base = resolve_oid(&repo, "main").unwrap();
        let (a, b) = (home.join("wt/a"), home.join("wt/b"));
        worktree_add(&repo, "loom/t-0001-a", &a, &base).unwrap();
        worktree_add(&repo, "loom/t-0002-b", &b, &base).unwrap();
        assert!(!a.join("dirty.txt").exists());
        commit(&a, "same.txt", "from a\n", "a");
        fs::write(b.join("same.txt"), "from b\n").unwrap();
        let fa = facts(&a, &base, &repo, "main");
        let fb = facts(&b, &base, &repo, "main");
        assert_eq!((fa.ahead, fa.dirty, fa.landed), (1, false, false));
        assert_eq!((fb.ahead, fb.dirty), (0, true));
        assert_eq!(fs::read_to_string(repo.join("dirty.txt")).unwrap(), "wip");
        // Untracked files show up in the review diff.
        let d = diff(&b, &base).unwrap();
        assert!(d.contains("+from b"), "{d}");
        assert_eq!(changed_files(&b, &base), vec!["same.txt"]);
        // Collisions fail safely.
        assert!(worktree_add(&repo, "loom/t-0001-a", &home.join("wt/c"), &base).is_err());
        assert!(worktree_add(&repo, "loom/t-0003-c", &a, &base).is_err());
    }

    #[test]
    fn merge_requires_a_clean_checkout_on_base_and_aborts_on_conflict() {
        let home = temp_home("git2");
        let repo = home.join("repo");
        init_repo(&repo);
        let base = resolve_oid(&repo, "main").unwrap();
        let wt = home.join("wt/a");
        worktree_add(&repo, "loom/a", &wt, &base).unwrap();
        commit(&wt, "README.md", "from thread\n", "thread edit");

        fs::write(repo.join("README.md"), "uncommitted\n").unwrap();
        assert!(merge_blocker(&repo, "main").unwrap().contains("uncommitted"));
        assert!(merge(&repo, "main", "loom/a").is_err());

        // A conflicting commit on main: merge reports the path and leaves main clean.
        commit(&repo, "README.md", "from main\n", "main edit");
        match merge(&repo, "main", "loom/a").unwrap() {
            MergeOutcome::Conflict(paths) => assert_eq!(paths, vec!["README.md"]),
            MergeOutcome::Merged => panic!("expected a conflict"),
        }
        assert!(merge_blocker(&repo, "main").is_none(), "merge --abort left the checkout clean");
        assert_eq!(fs::read_to_string(repo.join("README.md")).unwrap(), "from main\n");

        // A non-conflicting branch merges and is then observed as landed.
        let wt2 = home.join("wt/b");
        worktree_add(&repo, "loom/b", &wt2, &resolve_oid(&repo, "main").unwrap()).unwrap();
        let base2 = resolve_oid(&repo, "main").unwrap();
        commit(&wt2, "new.txt", "n\n", "add new");
        assert!(matches!(merge(&repo, "main", "loom/b").unwrap(), MergeOutcome::Merged));
        assert!(facts(&wt2, &base2, &repo, "main").landed);
        assert!(branch_exists(&repo, "loom/b"), "branches are never deleted");
    }

    #[test]
    fn a_base_must_be_a_real_branch_and_the_merge_command_is_quoted() {
        let home = temp_home("git4");
        let repo = home.join("repo");
        init_repo(&repo);
        assert!(is_local_branch(&repo, "main"));
        for bad in ["", "-x", "HEAD~1", "main^{/.*$(touch pwned)*}", "nope", "main; rm -rf /"] {
            assert!(!is_local_branch(&repo, bad), "{bad:?} must not be accepted as a base");
        }
        let cmd = merge_command(Path::new("/tmp/it's here"), "main", "loom/x/$(evil)");
        assert!(cmd.contains("'/tmp/it'\\''s here'") && cmd.contains("'loom/x/$(evil)'"), "{cmd}");
    }

    #[test]
    fn an_empty_repository_fails_with_a_clear_message() {
        let home = temp_home("git3");
        let repo = home.join("empty");
        fs::create_dir_all(&repo).unwrap();
        assert!(git(&repo, &["init", "-q", "-b", "main"]).unwrap().ok);
        let err = resolve_oid(&repo, "main").unwrap_err().to_string();
        assert!(err.contains("any commits"), "{err}");
        assert!(toplevel(&home.join("nope")).is_err());
    }
}
