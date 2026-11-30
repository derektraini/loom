//! Per-turn checkpoints: the worktree's full state after every turn, kept in a hidden git ref,
//! with the transcript position and session recorded beside it in the thread's store.
//!
//! A snapshot is a commit made through a *temporary index*: it captures tracked, staged, unstaged
//! and untracked (not ignored) files without touching the worktree's own index, its `HEAD` or
//! its branch. Checkpoints live under `refs/loom/checkpoints/…`, which is not a branch namespace:
//! `git branch`, `git log <branch>` and a merge never see them.
//!
//! Restoring makes the worktree's files equal a checkpoint's tree: files it holds are written,
//! files created since are removed. It never moves `HEAD`, never rewrites history and never
//! forces: the caller first checks that nothing changed outside the thread, and takes a
//! "before revert" checkpoint, so every revert can itself be reverted.

use crate::model::ThreadState;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// One row of a thread's `checkpoints.jsonl`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Checkpoint {
    pub id: u64,
    pub ts: i64,
    /// The turn this checkpoint closes (0 = the thread's starting point).
    pub turn: u32,
    /// `start`, `turn`, or `before_revert`.
    pub kind: String,
    /// One line: what the turn did, or what the revert was.
    pub summary: String,
    /// Files that differ from the previous checkpoint.
    #[serde(default)]
    pub files_changed: u32,
    /// The last transcript item that belongs to this checkpoint.
    pub transcript_n: u64,
    /// The snapshot commit and the ref that keeps it. `None`: this thread has no file snapshots.
    #[serde(default)]
    pub oid: Option<String>,
    #[serde(default)]
    pub refname: Option<String>,
    /// The provider session the thread was on, and how many turns it had completed.
    pub native_session_id: String,
    #[serde(default)]
    pub session_turns: u32,
    /// The provider session existed at that point (it had been spawned at least once).
    #[serde(default)]
    pub started: bool,
    #[serde(default)]
    pub cost_checkpoint_usd: f64,
    /// The thread's state and reason at the checkpoint (restored by a chat revert).
    pub state: ThreadState,
    #[serde(default)]
    pub reason: String,
    /// The provider that session belongs to (empty in rows written before provider handoff).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub provider: String,
}

/// What a revert puts back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RevertWhat {
    /// The worktree's files; the conversation stays.
    Files,
    /// The conversation (and the agent's memory of it); the files stay.
    Chat,
    Both,
}

impl RevertWhat {
    pub fn files(self) -> bool {
        matches!(self, RevertWhat::Files | RevertWhat::Both)
    }
    pub fn chat(self) -> bool {
        matches!(self, RevertWhat::Chat | RevertWhat::Both)
    }
    pub fn words(self) -> &'static str {
        match self {
            RevertWhat::Files => "files",
            RevertWhat::Chat => "chat",
            RevertWhat::Both => "files and chat",
        }
    }
}

/// The ref that keeps a turn's snapshot. The project slug is part of the name so two projects
/// that share a repository cannot collide on thread ids.
pub fn refname(slug: &str, tid: &str, turn: u32, before_revert: Option<u64>) -> String {
    match before_revert {
        None => format!("{}{turn:04}", ref_prefix(slug, tid)),
        Some(id) => format!("{}{turn:04}-before-revert-{id}", ref_prefix(slug, tid)),
    }
}

pub fn ref_prefix(slug: &str, tid: &str) -> String {
    format!("refs/loom/checkpoints/{slug}/{tid}/")
}

pub fn project_ref_prefix(slug: &str) -> String {
    format!("refs/loom/checkpoints/{slug}/")
}

/// Where a thread's file snapshots are kept.
#[derive(Clone, Debug)]
pub struct Snapshots {
    /// The folder whose files are captured and restored. Nothing outside it is ever written.
    work_tree: PathBuf,
    /// `None`: the worktree's own repository (code threads). `Some`: a private bare repository
    /// in the thread's folder (research threads, whose work folder is not a git repository).
    git_dir: Option<PathBuf>,
}

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Checkpoints run on the hub thread at the end of a turn. A git that never returns (a stale
/// lock, a prompt, a dying disk) must cost one checkpoint, not the whole app: past this it is
/// killed and the checkpoint is reported as failed.
const GIT_TIMEOUT: Duration = Duration::from_secs(120);

/// Run a command to completion, or kill it at `limit`. Output is read on threads so a chatty
/// child cannot fill a pipe and stall.
fn run_bounded(mut c: Command, limit: Duration) -> Result<std::process::Output> {
    use std::io::Read;
    use std::process::Stdio;
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = loom_engine::proc::spawn_locked(&mut c)?;
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            buf
        })
    };
    let out = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let deadline = Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("it did not finish within {} s and was stopped", limit.as_secs());
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    Ok(std::process::Output { status, stdout: out.join().unwrap_or_default(), stderr: err.join().unwrap_or_default() })
}

