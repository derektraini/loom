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

/// What a checkpoint row records. The files hold the lower-case word; a word this build does not
/// know (`archive` in older records) is kept as it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckpointKind {
    /// The thread's starting point, before its first message.
    Start,
    /// The end of a turn.
    Turn,
    /// The state just before a revert, so the revert can be undone.
    BeforeRevert,
    /// A single-line inline nit edit made from the Review diff.
    ReviewEdit,
    /// A thread imported from a CLI's own session store.
    Import,
    Other(String),
}

impl CheckpointKind {
    pub fn as_str(&self) -> &str {
        match self {
            CheckpointKind::Start => "start",
            CheckpointKind::Turn => "turn",
            CheckpointKind::BeforeRevert => "before_revert",
            CheckpointKind::ReviewEdit => "review_edit",
            CheckpointKind::Import => "import",
            CheckpointKind::Other(word) => word,
        }
    }
}

impl Serialize for CheckpointKind {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for CheckpointKind {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match String::deserialize(d)?.as_str() {
            "start" => CheckpointKind::Start,
            "turn" => CheckpointKind::Turn,
            "before_revert" => CheckpointKind::BeforeRevert,
            "review_edit" => CheckpointKind::ReviewEdit,
            "import" => CheckpointKind::Import,
            other => CheckpointKind::Other(other.to_owned()),
        })
    }
}

/// One row of a thread's `checkpoints.jsonl`. A row an older Loom wrote, with the state as a word
/// and a flat `reason`, reads through [`crate::model::upgrade_state`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub struct Checkpoint {
    pub id: u64,
    pub ts: i64,
    /// The turn this checkpoint closes (0 = the thread's starting point).
    pub turn: u32,
    pub kind: CheckpointKind,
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
    /// The thread's state at the checkpoint (restored by a chat revert).
    pub state: ThreadState,
    /// The provider that session belongs to (empty in rows written before provider handoff).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub provider: String,
}

impl<'de> Deserialize<'de> for Checkpoint {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut v = serde_json::Value::deserialize(d)?;
        if let serde_json::Value::Object(m) = &mut v {
            crate::model::upgrade_state(m, "ts");
        }
        Checkpoint::deserialize(v).map_err(serde::de::Error::custom)
    }
}

impl Serialize for Checkpoint {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Checkpoint::serialize(self, s)
    }
}

/// Maximum declared write paths kept per turn in `turn_changes.jsonl`.
pub const MAX_DECLARED_WRITES_PER_TURN: usize = 200;

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

/// One row of a thread's `turn_changes.jsonl`: files written or edited by succeeded
/// `Write` / `Edit` tool calls during a single turn. Kept strictly separate from
/// `checkpoints.jsonl` whole-worktree hidden-ref snapshots used for revert.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TurnChangeRecord {
    pub turn: u32,
    pub ts: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub declared_writes: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub omitted: u32,
}

/// Normalize a path lexically (collapsing `.` and internal `..` without touching disk) and
/// express it relative to `cwd` when inside `cwd`.
pub fn normalize_declared_path(raw: &str, cwd: &Path) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let clean = |p: &Path| -> PathBuf {
        use std::path::Component;
        let mut out = PathBuf::new();
        for c in p.components() {
            match c {
                Component::CurDir => {}
                Component::ParentDir => {
                    if !out.pop() && !p.is_absolute() {
                        out.push("..");
                    }
                }
                Component::Prefix(_) | Component::RootDir | Component::Normal(_) => out.push(c.as_os_str()),
            }
        }
        out
    };
    let raw_path = Path::new(trimmed);
    let rel = if raw_path.is_absolute() {
        let cleaned = clean(raw_path);
        let cleaned_cwd = clean(cwd);
        if let Ok(r) = cleaned.strip_prefix(&cleaned_cwd) {
            r.to_path_buf()
        } else if let Ok(canon_cwd) = std::fs::canonicalize(cwd) {
            let canon_raw = std::fs::canonicalize(&cleaned).unwrap_or_else(|_| {
                cleaned
                    .parent()
                    .and_then(|p| std::fs::canonicalize(p).ok())
                    .and_then(|cp| cleaned.file_name().map(|f| cp.join(f)))
                    .unwrap_or_else(|| cleaned.clone())
            });
            canon_raw.strip_prefix(&canon_cwd).map(Path::to_path_buf).unwrap_or(cleaned)
        } else {
            cleaned
        }
    } else {
        clean(raw_path)
    };
    let s = rel.to_string_lossy().replace('\\', "/");
    let s = s.trim_start_matches("./");
    (!s.is_empty() && s != ".").then(|| s.to_owned())
}

/// Extract and normalize the target file path of a `Write` or `Edit` tool call relative to `cwd`.
/// Returns `None` for read-only, shell, search, or non-file tools.
pub fn declared_write_path(tool_name: &str, input: &serde_json::Value, cwd: &Path) -> Option<String> {
    if !matches!(crate::activity::ToolKind::of(tool_name), crate::activity::ToolKind::Write | crate::activity::ToolKind::Edit) {
        return None;
    }
    const KEYS: &[&str] = &["file_path", "path", "notebook_path"];
    let raw = KEYS.iter().find_map(|k| input.get(*k).and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty()))?;
    normalize_declared_path(raw, cwd)
}