struct TempIndex(PathBuf);

impl TempIndex {
    fn new() -> TempIndex {
        let n = TMP_SEQ.fetch_add(1, Ordering::SeqCst);
        TempIndex(std::env::temp_dir().join(format!("loom-index-{}-{n}", std::process::id())))
    }
}

impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_file(self.0.with_extension("lock"));
    }
}

impl Snapshots {
    /// Snapshots of a git worktree, kept as hidden refs in its repository.
    pub fn for_worktree(worktree: &Path) -> Snapshots {
        Snapshots { work_tree: worktree.to_path_buf(), git_dir: None }
    }

    /// Snapshots of a plain folder, kept in a private bare repository beside the thread.
    pub fn private(git_dir: &Path, work_tree: &Path) -> Result<Snapshots> {
        if !git_dir.join("HEAD").exists() {
            std::fs::create_dir_all(git_dir)?;
            let out = loom_engine::proc::output_locked(Command::new("git").args(["init", "-q", "--bare"]).arg(git_dir)).context("run git init")?;
            if !out.status.success() {
                bail!("git init: {}", String::from_utf8_lossy(&out.stderr).trim());
            }
        }
        Ok(Snapshots { work_tree: work_tree.to_path_buf(), git_dir: Some(git_dir.to_path_buf()) })
    }

    fn git(&self, index: Option<&TempIndex>, args: &[&str]) -> Result<String> {
        let mut c = Command::new("git");
        if let Some(dir) = &self.git_dir {
            c.arg("--git-dir").arg(dir).arg("--work-tree").arg(&self.work_tree);
        }
        c.args(["-c", "core.hooksPath=/dev/null", "-c", "user.name=Loom", "-c", "user.email=loom@localhost", "-c", "commit.gpgsign=false", "-c", "core.quotepath=off"]);
        c.args(args).current_dir(&self.work_tree).env("GIT_TERMINAL_PROMPT", "0").env("GIT_OPTIONAL_LOCKS", "0");
        if let Some(i) = index {
            c.env("GIT_INDEX_FILE", &i.0);
        }
        let out = run_bounded(c, GIT_TIMEOUT).with_context(|| format!("run git {}", args.join(" ")))?;
        if !out.status.success() {
            bail!("git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_owned())
    }

    fn head(&self) -> Option<String> {
        // A private repository has no HEAD commit; a worktree does.
        if self.git_dir.is_some() {
            return None;
        }
        self.git(None, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]).ok().filter(|s| !s.is_empty())
    }

    /// The tree of everything in the work folder right now (tracked or not, ignored files
    /// excluded), built in a temporary index. Nothing in the repository changes.
    pub fn current_tree(&self) -> Result<String> {
        let idx = TempIndex::new();
        if let Some(head) = self.head() {
            self.git(Some(&idx), &["read-tree", &head])?;
        }
        self.git(Some(&idx), &["add", "-A", "--", "."])?;
        self.git(Some(&idx), &["write-tree"])
    }

    /// Record the work folder's current state as a commit kept by `refname`. Returns its id.
    pub fn snapshot(&self, refname: &str, message: &str) -> Result<String> {
        let tree = self.current_tree()?;
        let commit = match self.head() {
            Some(head) => self.git(None, &["commit-tree", &tree, "-p", &head, "-m", message])?,
            None => self.git(None, &["commit-tree", &tree, "-m", message])?,
        };
        self.git(None, &["update-ref", refname, &commit])?;
        Ok(commit)
    }

    pub fn tree_of(&self, commit: &str) -> Result<String> {
        self.git(None, &["rev-parse", "--verify", "--quiet", &format!("{commit}^{{tree}}")])
    }

    /// Paths that differ between two trees (or commits).
    pub fn changed_between(&self, a: &str, b: &str) -> Vec<String> {
        self.git(None, &["diff", "--name-only", "--no-renames", a, b]).unwrap_or_default().lines().filter(|l| !l.is_empty()).map(str::to_owned).collect()
    }

    /// Paths that changed in the work folder since `commit` was taken (empty = untouched).
    pub fn changed_since(&self, commit: &str) -> Result<Vec<String>> {
        let (then, now) = (self.tree_of(commit)?, self.current_tree()?);
        Ok(if then == now { Vec::new() } else { self.changed_between(&then, &now) })
    }

    /// Make the work folder's files equal `commit`'s: write every file it holds, remove every
    /// file created since. `HEAD`, the branch and the worktree's own index are left alone.
    pub fn restore(&self, commit: &str) -> Result<()> {
        let target = self.tree_of(commit)?;
        let now = self.current_tree()?;
        if target == now {
            return Ok(());
        }
        // Files that exist now but not in the checkpoint.
        let created = self.git(None, &["diff", "--name-only", "--no-renames", "--diff-filter=A", &target, &now])?;
        for rel in created.lines().filter(|l| !l.is_empty()) {
            let rel = Path::new(rel);
            // Git never reports a path outside the work tree; refuse one anyway.
            if rel.is_absolute() || rel.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
                bail!("refusing to touch {} outside the worktree", rel.display());
            }
            let path = self.work_tree.join(rel);
            let _ = std::fs::remove_file(&path);
            // Folders the removed file leaves empty go too, up to (never including) the work tree.
            let mut dir = path.parent();
            while let Some(d) = dir.filter(|d| *d != self.work_tree && d.starts_with(&self.work_tree)) {
                if std::fs::remove_dir(d).is_err() {
                    break;
                }
                dir = d.parent();
            }
        }
        let idx = TempIndex::new();
        self.git(Some(&idx), &["read-tree", &target])?;
        self.git(Some(&idx), &["checkout-index", "--all", "--force"])?;
        Ok(())
    }

    /// Delete every ref under `prefix` (a thread's, or a project's, checkpoints).
    pub fn delete_refs(&self, prefix: &str) -> usize {
        delete_refs(self.git_dir.as_deref().unwrap_or(&self.work_tree), self.git_dir.is_some(), prefix)
    }
}

/// Delete every ref under `prefix` in the repository at `repo` (a work tree, or a bare git dir).
pub fn delete_refs(repo: &Path, bare: bool, prefix: &str) -> usize {
    let run = |args: &[&str]| {
        let mut c = Command::new("git");
        if bare { c.arg("--git-dir").arg(repo) } else { c.arg("-C").arg(repo) };
        loom_engine::proc::output_locked(c.args(args).env("GIT_TERMINAL_PROMPT", "0")).ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    };
    let Some(refs) = run(&["for-each-ref", "--format=%(refname)", prefix]) else { return 0 };
    let mut n = 0;
    for r in refs.lines().filter(|l| l.starts_with(prefix)) {
        if run(&["update-ref", "-d", r]).is_some() {
            n += 1;
        }
    }
    n
}

/// The refs under `prefix` in a repository (tests, and "are the checkpoints gone?").
pub fn list_refs(repo: &Path, prefix: &str) -> Vec<String> {
    loom_engine::proc::output_locked(Command::new("git").arg("-C").arg(repo).args(["for-each-ref", "--format=%(refname)", prefix])).ok().map(|o| String::from_utf8_lossy(&o.stdout).lines().map(str::to_owned).collect()).unwrap_or_default()
}