/// Order-preserving deduplicated union of declared written paths across a thread's turn ledger.
pub fn union_declared_writes(records: &[TurnChangeRecord]) -> Vec<String> {
    let mut out = Vec::new();
    for rec in records {
        for p in &rec.declared_writes {
            if !out.iter().any(|seen| seen == p) {
                out.push(p.clone());
            }
        }
    }
    out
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

/// Unique ref for an inline Review nit edit so it never overwrites the prior turn's snapshot ref.
pub fn edit_refname(slug: &str, tid: &str, turn: u32, id: u64) -> String {
    format!("{}{turn:04}-edit-{id}", ref_prefix(slug, tid))
}

/// Replace 1-based `line` in `content` with `replacement` when it still equals `expected` (CAS).
/// Preserves LF/CRLF line endings and whether the file ends with a trailing newline.
/// Rejects line breaks in `replacement`, out-of-range lines, and CAS mismatches.
pub fn patch_single_line(content: &str, line: u32, expected: &str, replacement: &str) -> Result<String, String> {
    if replacement.contains('\n') || replacement.contains('\r') {
        return Err("Inline edit supports a single line without line breaks.".to_owned());
    }
    if line == 0 {
        return Err("Line number must be 1 or greater.".to_owned());
    }
    let target = line as usize;
    let mut cur = 0usize;
    let mut offset = 0usize;
    let bytes = content.as_bytes();
    while offset < bytes.len() {
        cur += 1;
        let nl = bytes[offset..].iter().position(|&b| b == b'\n');
        let end = nl.map_or(bytes.len(), |pos| offset + pos + 1);
        if cur == target {
            let seg = &content[offset..end];
            let sep = if seg.ends_with("\r\n") {
                "\r\n"
            } else if seg.ends_with('\n') {
                "\n"
            } else {
                ""
            };
            let body = &seg[..seg.len() - sep.len()];
            if body != expected {
                return Err(format!("Line {line} changed on disk since the diff loaded. Refresh the diff and try again."));
            }
            let mut out = String::with_capacity(content.len() - body.len() + replacement.len());
            out.push_str(&content[..offset]);
            out.push_str(replacement);
            out.push_str(sep);
            out.push_str(&content[end..]);
            return Ok(out);
        }
        offset = end;
    }
    Err(format!("Line {line} no longer exists in this file."))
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

/// A private `GIT_INDEX_FILE`, removed when dropped.
pub(crate) struct TempIndex(PathBuf);

impl TempIndex {
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    pub(crate) fn new() -> TempIndex {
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

/// Below this many tracked files, reading all of them costs no more than the seed's own checks.
const SEED_MIN_FILES: usize = 2_000;

/// Write the index of the worktree at `work_tree` to `to`, with stat data only for files that are,
/// to the nanosecond, the ones git saw. Returns the length of each such file, in index order.
/// `None` unless it is a plain index (version 2, no entry flags) on APFS, which stamps every write
/// apart and lets no program set a change time.
fn seed_index(work_tree: &Path, to: &Path, min_files: usize) -> Option<Vec<Option<u32>>> {
    use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
    let dot = work_tree.join(".git");
    let git_dir = if dot.is_dir() { dot } else { work_tree.join(std::fs::read_to_string(&dot).ok()?.strip_prefix("gitdir:")?.trim()) };
    let mut index = std::fs::read(git_dir.join("index")).ok()?;
    let word = |b: &[u8], at: usize| Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?));
    if index.get(..8)? != b"DIRC\0\0\0\x02" || (word(&index, 8)? as usize) < min_files || !crate::builds::on_apfs(work_tree) {
        return None;
    }
    let (mut entries, mut end) = (Vec::new(), 12);
    for _ in 0..word(&index, 8)? {
        let len = index.get(end + 62..)?.iter().position(|b| *b == 0)?;
        if index[end + 60..end + 62] != (len.min(0xFFF) as u16).to_be_bytes() {
            return None;
        }
        entries.push(end..end + 62 + len);
        end += (62 + len + 8) & !7;
    }
    let dev = std::fs::metadata(work_tree).ok()?.dev();
    // Git compares whole seconds: it would miss a second change in this one while it works.
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
    let unchanged = |e: &[u8]| {
        let m = std::fs::symlink_metadata(work_tree.join(std::ffi::OsStr::from_bytes(&e[62..]))).ok()?;
        let stat = [m.ctime() as u32, m.ctime_nsec() as u32, m.mtime() as u32, m.mtime_nsec() as u32, m.ino() as u32, m.size() as u32];
        let same = [0, 4, 8, 12, 20, 36].iter().zip(stat).all(|(at, v)| word(e, *at) == Some(v));
        // A file of 128 bytes is as long as its LFS pointer: the length check could not tell them apart.
        (same && !m.is_dir() && m.dev() == dev && m.ctime().max(m.mtime()) < now && m.size() != 128).then_some(m.size() as u32)
    };
    let lens: Vec<Option<u32>> = std::thread::scope(|s| {
        let parts: Vec<_> = entries.chunks(entries.len() / 8 + 1).map(|part| s.spawn(|| part.iter().map(|e| unchanged(&index[e.clone()])).collect::<Vec<_>>())).collect();
        parts.into_iter().map(|p| p.join().ok()).collect::<Option<Vec<_>>>().map(|v| v.concat())
    })?;
    for (e, _) in entries.iter().zip(&lens).filter(|(_, len)| len.is_none()) {
        index[e.start..e.start + 24].fill(0);
        index[e.start + 28..e.start + 40].fill(0);
    }
    // No extension (split index, fsmonitor, caches) is trusted or kept. Git accepts a zero checksum.
    index.truncate(end);
    index.extend([0; 20]);
    std::fs::write(to, index).ok()?;
    Some(lens)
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
            let out = loom_engine::proc::output_locked(Command::new(loom_engine::resolve::git_program()).args(["init", "-q", "--bare"]).arg(git_dir)).context("run git init")?;
            if !out.status.success() {
                bail!("git init: {}", String::from_utf8_lossy(&out.stderr).trim());
            }
        }
        Ok(Snapshots { work_tree: work_tree.to_path_buf(), git_dir: Some(git_dir.to_path_buf()) })
    }

    fn git(&self, index: Option<&TempIndex>, args: &[&str]) -> Result<String> {
        let mut c = Command::new(loom_engine::resolve::git_program());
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
        let head = self.head();
        if let Some(head) = &head && let Ok(Some(tree)) = self.seeded_tree(head, SEED_MIN_FILES) {
            return Ok(tree);
        }
        self.full_tree(head.as_deref())
    }

    /// [`Snapshots::current_tree`] from an index without stat data: git reads and hashes every file.
    fn full_tree(&self, head: Option<&str>) -> Result<String> {
        let idx = TempIndex::new();
        if let Some(head) = head {
            self.git(Some(&idx), &["read-tree", head])?;
        }
        self.git(Some(&idx), &["add", "-A", "--", "."])?;
        self.git(Some(&idx), &["write-tree"])
    }

    /// [`Snapshots::full_tree`] without reading the files that the worktree's index proves
    /// unchanged ([`seed_index`]). The full path stores what git makes of a file now, so `None` if
    /// git may convert any file now, or did when it made the entry (blob and file differ in length).
    fn seeded_tree(&self, head: &str, min_files: usize) -> Result<Option<String>> {
        let idx = TempIndex::new();
        let Some(lens) = seed_index(&self.work_tree, &idx.0, min_files) else { return Ok(None) };
        // These may convert files, weaken git's stat comparison or ask for an unusual index. LFS is
        // common, and needs an attribute to act.
        let unusual = |key: &str| {
            ["core.autocrlf", "core.trustctime", "core.checkstat", "core.sparsecheckout", "core.ignorestat", "core.untrackedcache", "core.splitindex", "core.fsmonitor", "index.sparse", "feature.manyfiles", "extensions.objectformat"].contains(&key)
                || key.ends_with(".promisor")
                || (key.starts_with("filter.") && !key.starts_with("filter.lfs."))
        };
        let same_length = |blobs: String| blobs.lines().zip(&lens).all(|(blob, len)| len.is_none_or(|n| blob.parse() == Ok(n)));
        if self.git(None, &["config", "--list", "--name-only"])?.lines().any(unusual) || !same_length(self.git(Some(&idx), &["ls-files", "--format=%(objectsize)"])?) {
            return Ok(None);
        }
        // HEAD's paths exactly, with stat data only where the worktree's index agrees with HEAD.
        self.git(Some(&idx), &["read-tree", "--reset", head])?;
        let converted = ["ls-files", ".", ":(exclude,attr:!text !crlf !eol !filter !ident !working-tree-encoding)", ":(exclude,attr:-text !filter !ident !working-tree-encoding)"];
        if !self.git(Some(&idx), &converted)?.is_empty() {
            return Ok(None);
        }
        self.git(Some(&idx), &["add", "-A", "--", "."])?;
        self.git(Some(&idx), &["write-tree"]).map(Some)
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
    let Some(refs) = run_git(repo, bare, &["for-each-ref", "--format=%(refname)", prefix], "") else { return 0 };
    let refs: Vec<&str> = refs.lines().filter(|l| l.starts_with(prefix)).collect();
    let all: String = refs.iter().map(|r| format!("delete {r}\n")).collect();
    if run_git(repo, bare, &["update-ref", "--stdin"], &all).is_some() {
        return refs.len();
    }
    // All or nothing: one ref that cannot go keeps the rest. Delete what can be deleted.
    refs.into_iter().filter(|r| delete_ref(repo, bare, r)).count()
}

/// Delete one ref. True when it is gone (git collects its objects later, on its own schedule).
pub fn delete_ref(repo: &Path, bare: bool, refname: &str) -> bool {
    run_git(repo, bare, &["update-ref", "-d", refname], "").is_some()
}

fn run_git(repo: &Path, bare: bool, args: &[&str], input: &str) -> Option<String> {
    use std::{io::Write, process::Stdio};
    let mut c = Command::new(loom_engine::resolve::git_program());
    if bare { c.arg("--git-dir").arg(repo) } else { c.arg("-C").arg(repo) };
    c.args(args).env("GIT_TERMINAL_PROMPT", "0").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = loom_engine::proc::spawn_locked(&mut c).ok()?;
    child.stdin.take()?.write_all(input.as_bytes()).ok()?;
    child.wait_with_output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// The refs under `prefix` in a repository (tests, and "are the checkpoints gone?").
pub fn list_refs(repo: &Path, prefix: &str) -> Vec<String> {
    loom_engine::proc::output_locked(Command::new(loom_engine::resolve::git_program()).arg("-C").arg(repo).args(["for-each-ref", "--format=%(refname)", prefix])).ok().map(|o| String::from_utf8_lossy(&o.stdout).lines().map(str::to_owned).collect()).unwrap_or_default()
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

    fn test_commit(dir: &Path, msg: &str) {
        let mut cmd = Command::new(loom_engine::resolve::git_program());
        cmd.arg("-C")
            .arg(dir)
            .args(["-c", "core.hooksPath=/dev/null", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "commit", "-qm", msg])
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1");
        let out = loom_engine::proc::output_locked(&mut cmd).unwrap();
        assert!(out.status.success(), "git commit {msg}: {}", String::from_utf8_lossy(&out.stderr));
    }

    fn repo(tag: &str) -> (PathBuf, PathBuf) {
        let root = crate::store::temp_home(tag);
        let (repo, wt) = (root.join("repo"), root.join("wt"));
        std::fs::create_dir_all(&repo).unwrap();
        crate::git::tests::init_repo(&repo);
        std::fs::write(repo.join(".gitignore"), "ignored/\n").unwrap();
        git(&repo, &["add", "-A"]).unwrap();
        test_commit(&repo, "ignore");
        let base = crate::git::resolve_oid(&repo, "HEAD").unwrap();
        crate::git::tests::worktree_add(&repo, "loom/p/t-0001-x", &wt, &base).unwrap();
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
        assert_eq!(list_refs(&repo, "refs/loom/checkpoints/"), std::slice::from_ref(&r));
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
        test_commit(&wt, "turn 2");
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

    /// The worktree's tree by the full path (the oracle), checked against the seeded path and
    /// against what callers get. True when the seeded path answered. The worktree's own index,
    /// `HEAD` and branch must come out untouched.
    fn matches_full(s: &Snapshots, what: &str) -> bool {
        let own = |s: &Snapshots| {
            let index = git_path(&s.work_tree, "index");
            (std::fs::read(&index).ok(), std::fs::metadata(&index).and_then(|m| m.modified()).ok(), s.git(None, &["rev-parse", "HEAD", "--symbolic-full-name", "HEAD"]).ok())
        };
        let before = own(s);
        let head = s.head();
        let full = s.full_tree(head.as_deref()).unwrap();
        let seeded = head.as_deref().and_then(|h| s.seeded_tree(h, 0).ok().flatten());
        if let Some(tree) = &seeded {
            assert_eq!(*tree, full, "{what}: {:?}", s.changed_between(tree, &full));
        }
        assert_eq!(s.current_tree().unwrap(), full, "{what}");
        assert!(own(s) == before, "{what}: the worktree's own index or HEAD changed");
        seeded.is_some()
    }

    /// Let the clock leave every file behind, then have git write the index again.
    fn settle(wt: &Path) {
        std::thread::sleep(Duration::from_millis(1_100));
        let _ = git(wt, &["update-index", "-q", "--refresh"]);
        git(wt, &["update-index", "--force-write-index"]).unwrap();
    }

    fn git_path(wt: &Path, name: &str) -> PathBuf {
        wt.join(git(wt, &["rev-parse", "--git-path", name]).unwrap().stdout.trim())
    }

    /// How many files the seed spares git from reading.
    fn trusted(wt: &Path) -> usize {
        seed_index(wt, &TempIndex::new().0, 0).unwrap().iter().flatten().count()
    }

    /// Overwrite `path` in place with other bytes of the same length, optionally putting its
    /// modification time back as `cp -p`, `touch -r` and tar do.
    fn same_size_edit(path: &Path, salt: u8, restore_mtime: bool) {
        let old = std::fs::metadata(path).unwrap();
        let body: Vec<u8> = std::fs::read(path).unwrap().iter().map(|b| if b.is_ascii_alphanumeric() { b'a' + (b ^ salt) % 26 } else { *b }).collect();
        let f = std::fs::File::options().write(true).open(path).unwrap();
        std::io::Write::write_all(&mut &f, &body).unwrap();
        if restore_mtime {
            f.set_modified(old.modified().unwrap()).unwrap();
        }
    }

    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn a_seeded_tree_reads_only_changed_files_and_equals_the_full_one() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let (_repo, wt) = repo("cp-seed");
        let s = Snapshots::for_worktree(&wt);
        for i in 0..40 {
            write(&wt, &format!("d{}/f{i}.txt", i % 4), &format!("file {i}\n"));
        }
        write(&wt, ".gitattributes", "*.lock linguist-generated\n*.png binary\n");
        symlink("d0/f0.txt", wt.join("link")).unwrap();
        git(&wt, &["add", "-A"]).unwrap();
        test_commit(&wt, "files");
        settle(&wt);
        assert!(trusted(&wt) >= 43, "{}", trusted(&wt));
        assert!(matches_full(&s, "clean"));
        // Every kind of change, seen by a stale index.
        same_size_edit(&wt.join("d0/f0.txt"), 1, false);
        same_size_edit(&wt.join("d1/f1.txt"), 1, true);
        std::fs::remove_file(wt.join("d2/f2.txt")).unwrap();
        std::fs::set_permissions(wt.join("d3/f3.txt"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_file(wt.join("link")).unwrap();
        symlink("d0/f4.txt", wt.join("link")).unwrap();
        std::fs::remove_file(wt.join("d0/f4.txt")).unwrap();
        write(&wt, "d0/f4.txt/now-a-folder", "x\n");
        std::fs::remove_dir_all(wt.join("d1")).unwrap();
        write(&wt, "d1", "now a file\n");
        write(&wt, "ignored/forced.txt", "in the index, not in HEAD\n");
        git(&wt, &["add", "-f", "ignored/forced.txt"]).unwrap();
        write(&wt, "fresh.txt", "untracked\n");
        assert!(matches_full(&s, "edited"));
        // A nested repository, and a submodule with a new commit and a dirty file.
        for sub in ["nested", "sub"] {
            std::fs::create_dir_all(wt.join(sub)).unwrap();
            crate::git::tests::init_repo(&wt.join(sub));
        }
        let oid = crate::git::resolve_oid(&wt.join("sub"), "HEAD").unwrap();
        git(&wt, &["update-index", "--add", "--cacheinfo", &format!("160000,{oid},sub")]).unwrap();
        test_commit(&wt, "submodule");
        settle(&wt);
        assert!(matches_full(&s, "submodule"));
        write(&wt.join("sub"), "README.md", "moved on\n");
        test_commit_all(&wt.join("sub"));
        write(&wt.join("sub"), "README.md", "dirty\n");
        assert!(matches_full(&s, "submodule moved"));
    }

    fn test_commit_all(dir: &Path) {
        git(dir, &["add", "-A"]).unwrap();
        test_commit(dir, "all");
    }

    /// An edit of the same size right after git wrote the index is the case stat data can miss.
    #[test]
    fn an_edit_within_the_clock_tick_of_the_index_is_never_missed() {
        let rounds = std::env::var("LOOM_RACY_ROUNDS").ok().and_then(|n| n.parse().ok()).unwrap_or(24);
        let (_repo, wt) = repo("cp-racy");
        let s = Snapshots::for_worktree(&wt);
        for i in 0..12 {
            write(&wt, &format!("f{i}.txt"), &format!("some words {i}\n"));
        }
        test_commit_all(&wt);
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let mut seeded = 0;
        for round in 0..rounds {
            if round % 8 == 7 {
                // Old enough to be trusted, so that the edit below meets live stat data.
                settle(&wt);
            }
            // Edit a file, have git index it, and edit it again. With its old modification time put
            // back both times, `git status` itself misses the second edit within one second.
            let (op, n, restore_mtime) = (rng.below(5), rng.below(12), rng.below(3) > 0);
            let target = wt.join(format!("f{n}.txt"));
            same_size_edit(&target, (round as u8).wrapping_mul(2) | 1, restore_mtime);
            let _ = match op {
                0 => git(&wt, &["add", "-A"]).map(drop),
                1 => {
                    test_commit_all_allow_empty(&wt);
                    Ok(())
                }
                2 => git(&wt, &["status", "--porcelain"]).map(drop),
                3 => git(&wt, &["checkout", "-q", "--", "."]).map(drop),
                _ => git(&wt, &["reset", "-q", "--hard"]).map(drop),
            };
            // Land at any point of the second, before or after it turns.
            std::thread::sleep(Duration::from_millis([0, 0, 0, 90, 270][rng.below(5)]));
            same_size_edit(&target, (round as u8).wrapping_mul(2) | 2, restore_mtime);
            if rng.below(3) == 0 {
                // In a later second the untouched files are trusted, and only the stamps of this
                // one tell it apart.
                std::thread::sleep(Duration::from_millis(1_050));
            }
            seeded += usize::from(matches_full(&s, &format!("round {round} op {op} file {n}")));
        }
        assert_eq!(seeded, if cfg!(target_os = "macos") { rounds } else { 0 });
    }

    fn test_commit_all_allow_empty(dir: &Path) {
        git(dir, &["add", "-A"]).unwrap();
        git(dir, &["-c", "core.hooksPath=/dev/null", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "commit", "-qm", "x", "--allow-empty"]).unwrap();
    }

    #[test]
    fn random_edits_give_the_full_tree_and_revert_exactly() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let steps = std::env::var("LOOM_RANDOM_STEPS").ok().and_then(|n| n.parse().ok()).unwrap_or(30);
        let (_repo, wt) = repo("cp-random");
        let s = Snapshots::for_worktree(&wt);
        for i in 0..30 {
            write(&wt, &format!("d{}/e{}/f{i}", i % 3, i % 2), &format!("body {i}\n"));
        }
        test_commit_all(&wt);
        settle(&wt);
        let mut rng = Rng(0x2545_f491_4f6c_dd1d);
        let mut kept: Vec<String> = Vec::new();
        let mut seeded = 0;
        for step in 0..steps {
            for _ in 0..=rng.below(4) {
                let rel = format!("d{}/e{}/f{}", rng.below(3), rng.below(2), rng.below(34));
                let p = wt.join(&rel);
                let is_file = std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_file());
                match rng.below(14) {
                    0 | 1 if is_file => same_size_edit(&p, step as u8 | 1, false),
                    2 | 3 if is_file => same_size_edit(&p, step as u8 | 1, true),
                    4 if is_file => std::fs::remove_file(&p).unwrap(),
                    5 if is_file => {
                        let to = wt.join(format!("moved{}", rng.below(5)));
                        let _ = std::fs::remove_file(&to);
                        std::fs::rename(&p, to).unwrap();
                    }
                    6 if is_file => std::fs::set_permissions(&p, std::fs::Permissions::from_mode(if rng.below(2) == 0 { 0o755 } else { 0o644 })).unwrap(),
                    7 => {
                        let _ = std::fs::remove_file(&p);
                        let _ = std::fs::create_dir_all(p.parent().unwrap());
                        symlink(format!("t{}", rng.below(3)), &p).unwrap();
                    }
                    8 => drop(git(&wt, &["add", "-A"])),
                    9 => test_commit_all_allow_empty(&wt),
                    10 => drop(git(&wt, &["reset", "-q", "HEAD~1"])),
                    11 => drop(git(&wt, &["rm", "-q", "--cached", "--ignore-unmatch", &rel])),
                    12 => drop(git(&wt, &["stash", "-q"])),
                    _ => {
                        let _ = std::fs::remove_file(&p);
                        write(&wt, &rel, &format!("new {step} {}\n", "x".repeat(rng.below(9))));
                    }
                }
            }
            if step % 20 == 19 {
                settle(&wt);
            }
            seeded += usize::from(matches_full(&s, &format!("step {step}")));
            kept.push(s.snapshot(&refname("p", "t-0001", step as u32, None), "turn").unwrap());
            if step % 5 == 4 {
                let commit = &kept[rng.below(kept.len())];
                s.restore(commit).unwrap();
                assert_eq!(s.full_tree(s.head().as_deref()).unwrap(), s.tree_of(commit).unwrap(), "step {step}: revert");
                assert!(matches_full(&s, "after revert") || !cfg!(target_os = "macos"));
            }
        }
        assert_eq!(seeded, if cfg!(target_os = "macos") { steps } else { 0 });
    }

    type Setup = Box<dyn Fn(&Path)>;

    #[test]
    fn anything_unusual_takes_the_full_path() {
        let set = |k: &'static str, v: &'static str| move |wt: &Path| drop(git(wt, &["config", k, v]).unwrap());
        let run = |args: &'static [&'static str]| move |wt: &Path| drop(git(wt, args).unwrap());
        let index = |wt: &Path| git_path(wt, "index");
        let cases: Vec<(&str, Setup)> = vec![
            ("assume unchanged", Box::new(run(&["update-index", "--assume-unchanged", "a.txt"]))),
            ("skip worktree", Box::new(run(&["update-index", "--skip-worktree", "a.txt"]))),
            ("intent to add", Box::new(|wt| {
                write(wt, "later.txt", "x\n");
                git(wt, &["add", "-N", "later.txt"]).unwrap();
            })),
            ("sparse checkout", Box::new(run(&["sparse-checkout", "set", "sub"]))),
            ("sparse index", Box::new(run(&["sparse-checkout", "set", "--sparse-index", "sub"]))),
            ("split index", Box::new(run(&["update-index", "--split-index"]))),
            ("untracked cache", Box::new(run(&["update-index", "--force-untracked-cache"]))),
            ("index version 4", Box::new(run(&["update-index", "--index-version", "4"]))),
            ("unmerged", Box::new(|wt| {
                let oid = git(wt, &["rev-parse", "HEAD:a.txt"]).unwrap().stdout;
                let lines: String = std::iter::once(format!("0 {} 0\ta.txt\n", "0".repeat(40))).chain((1..4).map(|n| format!("100644 {} {n}\ta.txt\n", oid.trim()))).collect();
                run_git(wt, false, &["update-index", "--index-info"], &lines).unwrap();
            })),
            ("fsmonitor", Box::new(set("core.fsmonitor", "/usr/bin/false"))),
            ("trustctime", Box::new(set("core.trustctime", "false"))),
            ("checkstat", Box::new(set("core.checkStat", "minimal"))),
            ("autocrlf", Box::new(set("core.autocrlf", "input"))),
            ("own filter", Box::new(set("filter.mine.clean", "tr a-z A-Z"))),
            ("partial clone", Box::new(set("remote.origin.promisor", "true"))),
            ("no index", Box::new(move |wt| std::fs::remove_file(index(wt)).unwrap())),
            ("cut index", Box::new(move |wt| {
                let b = std::fs::read(index(wt)).unwrap();
                std::fs::write(index(wt), &b[..100]).unwrap();
            })),
            ("unreadable index", Box::new(move |wt| {
                std::fs::set_permissions(index(wt), std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
            })),
            ("no HEAD", Box::new(run(&["checkout", "-q", "--orphan", "empty"]))),
            ("eol attribute", Box::new(|wt| write(wt, ".gitattributes", "# notes\n* text=auto\n"))),
            ("attribute in a folder", Box::new(|wt| write(wt, "sub/.gitattributes", "*.txt eol=crlf\n"))),
            ("attribute macro", Box::new(|wt| write(wt, ".gitattributes", "[attr]odd eol=lf\n*.txt odd\n"))),
            ("info attributes", Box::new(|wt| write(&git_path(wt, "info"), "attributes", "*.txt ident\n"))),
            ("attributes only in HEAD", Box::new(|wt| {
                write(wt, "sub/.gitattributes", "*.txt text\n");
                test_commit_all(wt);
                std::fs::remove_file(wt.join("sub/.gitattributes")).unwrap();
                git(wt, &["rm", "-q", "--cached", "sub/.gitattributes"]).unwrap();
            })),
        ];
        for (what, setup) in cases {
            let (_repo, wt) = repo(&format!("cp-odd-{}", what.replace(' ', "-")));
            let s = Snapshots::for_worktree(&wt);
            write(&wt, "a.txt", "one\r\ntwo\r\n");
            write(&wt, "sub/b.txt", "b $Id$\n");
            test_commit_all(&wt);
            assert_eq!(matches_full(&s, what), cfg!(target_os = "macos"), "{what}: seeded before");
            setup(&wt);
            let (extension, seeded) = (matches!(what, "split index" | "untracked cache"), matches_full(&s, what));
            assert!(extension || !seeded, "{what}: must not be seeded");
            write(&wt, "sub/b.txt", "c $Id$\n");
            write(&wt, "new.txt", "new\r\n");
            assert!(!matches_full(&s, what) || extension, "{what}: must not be seeded after an edit");
        }
    }

    /// The index keeps blobs made by a conversion after the conversion is gone, with stat data
    /// that still matches the file.
    #[test]
    fn a_conversion_that_is_gone_or_changed_does_not_leave_its_blobs_in_the_tree() {
        let body = |n: usize| "x".repeat(n - 1) + "\n";
        for what in ["crlf", "filter in place", "attribute removed"] {
            let (_repo, wt) = repo(&format!("cp-conv-{}", what.replace(' ', "-")));
            let s = Snapshots::for_worktree(&wt);
            match what {
                "crlf" => drop(git(&wt, &["config", "core.autocrlf", "true"]).unwrap()),
                "filter in place" => {
                    git(&wt, &["config", "filter.lfs.clean", "tr a-z A-Z"]).unwrap();
                    write(&wt, ".gitattributes", "*.txt filter=lfs\n");
                }
                // Stands in for LFS: every file becomes 128 bytes, the length of a small pointer.
                _ => {
                    git(&wt, &["config", "filter.lfs.clean", "printf '%0128d' 7; cat >/dev/null"]).unwrap();
                    write(&git_path(&wt, "info"), "attributes", "*.txt filter=lfs\n");
                }
            }
            write(&wt, "a.txt", "one\r\ntwo\r\n");
            write(&wt, "pointer-sized.txt", &body(128));
            test_commit_all(&wt);
            settle(&wt);
            assert!(!matches_full(&s, what), "{what}: the conversion is on");
            match what {
                "crlf" => drop(git(&wt, &["config", "--unset", "core.autocrlf"]).unwrap()),
                "filter in place" => drop(git(&wt, &["config", "filter.lfs.clean", "tr a-z N-ZA-M"]).unwrap()),
                _ => std::fs::remove_file(git_path(&wt, "info/attributes")).unwrap(),
            }
            assert!(!matches_full(&s, what), "{what}: the blobs are from before");
            if what == "attribute removed" {
                // With only the pointer-sized file left over, its size cannot give it away.
                std::fs::remove_file(wt.join("a.txt")).unwrap();
                git(&wt, &["rm", "-q", "--cached", "a.txt"]).unwrap();
                test_commit(&wt, "one left");
                assert_eq!(matches_full(&s, what), cfg!(target_os = "macos"));
            }
        }
    }

    #[test]
    fn deleting_refs_together_still_deletes_the_rest_when_one_is_locked() {
        let (repo, wt) = repo("cp-refs");
        let s = Snapshots::for_worktree(&wt);
        let c = s.snapshot(&refname("p", "t-0001", 0, None), "turn").unwrap();
        for turn in 1..20 {
            git(&repo, &["update-ref", &refname("p", if turn < 10 { "t-0001" } else { "t-00012" }, turn, None), &c]).unwrap();
        }
        let lock = repo.join(".git").join(refname("p", "t-0001", 3, None) + ".lock");
        std::fs::write(&lock, "").unwrap();
        assert_eq!(s.delete_refs(&ref_prefix("p", "t-0001")), 9, "all but the locked one");
        std::fs::remove_file(&lock).unwrap();
        assert_eq!(list_refs(&repo, &ref_prefix("p", "t-0001")), [refname("p", "t-0001", 3, None)]);
        assert_eq!(s.delete_refs(&project_ref_prefix("p")), 11);
        assert!(list_refs(&repo, "refs/loom/checkpoints/").is_empty());
    }

    /// `LOOM_CHECKPOINT_BENCH=<worktree> agent-cli test -p loom-core -- --ignored bench_current_tree`
    #[test]
    #[ignore = "a measurement: needs a large worktree"]
    fn bench_current_tree() {
        let s = Snapshots::for_worktree(Path::new(&std::env::var("LOOM_CHECKPOINT_BENCH").unwrap()));
        let head = s.head();
        let mut ms = [Vec::new(), Vec::new()];
        for _ in 0..7 {
            let t0 = Instant::now();
            let full = s.full_tree(head.as_deref()).unwrap();
            ms[0].push(t0.elapsed().as_millis());
            let t0 = Instant::now();
            assert_eq!(s.current_tree().unwrap(), full);
            ms[1].push(t0.elapsed().as_millis());
        }
        for (name, mut v) in ["full", "current"].into_iter().zip(ms) {
            v.sort_unstable();
            println!("{name}: median {} ms, min {} ms", v[3], v[0]);
        }
    }

    #[test]
    fn checkpoint_kinds_round_trip_and_an_old_word_is_kept() {
        for (k, w) in [
            (CheckpointKind::Start, "start"),
            (CheckpointKind::Turn, "turn"),
            (CheckpointKind::BeforeRevert, "before_revert"),
            (CheckpointKind::ReviewEdit, "review_edit"),
            (CheckpointKind::Import, "import"),
        ] {
            assert_eq!(serde_json::to_value(&k).unwrap(), w);
            assert_eq!(serde_json::from_value::<CheckpointKind>(serde_json::json!(w)).unwrap(), k);
        }
        let old: CheckpointKind = serde_json::from_value(serde_json::json!("archive")).unwrap();
        assert_eq!(old, CheckpointKind::Other("archive".into()));
        assert_eq!(serde_json::to_value(&old).unwrap(), "archive");
        assert_eq!(edit_refname("p", "t-0001", 3, 7), "refs/loom/checkpoints/p/t-0001/0003-edit-7");
    }

    #[test]
    fn patch_single_line_preserves_lf_crlf_trailing_newline_and_enforces_cas() {
        // LF with trailing newline.
        assert_eq!(patch_single_line("one\ntwo\nthree\n", 2, "two", "TWO").unwrap(), "one\nTWO\nthree\n");
        // CRLF with trailing newline.
        assert_eq!(patch_single_line("one\r\ntwo\r\nthree\r\n", 2, "two", "TWO").unwrap(), "one\r\nTWO\r\nthree\r\n");
        // Missing trailing newline on edited final line and earlier line.
        assert_eq!(patch_single_line("one\ntwo", 2, "two", "TWO").unwrap(), "one\nTWO");
        assert_eq!(patch_single_line("one\ntwo", 1, "one", "ONE").unwrap(), "ONE\ntwo");
        // Emptying a line is allowed.
        assert_eq!(patch_single_line("one\ntwo\n", 2, "two", "").unwrap(), "one\n\n");
        // CAS mismatch fails cleanly.
        assert!(patch_single_line("one\ntwo\n", 2, "stale", "TWO").unwrap_err().contains("changed on disk"));
        // Out of range / line 0 / empty file fail cleanly.
        assert!(patch_single_line("one\n", 0, "one", "x").unwrap_err().contains("1 or greater"));
        assert!(patch_single_line("one\n", 2, "", "x").unwrap_err().contains("no longer exists"));
        assert!(patch_single_line("", 1, "", "x").unwrap_err().contains("no longer exists"));
        // Rejects LF and CR in replacement.
        assert!(patch_single_line("one\n", 1, "one", "a\nb").unwrap_err().contains("single line"));
        assert!(patch_single_line("one\n", 1, "one", "a\rb").unwrap_err().contains("single line"));
    }

    #[test]
    fn turn_change_record_round_trips_and_extracts_only_write_and_edit_paths() {
        let root = crate::store::temp_home("cp-turn-changes");
        std::fs::create_dir_all(root.join("src")).unwrap();
        let abs = root.join("src/main.rs");
        assert_eq!(declared_write_path("Write", &serde_json::json!({"file_path": abs.to_string_lossy()}), &root).as_deref(), Some("src/main.rs"));
        assert_eq!(declared_write_path("edit", &serde_json::json!({"path": "./src/../src/lib.rs"}), &root).as_deref(), Some("src/lib.rs"));
        assert_eq!(declared_write_path("NotebookEdit", &serde_json::json!({"notebook_path": "nb/demo.ipynb"}), &root).as_deref(), Some("nb/demo.ipynb"));
        assert_eq!(declared_write_path("Read", &serde_json::json!({"file_path": "src/main.rs"}), &root), None);
        assert_eq!(declared_write_path("Bash", &serde_json::json!({"command": "touch a.txt", "path": "a.txt"}), &root), None);
        assert_eq!(declared_write_path("Grep", &serde_json::json!({"path": "src/main.rs"}), &root), None);

        let empty = TurnChangeRecord { turn: 1, ts: 100, declared_writes: Vec::new(), omitted: 0 };
        let empty_json = serde_json::to_string(&empty).unwrap();
        assert!(!empty_json.contains("declared_writes") && !empty_json.contains("omitted"), "{empty_json}");
        assert_eq!(serde_json::from_str::<TurnChangeRecord>(&empty_json).unwrap(), empty);
        let legacy: TurnChangeRecord = serde_json::from_str(r#"{"turn":2}"#).unwrap();
        assert_eq!(legacy, TurnChangeRecord { turn: 2, ts: 0, declared_writes: Vec::new(), omitted: 0 });

        let recs = vec![
            TurnChangeRecord { turn: 1, ts: 10, declared_writes: vec!["a.rs".into(), "b.rs".into()], omitted: 0 },
            TurnChangeRecord { turn: 2, ts: 20, declared_writes: vec!["b.rs".into(), "c.rs".into()], omitted: 3 },
        ];
        assert_eq!(union_declared_writes(&recs), vec!["a.rs", "b.rs", "c.rs"]);
    }
}