/// A plain explanation of why a files revert was stopped.
pub fn conflict_text(changed: &[String]) -> String {
    let shown: Vec<&str> = changed.iter().take(5).map(String::as_str).collect();
    let more = if changed.len() > shown.len() { format!(" and {} more", changed.len() - shown.len()) } else { String::new() };
    format!(
        "Nothing was reverted. {} changed in this thread's worktree after its last turn, outside the thread ({}{more}), and reverting the files would overwrite that. Commit or move those changes, or let the thread run a turn so they become part of its history, then try again.",
        if changed.len() == 1 { "A file" } else { "Files" },
        shown.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::git;

    fn repo(tag: &str) -> (PathBuf, PathBuf) {
        let root = crate::store::temp_home(tag);
        let (repo, wt) = (root.join("repo"), root.join("wt"));
        std::fs::create_dir_all(&repo).unwrap();
        crate::git::tests::init_repo(&repo);
        std::fs::write(repo.join(".gitignore"), "ignored/\n").unwrap();
        git(&repo, &["add", "-A"]).unwrap();
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "ignore"]).unwrap();
        let base = crate::git::resolve_oid(&repo, "HEAD").unwrap();
        crate::git::worktree_add(&repo, "loom/p/t-0001-x", &wt, &base).unwrap();
        (repo, wt)
    }

    fn write(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn read(dir: &Path, rel: &str) -> Option<String> {
        std::fs::read_to_string(dir.join(rel)).ok()
    }

    #[test]
    fn a_snapshot_holds_tracked_staged_and_untracked_files_and_touches_nothing() {
        let (repo, wt) = repo("cp-snap");
        let s = Snapshots::for_worktree(&wt);
        write(&wt, "README.md", "edited\n");
        write(&wt, "new/untracked.txt", "fresh\n");
        write(&wt, "staged.txt", "staged\n");
        write(&wt, "ignored/big.bin", "not kept\n");
        git(&wt, &["add", "staged.txt"]).unwrap();
        let (head, status, branch) = (git(&wt, &["rev-parse", "HEAD"]).unwrap().stdout, git(&wt, &["status", "--porcelain"]).unwrap().stdout, git(&wt, &["branch", "--show-current"]).unwrap().stdout);
        let r = refname("p", "t-0001", 1, None);
        assert_eq!(r, "refs/loom/checkpoints/p/t-0001/0001");
        let c = s.snapshot(&r, "turn 1").unwrap();
        // The commit holds all three kinds of file, and not the ignored one.
        let files = git(&wt, &["ls-tree", "-r", "--name-only", &c]).unwrap().stdout;
        for f in ["README.md", "new/untracked.txt", "staged.txt"] {
            assert!(files.lines().any(|l| l == f), "{f} missing from {files}");
        }
        assert!(!files.contains("ignored/"));
        assert_eq!(git(&wt, &["show", &format!("{c}:README.md")]).unwrap().stdout, "edited\n");
        // Nothing about the worktree moved: HEAD, branch, index and status are as they were.
        assert_eq!(git(&wt, &["rev-parse", "HEAD"]).unwrap().stdout, head);
        assert_eq!(git(&wt, &["status", "--porcelain"]).unwrap().stdout, status);
        assert_eq!(git(&wt, &["branch", "--show-current"]).unwrap().stdout, branch);
        // The ref is hidden: not a branch, not on the branch's history, visible from the repository.
        assert!(!git(&repo, &["branch", "--all", "--list"]).unwrap().stdout.contains("checkpoints"));
        assert!(!git(&wt, &["log", "--format=%H", "HEAD"]).unwrap().stdout.contains(&c));
        assert_eq!(list_refs(&repo, "refs/loom/checkpoints/"), [r.clone()]);
        assert!(s.changed_since(&c).unwrap().is_empty(), "the worktree is exactly the snapshot");
    }

    #[test]
    fn restore_puts_files_back_removes_new_ones_and_is_itself_undoable() {
        let (_repo, wt) = repo("cp-restore");
        let s = Snapshots::for_worktree(&wt);
        write(&wt, "a.txt", "one\n");
        let c1 = s.snapshot(&refname("p", "t-0001", 1, None), "turn 1").unwrap();
        // Turn 2: edit, add (also in a new folder), delete, and commit part of it.
        write(&wt, "a.txt", "two\n");
        write(&wt, "deep/dir/b.txt", "b\n");
        std::fs::remove_file(wt.join("README.md")).unwrap();
        git(&wt, &["add", "-A"]).unwrap();
        git(&wt, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "turn 2"]).unwrap();
        write(&wt, "c.txt", "uncommitted\n");
        let c2 = s.snapshot(&refname("p", "t-0001", 2, None), "turn 2").unwrap();
        let head = git(&wt, &["rev-parse", "HEAD"]).unwrap().stdout;
        assert_eq!(s.changed_between(&c1, &c2).len(), 4, "{:?}", s.changed_between(&c1, &c2));

        // Before reverting, the caller checkpoints: that is what makes the revert undoable.
        let before = s.snapshot(&refname("p", "t-0001", 2, Some(3)), "before revert").unwrap();
        s.restore(&c1).unwrap();
        assert_eq!(read(&wt, "a.txt").as_deref(), Some("one\n"));
        assert!(read(&wt, "README.md").is_some(), "a deleted file is back");
        assert!(read(&wt, "deep/dir/b.txt").is_none() && read(&wt, "c.txt").is_none(), "files created since are gone");
        assert!(!wt.join("deep").exists(), "and so are the folders they left empty");
        assert_eq!(git(&wt, &["rev-parse", "HEAD"]).unwrap().stdout, head, "history is not rewritten");
        assert!(s.changed_since(&c1).unwrap().is_empty());

        // Undo the revert.
        s.restore(&before).unwrap();
        assert_eq!(read(&wt, "a.txt").as_deref(), Some("two\n"));
        assert_eq!(read(&wt, "deep/dir/b.txt").as_deref(), Some("b\n"));
        assert_eq!(read(&wt, "c.txt").as_deref(), Some("uncommitted\n"));
        assert!(read(&wt, "README.md").is_none());
        assert!(s.changed_since(&c2).unwrap().is_empty());
    }

    #[test]
    fn a_change_made_outside_the_thread_is_detected_and_explained() {
        let (_repo, wt) = repo("cp-dirty");
        let s = Snapshots::for_worktree(&wt);
        let c1 = s.snapshot(&refname("p", "t-0001", 1, None), "turn 1").unwrap();
        assert!(s.changed_since(&c1).unwrap().is_empty());
        write(&wt, "README.md", "edited by hand\n");
        write(&wt, "notes.txt", "mine\n");
        let changed = s.changed_since(&c1).unwrap();
        assert_eq!(changed, ["README.md", "notes.txt"]);
        let text = conflict_text(&changed);
        assert!(text.starts_with("Nothing was reverted.") && text.contains("README.md, notes.txt") && text.contains("outside the thread"), "{text}");
        assert!(conflict_text(&["a".to_owned()]).contains("A file changed"));
    }

    #[test]
    fn a_command_that_never_returns_is_stopped_at_its_limit() {
        let mut c = Command::new("/bin/sh");
        c.args(["-c", "sleep 30"]);
        let t0 = Instant::now();
        let e = run_bounded(c, Duration::from_millis(300)).unwrap_err().to_string();
        assert!(e.contains("did not finish") && t0.elapsed() < Duration::from_secs(5), "{e}");
        let mut c = Command::new("/bin/sh");
        c.args(["-c", "printf out; printf err >&2; exit 3"]);
        let o = run_bounded(c, Duration::from_secs(5)).unwrap();
        assert_eq!((o.status.code(), o.stdout.as_slice(), o.stderr.as_slice()), (Some(3), b"out".as_slice(), b"err".as_slice()));
    }

    #[test]
    fn a_plain_folder_gets_a_private_repository_and_deleting_refs_prunes() {
        let root = crate::store::temp_home("cp-private");
        let (work, gitdir) = (root.join("work"), root.join("checkpoints.git"));
        std::fs::create_dir_all(&work).unwrap();
        let s = Snapshots::private(&gitdir, &work).unwrap();
        write(&work, "notes.md", "v1\n");
        let c1 = s.snapshot(&refname("p", "t-0002", 1, None), "turn 1").unwrap();
        write(&work, "notes.md", "v2\n");
        write(&work, "extra.md", "x\n");
        let c2 = s.snapshot(&refname("p", "t-0002", 2, None), "turn 2").unwrap();
        assert_eq!(s.changed_between(&c1, &c2), ["extra.md", "notes.md"]);
        s.restore(&c1).unwrap();
        assert_eq!(read(&work, "notes.md").as_deref(), Some("v1\n"));
        assert!(read(&work, "extra.md").is_none());
        assert!(!work.join(".git").exists(), "the work folder itself is not turned into a repository");
        assert_eq!(s.delete_refs(&ref_prefix("p", "t-0002")), 2);
        assert!(s.tree_of(&c1).is_ok(), "objects linger until git collects them; the refs are gone");
        assert_eq!(s.delete_refs(&ref_prefix("p", "t-0002")), 0);
    }
}
