//! Plain files and JSONL under `LOOM_HOME`. No database. The hub is the only writer.
//!
//! ```text
//! config.json  state.json  run/children.json
//! projects/<slug>/{project.json, instructions.md, conversation.jsonl, dispatch.jsonl, usage.jsonl,
//!                  friction.jsonl, coordinator/turns/<n>.json, memory/, library/, threads/<tid>/}
//! projects/.archive/<slug>/
//! ```

use crate::model::*;
use anyhow::{Context, Result};
use serde::{Serialize, de::DeserializeOwned};
use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// One filesystem operation performed by [`Store`], used to target and trace fault injection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FsOp {
    CreateDir,
    CreateTmp,
    WriteTmp,
    SyncTmp,
    Rename,
    Append,
    SyncAppend,
    Read,
    Remove,
}

/// An open temp file staged by [`StoreFs::create_tmp`] before atomic [`StoreFs::rename`].
pub trait StagedFile: Send {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()>;
    fn sync(&mut self) -> io::Result<()>;
}

/// Minimal filesystem boundary for [`Store`], enabling deterministic `EIO` fault injection at
/// every [`Store::write_atomic`] and JSONL crash boundary without OS-level disk faults.
pub trait StoreFs: Send + Sync + std::fmt::Debug {
    fn create_dir_all(&self, path: &Path) -> io::Result<()>;
    fn create_tmp(&self, tmp: &Path) -> io::Result<Box<dyn StagedFile>>;
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    fn read(&self, path: &Path) -> io::Result<Vec<u8>>;
    /// Append `line` to a JSONL file, inserting a leading `\n` first when the existing file is
    /// non-empty and does not end with `\n` (surviving a torn last line).
    fn append_line(&self, path: &Path, line: &[u8]) -> io::Result<()>;
    fn remove_file(&self, path: &Path) -> io::Result<()>;
    /// Flush what [`StoreFs::append_line`] wrote to `path` to storage.
    fn sync_appended(&self, path: &Path) -> io::Result<()> {
        sync_file(&fs::File::open(path)?)
    }

    fn read_to_string(&self, path: &Path) -> io::Result<String> {
        let bytes = self.read(path)?;
        String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    /// Read a JSONL file. A crash or a full disk can cut a row inside a character: bytes that are
    /// not UTF-8 read as U+FFFD, so they spoil only their own row and never the whole file.
    /// That row was already damaged: a rewrite keeps its text, with U+FFFD for the lost character.
    /// A missing file reads as empty.
    fn read_lines(&self, path: &Path) -> String {
        String::from_utf8(self.read(path).unwrap_or_default()).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
    }
}

/// Production filesystem implementation backed directly by `std::fs` and POSIX `fsync`.
#[derive(Clone, Copy, Debug, Default)]
pub struct OsFs;

struct OsStagedFile(fs::File);

impl StagedFile for OsStagedFile {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.write_all(bytes)
    }

    fn sync(&mut self) -> io::Result<()> {
        sync_file(&self.0)
    }
}

impl StoreFs for OsFs {
    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        fs::create_dir_all(path)
    }

    fn create_tmp(&self, tmp: &Path) -> io::Result<Box<dyn StagedFile>> {
        Ok(Box::new(OsStagedFile(fs::File::create(tmp)?)))
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)
    }

    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        fs::read(path)
    }

    fn append_line(&self, path: &Path, line: &[u8]) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut f = fs::OpenOptions::new().create(true).read(true).append(true).open(path)?;
        // A crash can leave the last line torn (no newline). Start a new line, or this row joins it and is lost.
        let mut last = *b"\n";
        if f.metadata()?.len() > 0 {
            f.seek(SeekFrom::End(-1))?;
            f.read_exact(&mut last)?;
        }
        if last[0] != b'\n' {
            let mut buf = Vec::with_capacity(line.len() + 1);
            buf.push(b'\n');
            buf.extend_from_slice(line);
            f.write_all(&buf)?;
        } else {
            f.write_all(line)?;
        }
        Ok(())
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        fs::remove_file(path)
    }
}

/// Construct a genuine POSIX `EIO` (`libc::EIO`) error without OS-level disk faults.
pub fn eio() -> io::Error {
    io::Error::from_raw_os_error(libc::EIO)
}

/// Fault behavior injected when a [`FaultRule`] matches an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultKind {
    /// Fail immediately with POSIX `EIO` without writing bytes.
    Eio,
    /// Write only a truncated prefix (`prefix_bytes`, excluding any trailing `\n`) before failing
    /// with POSIX `EIO`, simulating a mid-write crash / torn file.
    PartialWriteEio { prefix_bytes: usize },
}

/// One deterministic fault-injection rule for [`FaultFs`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FaultRule {
    /// Which operation to match (`None` matches every [`FsOp`]).
    pub op: Option<FsOp>,
    /// Optional substring that must appear in the target path (temp paths preserve the target
    /// filename, e.g. `thread.json.tmp123-0`, so `"thread.json"` matches every atomic phase).
    pub path_contains: Option<String>,
    /// Skip this many matching calls before firing (`0` fails the next matching call).
    pub after_hits: usize,
    /// How many matching calls to fail (`None` fails forever once armed; `Some(1)` is one-shot).
    pub fail_count: Option<usize>,
    /// Fault to inject.
    pub kind: FaultKind,
}

impl FaultRule {
    pub fn once(op: FsOp, path_contains: Option<impl Into<String>>, kind: FaultKind) -> FaultRule {
        FaultRule {
            op: Some(op),
            path_contains: path_contains.map(Into::into),
            after_hits: 0,
            fail_count: Some(1),
            kind,
        }
    }
}

/// Recorded filesystem call observed by [`FaultFs`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FsEvent {
    pub op: FsOp,
    pub path: PathBuf,
    pub injected: bool,
}

#[derive(Debug)]
struct ActiveRule {
    rule: FaultRule,
    seen: usize,
    fired: usize,
}

/// Maximum number of [`FsEvent`] entries retained when [`FaultFs`] tracing is enabled.
pub const MAX_TRACE_EVENTS: usize = 4096;

#[derive(Debug, Default)]
struct FaultState {
    rules: Vec<ActiveRule>,
    tracing: bool,
    trace: VecDeque<FsEvent>,
    injected_count: usize,
}

/// [`StoreFs`] wrapper that deterministically injects POSIX `EIO` (and optional partial/torn
/// writes) at chosen [`FsOp`] crash boundaries while forwarding normal I/O to an inner [`StoreFs`].
///
/// Event tracing is off by default so long MBT campaigns do not retain unbounded `PathBuf`
/// histories; call [`FaultFs::with_tracing`] or [`FaultFs::set_tracing`] when asserting exact
/// operation sequences (bounded to [`MAX_TRACE_EVENTS`]).
#[derive(Debug)]
pub struct FaultFs {
    inner: Arc<dyn StoreFs>,
    state: Arc<Mutex<FaultState>>,
}

impl FaultFs {
    pub fn new(inner: Arc<dyn StoreFs>) -> FaultFs {
        FaultFs { inner, state: Arc::new(Mutex::new(FaultState::default())) }
    }

    /// Wrap [`OsFs`] with deterministic fault injection (tracing disabled by default).
    pub fn os() -> FaultFs {
        FaultFs::new(Arc::new(OsFs))
    }

    /// Enable bounded [`FsEvent`] recording on this [`FaultFs`] (builder style).
    pub fn with_tracing(self) -> FaultFs {
        self.set_tracing(true);
        self
    }

    /// Toggle bounded [`FsEvent`] recording (`false` drops future trace allocations).
    pub fn set_tracing(&self, enabled: bool) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).tracing = enabled;
    }

    /// Inject a one-shot fault on the next matching `(op, path_contains)`.
    pub fn fail_next(&self, op: FsOp, path_contains: Option<impl Into<String>>, kind: FaultKind) {
        self.add_rule(FaultRule::once(op, path_contains, kind));
    }

    pub fn add_rule(&self, rule: FaultRule) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).rules.push(ActiveRule { rule, seen: 0, fired: 0 });
    }

    pub fn clear_rules(&self) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).rules.clear();
    }

    pub fn trace(&self) -> Vec<FsEvent> {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).trace.iter().cloned().collect()
    }

    pub fn clear_trace(&self) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).trace.clear();
    }

    pub fn injected_count(&self) -> usize {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).injected_count
    }

    fn check(&self, op: FsOp, path: &Path) -> Option<FaultKind> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut injected = None;
        if !st.rules.is_empty() {
            let path_str = path.to_string_lossy();
            for active in &mut st.rules {
                if active.rule.op.is_some_and(|want| want != op) {
                    continue;
                }
                if active.rule.path_contains.as_deref().is_some_and(|needle| !path_str.contains(needle)) {
                    continue;
                }
                if active.rule.fail_count.is_some_and(|limit| active.fired >= limit) {
                    continue;
                }
                let hit_index = active.seen;
                active.seen += 1;
                if hit_index >= active.rule.after_hits {
                    active.fired += 1;
                    injected = Some(active.rule.kind);
                    break;
                }
            }
        }
        if injected.is_some() {
            st.injected_count += 1;
        }
        if st.tracing {
            if st.trace.len() >= MAX_TRACE_EVENTS {
                st.trace.pop_front();
            }
            st.trace.push_back(FsEvent { op, path: path.to_path_buf(), injected: injected.is_some() });
        }
        injected
    }
}

struct FaultStagedFile {
    inner: Box<dyn StagedFile>,
    path: PathBuf,
    state: Arc<Mutex<FaultState>>,
}

impl FaultStagedFile {
    fn check(&self, op: FsOp) -> Option<FaultKind> {
        let proxy = FaultFs { inner: Arc::new(OsFs), state: Arc::clone(&self.state) };
        proxy.check(op, &self.path)
    }
}

impl StagedFile for FaultStagedFile {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        if let Some(kind) = self.check(FsOp::WriteTmp) {
            if let FaultKind::PartialWriteEio { prefix_bytes } = kind
                && !bytes.is_empty()
            {
                let cut = prefix_bytes.min(bytes.len().saturating_sub(1));
                if cut > 0 {
                    let _ = self.inner.write_all(&bytes[..cut]);
                }
            }
            return Err(eio());
        }
        self.inner.write_all(bytes)
    }

    fn sync(&mut self) -> io::Result<()> {
        if self.check(FsOp::SyncTmp).is_some() {
            return Err(eio());
        }
        self.inner.sync()
    }
}

impl StoreFs for FaultFs {
    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        if self.check(FsOp::CreateDir, path).is_some() {
            return Err(eio());
        }
        self.inner.create_dir_all(path)
    }

    fn create_tmp(&self, tmp: &Path) -> io::Result<Box<dyn StagedFile>> {
        if self.check(FsOp::CreateTmp, tmp).is_some() {
            return Err(eio());
        }
        let inner = self.inner.create_tmp(tmp)?;
        Ok(Box::new(FaultStagedFile { inner, path: tmp.to_path_buf(), state: Arc::clone(&self.state) }))
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        if self.check(FsOp::Rename, to).is_some() {
            return Err(eio());
        }
        self.inner.rename(from, to)
    }

    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        if self.check(FsOp::Read, path).is_some() {
            return Err(eio());
        }
        self.inner.read(path)
    }

    fn append_line(&self, path: &Path, line: &[u8]) -> io::Result<()> {
        if let Some(kind) = self.check(FsOp::Append, path) {
            if let FaultKind::PartialWriteEio { prefix_bytes } = kind
                && !line.is_empty()
            {
                let without_nl = line.strip_suffix(b"\n").unwrap_or(line);
                let cut = prefix_bytes.min(without_nl.len().saturating_sub(1));
                if cut > 0 {
                    let _ = self.inner.append_line(path, &without_nl[..cut]);
                }
            }
            return Err(eio());
        }
        self.inner.append_line(path, line)
    }

    fn sync_appended(&self, path: &Path) -> io::Result<()> {
        if self.check(FsOp::SyncAppend, path).is_some() {
            return Err(eio());
        }
        self.inner.sync_appended(path)
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        if self.check(FsOp::Remove, path).is_some() {
            return Err(eio());
        }
        self.inner.remove_file(path)
    }
}

#[derive(Clone, Debug)]
pub struct Store {
    pub home: PathBuf,
    fs: Arc<dyn StoreFs>,
}

/// `LOOM_HOME` when set (a leading `~/` is the running user's `HOME`, so one bundle's
/// `LSEnvironment` works for every macOS user, Atlas's helper login too), else
/// `~/Library/Application Support/Loom`.
pub fn default_home() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    if let Ok(h) = std::env::var("LOOM_HOME") {
        if let Some(rest) = h.strip_prefix("~/") {
            return PathBuf::from(home).join(rest);
        }
        if !h.is_empty() {
            return PathBuf::from(h);
        }
    }
    PathBuf::from(home).join("Library/Application Support/Loom")
}

/// Path to `<home>/hub.lock`, held exclusively via `flock(2)` while a hub runs.
pub fn hub_lock_path(home: &Path) -> PathBuf {
    home.join("hub.lock")
}

/// Exclusive advisory lock on `<home>/hub.lock`. Released on drop or process exit.
pub struct HubLock {
    _file: fs::File,
}

impl Drop for HubLock {
    fn drop(&mut self) {
        // Explicitly unlock before closing so a concurrent child process between fork() and
        // execve() (which briefly inherits the FD_CLOEXEC file description) cannot hold the
        // flock past HubLock::drop.
        // SAFETY: `_file` is an open descriptor owned by `self`; LOCK_UN is async-safe and infallible.
        unsafe {
            libc::flock(std::os::fd::AsRawFd::as_raw_fd(&self._file), libc::LOCK_UN);
        }
    }
}

impl HubLock {
    /// Acquire `<home>/hub.lock` without blocking, writing `<pid> app`. Returns `Ok(None)` when
    /// another process holds the lock.
    pub fn try_acquire(home: &Path) -> Result<Option<HubLock>> {
        fs::create_dir_all(home).with_context(|| format!("creating {}", home.display()))?;
        let path = hub_lock_path(home);
        let mut file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .with_context(|| format!("opening {}", path.display()))?;
        // SAFETY: flock on a descriptor owned by `file`; LOCK_NB never blocks.
        let rc = unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&file), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            return Ok(None);
        }
        let _ = file.set_len(0);
        let _ = file.rewind();
        let _ = writeln!(file, "{} app", std::process::id());
        let _ = file.flush();
        Ok(Some(HubLock { _file: file }))
    }

    /// Try to acquire `<home>/hub.lock`, polling briefly if another process is shutting down.
    pub fn acquire_briefly(home: &Path, wait: std::time::Duration) -> HubLockAcquire {
        let deadline = std::time::Instant::now() + wait;
        loop {
            match Self::try_acquire(home) {
                Ok(Some(lock)) => return HubLockAcquire::Acquired(lock),
                Err(_) => return HubLockAcquire::Unavailable,
                Ok(None) => {
                    if std::time::Instant::now() >= deadline {
                        return HubLockAcquire::Held(hub_lock_holder_pid(home));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        }
    }
}

/// Result of [`HubLock::acquire_briefly`].
pub enum HubLockAcquire {
    /// Exclusive lock acquired and held for the Hub's lifetime.
    Acquired(HubLock),
    /// Another live process already holds `<home>/hub.lock` (refuse starting a second hub).
    Held(Option<u32>),
    /// Lock file could not be created/opened (for example a read-only directory).
    Unavailable,
}

/// True when `pid` refers to a live process (`kill(pid, 0)` returns 0 or `EPERM`).
pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: signal 0 only probes process existence; no signal is delivered.
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if rc == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Send `SIGTERM` (or `SIGKILL` when `force_kill` is true) to a single process.
pub fn signal_pid(pid: u32, force_kill: bool) {
    if pid == 0 {
        return;
    }
    let sig = if force_kill { libc::SIGKILL } else { libc::SIGTERM };
    // SAFETY: delivers SIGTERM/SIGKILL to a single non-zero PID.
    unsafe {
        libc::kill(pid as libc::pid_t, sig);
    }
}

/// Send `SIGTERM` to a child process group created with `process_group(0)`.
pub fn terminate_process_group(pgid: u32) {
    if pgid == 0 {
        return;
    }
    // SAFETY: sending SIGTERM to a negative PID targets that process group only.
    unsafe {
        libc::kill(-(pgid as libc::pid_t), libc::SIGTERM);
    }
}

/// Return the live PID currently holding an exclusive flock on `<home>/hub.lock`, if any.
pub fn hub_lock_holder_pid(home: &Path) -> Option<u32> {
    let path = hub_lock_path(home);
    let file = fs::File::open(&path).ok()?;
    // SAFETY: non-blocking flock probe on a descriptor owned by `file`.
    let rc = unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&file), libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 {
        // SAFETY: releasing the probe lock we just acquired on `file`.
        unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&file), libc::LOCK_UN) };
        return None;
    }
    let content = fs::read_to_string(&path).ok()?;
    let pid: u32 = content.split_whitespace().next()?.parse().ok()?;
    pid_alive(pid).then_some(pid)
}

fn temp_path_for(path: &Path) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut name = path.file_name().map(std::ffi::OsString::from).unwrap_or_default();
    name.push(format!(".tmp{}-{seq}", std::process::id()));
    path.with_file_name(name)
}

fn write_atomic_with_fs(fs: &dyn StoreFs, path: &Path, bytes: &[u8], sync: bool) -> Result<()> {
    let tmp = temp_path_for(path);
    let mut f = match fs.create_tmp(&tmp) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if let Some(dir) = path.parent() {
                fs.create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
            }
            fs.create_tmp(&tmp).with_context(|| format!("create {}", tmp.display()))?
        }
        Err(e) => return Err(e).with_context(|| format!("create {}", tmp.display())),
    };
    let staged = f
        .write_all(bytes)
        .with_context(|| format!("write {}", tmp.display()))
        .and_then(|()| {
            if sync {
                f.sync().with_context(|| format!("sync {}", tmp.display()))
            } else {
                Ok(())
            }
        });
    drop(f);
    if let Err(e) = staged {
        let _ = fs.remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = fs.rename(&tmp, path).with_context(|| format!("rename to {}", path.display())) {
        let _ = fs.remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Write via a temp file + rename so a crash never leaves a half-written file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    write_atomic_with_fs(&OsFs, path, bytes, true)
}

/// Returns true when an `fsync` error means the underlying mount (such as SMB, FUSE, or exFAT)
/// does not support `fsync`, rather than a real storage write error (`EIO`, `ENOSPC`, `EDQUOT`).
fn is_unsupported_fsync_err(err: &io::Error) -> bool {
    if matches!(err.kind(), io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput) {
        return true;
    }
    #[cfg(unix)]
    if let Some(code) = err.raw_os_error() {
        return matches!(code, libc::EINVAL | libc::ENOTSUP | libc::EOPNOTSUPP | libc::ENOSYS);
    }
    false
}

/// Flush the file's kernel buffers to storage before the atomic rename. On macOS, `File::sync_all`
/// issues `F_FULLFSYNC` (a ~5 ms global NVMe hardware cache flush per file); POSIX `fsync` keeps
/// crash-safe ordering with the atomic rename at ~0.2 ms per file.
///
/// Unsupported-mount errors (`EINVAL`, `ENOTSUP`, `EOPNOTSUPP`, `ENOSYS` on SMB/FUSE/exFAT) are
/// treated as best-effort `Ok(())` so saves still succeed; real I/O errors (`EIO`, `ENOSPC`) are
/// propagated so `write_atomic` aborts before `rename`.
fn sync_file(f: &fs::File) -> io::Result<()> {
    let res = {
        #[cfg(target_os = "macos")]
        {
            use std::os::fd::AsRawFd;
            // SAFETY: `f` is an open, valid file descriptor for the duration of this call.
            let rc = unsafe { libc::fsync(f.as_raw_fd()) };
            if rc == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
        }
        #[cfg(not(target_os = "macos"))]
        {
            f.sync_all()
        }
    };
    match res {
        Ok(()) => Ok(()),
        Err(e) if is_unsupported_fsync_err(&e) => Ok(()),
        Err(e) => Err(e),
    }
}

pub fn write_json<T: Serialize>(path: &Path, v: &T) -> Result<()> {
    write_atomic(path, serde_json::to_string_pretty(v)?.as_bytes())
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    read_json_with_fs(&OsFs, path)
}

fn read_json_with_fs<T: DeserializeOwned>(fs: &dyn StoreFs, path: &Path) -> Result<T> {
    let s = fs.read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    serde_json::from_str(&s).with_context(|| format!("parse {}", path.display()))
}

pub fn append_jsonl<T: Serialize>(path: &Path, v: &T) -> Result<()> {
    append_jsonl_with_fs(&OsFs, path, v)
}

fn append_jsonl_with_fs<T: Serialize>(fs: &dyn StoreFs, path: &Path, v: &T) -> Result<()> {
    let mut line = serde_json::to_string(v)?;
    line.push('\n');
    fs.append_line(path, line.as_bytes()).with_context(|| format!("append {}", path.display()))
}

/// Read a JSONL file for reading only: lines that do not parse are left out (a torn last line
/// after a crash, or a row from a newer Loom). A file that is written back is read with
/// [`read_rows`] instead, which keeps them.
pub fn read_jsonl<T: DeserializeOwned>(path: &Path) -> Vec<T> {
    OsFs.read_lines(path).lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

pub(crate) fn read_jsonl_from_str<T: DeserializeOwned + Send>(s: &str) -> Vec<T> {
    let lines: Vec<&str> = s.lines().collect();
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
    if lines.len() < 128 || s.len() < 32 * 1024 || workers <= 1 {
        return lines.into_iter().filter_map(|l| serde_json::from_str(l).ok()).collect();
    }
    let chunk = lines.len().div_ceil(workers);
    std::thread::scope(|scope| {
        let handles: Vec<_> = lines
            .chunks(chunk)
            .map(|slice| scope.spawn(move || slice.iter().filter_map(|l| serde_json::from_str::<T>(l).ok()).collect::<Vec<_>>()))
            .collect();
        handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    })
}

/// A JSONL row type that never loses a line: [`Line::parse`] keeps a line it cannot read, and
/// [`Line::line`] writes it back as it was read.
pub trait Line: Sized {
    fn parse(line: &str) -> Self;
    fn line(&self) -> serde_json::Result<String>;
}

/// One line of a JSONL file: a row this build knows, or the line exactly as it was read.
#[derive(Clone, Debug, PartialEq)]
pub enum Row<T> {
    Known(T),
    Unknown(String),
}

impl<T> Row<T> {
    pub fn known(&self) -> Option<&T> {
        match self {
            Row::Known(v) => Some(v),
            Row::Unknown(_) => None,
        }
    }
    pub fn known_mut(&mut self) -> Option<&mut T> {
        match self {
            Row::Known(v) => Some(v),
            Row::Unknown(_) => None,
        }
    }
}

impl<T: DeserializeOwned + Serialize> Line for Row<T> {
    fn parse(line: &str) -> Self {
        serde_json::from_str(line).map_or_else(|_| Row::Unknown(line.to_owned()), Row::Known)
    }
    fn line(&self) -> serde_json::Result<String> {
        match self {
            Row::Known(v) => serde_json::to_string(v),
            Row::Unknown(raw) => Ok(raw.clone()),
        }
    }
}

/// Read every non-blank line of a JSONL file. A line this build cannot read is kept (see
/// [`Line`]), so [`write_rows`] writes it back as it was.
pub fn read_rows<T: Line>(path: &Path) -> Vec<T> {
    OsFs.read_lines(path).lines().filter(|l| !l.trim().is_empty()).map(T::parse).collect()
}

pub(crate) fn read_rows_from_str<T: Line + Send>(s: &str) -> Vec<T> {
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
    if lines.len() < 128 || s.len() < 32 * 1024 || workers <= 1 {
        return lines.into_iter().map(T::parse).collect();
    }
    let chunk = lines.len().div_ceil(workers);
    std::thread::scope(|scope| {
        let handles: Vec<_> = lines
            .chunks(chunk)
            .map(|slice| scope.spawn(move || slice.iter().copied().map(T::parse).collect::<Vec<_>>()))
            .collect();
        handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    })
}

/// How a `transcript.jsonl` line that replaces an earlier row starts; the rest is that row as it
/// is now, with the same `n`. The mark, not the shared `n`, is what replaces: rows that only
/// happen to share an `n` are all kept. A Loom that does not know the mark keeps such a line as a
/// row it cannot read, so it loses nothing.
const SUPERSEDES: &str = r#"{"supersedes":true,"#;
static SUPERSEDES_RE: std::sync::LazyLock<Option<regex::bytes::Regex>> =
    std::sync::LazyLock::new(|| regex::bytes::Regex::new(r#"\{"supersedes":true,"#).ok());

/// The number a complete row was written with, or 0.
fn row_number(line: &str) -> u64 {
    serde_json::from_str::<serde_json::Value>(line).ok().and_then(|v| v["n"].as_u64()).unwrap_or(0)
}

/// The same for a row that nothing replaces: Loom writes `n` first, so the line is not parsed.
fn leading_row_number(line: &str) -> u64 {
    line.strip_prefix(r#"{"n":"#)
        .and_then(|r| r.split_once(','))
        .and_then(|(n, _)| n.parse().ok())
        .unwrap_or_else(|| row_number(line))
}

/// The lines of a `transcript.jsonl` with every replaced row in its latest form, at its original
/// place, and whether the file held any replacement. Every reader of a transcript goes through
/// here. A replacement cut short by a crash is dropped: the row it was to replace is still there.
/// Bytes that are not UTF-8 (a row cut inside a character) spoil only their own line.
pub(crate) fn fold_transcript(raw: &[u8]) -> (Cow<'_, str>, bool) {
    let text = std::str::from_utf8(raw).map_or_else(|_| String::from_utf8_lossy(raw), Cow::Borrowed);
    // A plain literal, which is searched for much faster than one tied to the start of a line.
    let starts_line = |m: regex::bytes::Match<'_>| m.start() == 0 || raw[m.start() - 1] == b'\n';
    if !SUPERSEDES_RE.as_ref().is_none_or(|re| re.find_iter(raw).any(starts_line)) {
        return (text, false);
    }
    let mut rows: Vec<(u64, Cow<'_, str>)> = Vec::new();
    let mut at: HashMap<u64, usize> = HashMap::new();
    let mut found = false;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let Some(rest) = line.strip_prefix(SUPERSEDES) else {
            let n = leading_row_number(line);
            if n > 0 {
                at.insert(n, rows.len());
            }
            rows.push((n, Cow::Borrowed(line)));
            continue;
        };
        found = true;
        let row = format!("{{{rest}");
        let n = row_number(&row);
        if n == 0 {
            continue;
        }
        if let Some(&i) = at.get(&n) {
            rows[i].1 = Cow::Owned(row);
        } else {
            // The row itself never reached the disk (a power loss): put it where its number goes.
            let i = rows.iter().rposition(|r| r.0 > 0 && r.0 < n).map_or(0, |i| i + 1);
            at.values_mut().filter(|v| **v >= i).for_each(|v| *v += 1);
            at.insert(n, i);
            rows.insert(i, (n, Cow::Owned(row)));
        }
    }
    let out: String = rows.iter().flat_map(|(_, row)| [row.as_ref(), "\n"]).collect();
    (Cow::Owned(out), found)
}

/// Rewrite a JSONL file atomically from rows that [`read_rows`] gave (and the caller changed).
pub fn write_rows<T: Line>(path: &Path, rows: &[T]) -> Result<()> {
    write_rows_with_fs(&OsFs, path, rows).map(drop)
}

/// Returns the size of the file it wrote.
fn write_rows_with_fs<T: Line>(fs: &dyn StoreFs, path: &Path, rows: &[T]) -> Result<u64> {
    let mut out = String::new();
    for r in rows {
        out.push_str(&r.line()?);
        out.push('\n');
    }
    write_atomic_with_fs(fs, path, out.as_bytes(), true)?;
    Ok(out.len() as u64)
}

impl Store {
    pub fn new(home: impl Into<PathBuf>) -> Store {
        Store::with_fs(home, Arc::new(OsFs))
    }
    pub fn with_fs(home: impl Into<PathBuf>, fs: Arc<dyn StoreFs>) -> Store {
        Store { home: home.into(), fs }
    }
    pub fn open_default() -> Store {
        Store::new(default_home())
    }
    pub fn fs(&self) -> &Arc<dyn StoreFs> {
        &self.fs
    }

    /// Write `bytes` atomically via temp file + `fsync` + rename through this store's [`StoreFs`].
    pub fn write_atomic(&self, path: &Path, bytes: &[u8]) -> Result<()> {
        write_atomic_with_fs(self.fs.as_ref(), path, bytes, true)
    }
    pub(crate) fn write_json_atomic_nosync<T: Serialize>(&self, path: &Path, v: &T) -> Result<()> {
        write_atomic_with_fs(self.fs.as_ref(), path, serde_json::to_string_pretty(v)?.as_bytes(), false)
    }
    pub fn write_json<T: Serialize>(&self, path: &Path, v: &T) -> Result<()> {
        self.write_atomic(path, serde_json::to_string_pretty(v)?.as_bytes())
    }
    pub fn read_json<T: DeserializeOwned>(&self, path: &Path) -> Result<T> {
        read_json_with_fs(self.fs.as_ref(), path)
    }
    pub fn append_jsonl<T: Serialize>(&self, path: &Path, v: &T) -> Result<()> {
        append_jsonl_with_fs(self.fs.as_ref(), path, v)
    }
    pub fn read_jsonl<T: DeserializeOwned>(&self, path: &Path) -> Vec<T> {
        self.fs.read_lines(path).lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
    }
    pub fn read_rows<T: Line>(&self, path: &Path) -> Vec<T> {
        self.fs.read_lines(path).lines().filter(|l| !l.trim().is_empty()).map(T::parse).collect()
    }
    pub fn write_rows<T: Line>(&self, path: &Path, rows: &[T]) -> Result<()> {
        self.write_rows_sized(path, rows).map(drop)
    }
    /// [`Store::write_rows`], returning the size of the file it wrote.
    pub(crate) fn write_rows_sized<T: Line>(&self, path: &Path, rows: &[T]) -> Result<u64> {
        write_rows_with_fs(self.fs.as_ref(), path, rows)
    }
    /// Append `row` to a transcript as the replacement of the row with its `n` (see
    /// [`fold_transcript`]). Returns the bytes written.
    pub(crate) fn append_superseding(&self, path: &Path, row: &TranscriptItem) -> Result<u64> {
        let row = row.line()?;
        let Some(rest) = row.strip_prefix('{').filter(|_| leading_row_number(&row) > 0) else { anyhow::bail!("a row without a number replaces nothing") };
        let line = format!("{SUPERSEDES}{rest}\n");
        self.fs.append_line(path, line.as_bytes()).with_context(|| format!("append {}", path.display()))?;
        Ok(line.len() as u64)
    }
    pub(crate) fn sync_appended(&self, path: &Path) -> Result<()> {
        self.fs.sync_appended(path).with_context(|| format!("sync {}", path.display()))
    }
    pub fn remove_file(&self, path: &Path) -> io::Result<()> {
        self.fs.remove_file(path)
    }

    pub fn model_backoff_path(&self) -> PathBuf {
        self.home.join("model_backoff.json")
    }

    pub fn load_model_backoff(&self) -> crate::transient::ModelBackoffState {
        self.read_json(&self.model_backoff_path()).unwrap_or_default()
    }

    pub fn save_model_backoff(&self, state: &crate::transient::ModelBackoffState) -> Result<()> {
        self.write_json(&self.model_backoff_path(), state)
    }

    pub fn schedules_path(&self, slug: &str) -> PathBuf {
        self.project_dir(slug).join("schedules.json")
    }

    pub fn load_schedules(&self, slug: &str) -> crate::schedule::ProjectSchedules {
        self.read_json(&self.schedules_path(slug)).unwrap_or_default()
    }

    pub fn save_schedules(&self, slug: &str, schedules: &crate::schedule::ProjectSchedules) -> Result<()> {
        self.write_json(&self.schedules_path(slug), schedules)
    }

    pub fn sleep_checkpoint_path(&self) -> PathBuf {
        self.run_dir().join("sleep_checkpoint.json")
    }

    pub fn load_sleep_checkpoint(&self) -> Option<crate::schedule::SleepCheckpoint> {
        self.read_json(&self.sleep_checkpoint_path()).ok()
    }

    pub fn save_sleep_checkpoint(&self, cp: &crate::schedule::SleepCheckpoint) -> Result<()> {
        self.write_json(&self.sleep_checkpoint_path(), cp)
    }

    pub fn clear_sleep_checkpoint(&self) {
        let _ = self.fs.remove_file(&self.sleep_checkpoint_path());
    }

    pub fn config_path(&self) -> PathBuf {
        self.home.join("config.json")
    }
    pub fn load_config(&self) -> Config {
        self.read_json(&self.config_path()).unwrap_or_default()
    }
    pub fn save_config(&self, c: &Config) -> Result<()> {
        self.write_json(&self.config_path(), c)
    }

    pub fn projects_dir(&self) -> PathBuf {
        self.home.join("projects")
    }
    pub fn archive_dir(&self) -> PathBuf {
        self.projects_dir().join(".archive")
    }
    pub fn project_dir(&self, slug: &str) -> PathBuf {
        self.projects_dir().join(slug)
    }
    pub fn thread_dir(&self, slug: &str, tid: &str) -> PathBuf {
        self.project_dir(slug).join("threads").join(tid)
    }
    /// What a thread's failed setup command printed (`<thread folder>/setup.log`).
    pub fn setup_log(&self, slug: &str, tid: &str) -> PathBuf {
        self.thread_dir(slug, tid).join("setup.log")
    }
    pub fn memory_dir(&self, slug: &str) -> PathBuf {
        self.project_dir(slug).join("memory")
    }
    pub fn library_dir(&self, slug: &str) -> PathBuf {
        self.project_dir(slug).join("library")
    }
    /// Where a thread puts deliverables (`$LOOM_OUTBOX`): a private folder under the user's temp
    /// folder, keyed by this home. Not under the home itself: an agent CLI's own sandbox lets a
    /// session write only in its working folder, the temp folder, and its allow list, so an outbox
    /// in `LOOM_HOME` cannot be written by a pi thread. Loom files the declared files into the
    /// library when the turn reports, so the folder only has to last one turn.
    pub fn outbox_dir(&self, slug: &str, tid: &str) -> PathBuf {
        // FNV-1a of the home path: one folder per LOOM_HOME (the installed app, Loom Dev, tests).
        let key = self.home.to_string_lossy().bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
        std::env::temp_dir().join("loom-outbox").join(format!("{key:016x}")).join(slug).join(tid)
    }
    /// Make a thread's outbox, readable only by this user.
    pub fn ensure_outbox(&self, slug: &str, tid: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = self.outbox_dir(slug, tid);
        if std::fs::create_dir_all(&dir).is_ok() {
            let mut d = dir.as_path();
            // Lock down every level Loom made under the temp folder's `loom-outbox`.
            while let Some(parent) = d.parent() {
                let _ = std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700));
                if d.file_name().is_some_and(|n| n == "loom-outbox") {
                    break;
                }
                d = parent;
            }
        }
        dir
    }
    pub fn run_dir(&self) -> PathBuf {
        self.home.join("run")
    }

    /// Where thread worktrees are created: config, else `~/Developer/Worktrees/loom` when that
    /// parent exists, else `LOOM_HOME/worktrees`.
    pub fn worktree_root(&self, cfg: &Config) -> PathBuf {
        if let Some(r) = cfg.worktree_root.as_deref().filter(|r| !r.is_empty()) {
            return PathBuf::from(r);
        }
        if std::env::var("LOOM_HOME").is_err()
            && let Ok(home) = std::env::var("HOME") {
                let wt = PathBuf::from(home).join("Developer/Worktrees");
                if wt.is_dir() {
                    return wt.join("loom");
                }
            }
        self.home.join("worktrees")
    }

    /// Where this project's thread worktrees are created: its own folder when it sets one, else
    /// the Loom folder ([`Store::worktree_root`]).
    pub fn project_worktree_root(&self, cfg: &Config, p: &Project) -> PathBuf {
        match p.worktree_root.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
            Some(r) => PathBuf::from(r),
            None => self.worktree_root(cfg),
        }
    }

    pub fn list_projects(&self) -> Vec<Project> {
        let mut out = self.list_in(&self.projects_dir());
        out.sort_by(|a, b| b.created.cmp(&a.created).then(a.slug.cmp(&b.slug)));
        out
    }
    pub fn list_archived(&self) -> Vec<Project> {
        let mut out = self.list_in(&self.archive_dir());
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }
    fn list_in(&self, dir: &Path) -> Vec<Project> {
        let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
        rd.flatten()
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            .filter_map(|e| self.read_json::<Project>(&e.path().join("project.json")).ok())
            .collect()
    }

    pub fn load_project(&self, slug: &str) -> Result<Project> {
        self.read_json(&self.project_dir(slug).join("project.json"))
    }
    pub fn save_project(&self, p: &Project) -> Result<()> {
        self.write_json(&self.project_dir(&p.slug).join("project.json"), p)
    }

    /// A slug not used by any active or archived project, or reserved by the Tour sandbox.
    pub fn free_slug(&self, name: &str) -> String {
        let base = slugify(name, 40);
        let taken = |s: &str| s == crate::tour::TOUR_SLUG || self.project_dir(s).exists() || self.archive_dir().join(s).exists();
        if !taken(&base) {
            return base;
        }
        let mut i = 2u64;
        loop {
            let cand = format!("{base}-{i}");
            if !taken(&cand) {
                return cand;
            }
            i += 1;
        }
    }

    pub fn instructions(&self, slug: &str) -> String {
        self.fs.read_to_string(&self.project_dir(slug).join("instructions.md")).unwrap_or_default()
    }
    pub fn save_instructions(&self, slug: &str, text: &str) -> Result<()> {
        anyhow::ensure!(text.chars().count() <= INSTRUCTIONS_LIMIT, "instructions exceed {INSTRUCTIONS_LIMIT} characters");
        self.write_atomic(&self.project_dir(slug).join("instructions.md"), text.as_bytes())
    }

    pub fn principles_path(&self, slug: &str) -> PathBuf {
        self.project_dir(slug).join("principles.json")
    }
    pub fn principles_dir(&self, slug: &str) -> PathBuf {
        self.project_dir(slug).join("principles")
    }
    pub fn principles(&self, slug: &str) -> crate::principles::PrinciplesRegistry {
        self.read_json(&self.principles_path(slug)).unwrap_or_default()
    }
    pub fn save_principles(&self, slug: &str, reg: &crate::principles::PrinciplesRegistry) -> Result<()> {
        self.write_json(&self.principles_path(slug), reg)
    }
    pub fn principle_doc_path(&self, slug: &str, file: &str) -> PathBuf {
        self.principles_dir(slug).join(file)
    }
    pub fn read_principle_doc(&self, slug: &str, file: &str) -> Option<String> {
        self.fs.read_to_string(&self.principle_doc_path(slug, file)).ok()
    }
    pub fn save_principle_doc(&self, slug: &str, file: &str, text: &str) -> Result<()> {
        self.write_atomic(&self.principle_doc_path(slug, file), text.as_bytes())
    }
    pub fn remove_principle_doc(&self, slug: &str, file: &str) -> io::Result<()> {
        self.remove_file(&self.principle_doc_path(slug, file))
    }

    /// The coordinator's plan (`plan.md`) and when the hub last changed it (`plan.json`).
    pub fn plan(&self, slug: &str) -> (String, crate::plan::PlanMeta) {
        let dir = self.project_dir(slug);
        (self.fs.read_to_string(&dir.join("plan.md")).unwrap_or_default(), self.read_json(&dir.join("plan.json")).unwrap_or_default())
    }
    /// Write the plan, then its stamp: a crash between the two leaves the new text with the old
    /// stamp, which reads as an older update, never as a missing plan.
    pub fn save_plan(&self, slug: &str, text: &str, meta: crate::plan::PlanMeta) -> Result<()> {
        anyhow::ensure!(text.chars().count() <= crate::plan::PLAN_LIMIT, "the plan exceeds {} characters", crate::plan::PLAN_LIMIT);
        let dir = self.project_dir(slug);
        self.write_atomic(&dir.join("plan.md"), text.as_bytes())?;
        self.write_json(&dir.join("plan.json"), &meta)
    }

    pub fn conversation_path(&self, slug: &str) -> PathBuf {
        self.project_dir(slug).join("conversation.jsonl")
    }
    pub fn conversation(&self, slug: &str) -> Vec<ConvEntry> {
        read_rows_from_str(&self.fs.read_lines(&self.conversation_path(slug)))
    }

    pub fn load_thread(&self, slug: &str, tid: &str) -> Result<ThreadMeta> {
        self.read_json(&self.thread_dir(slug, tid).join("thread.json"))
    }
    pub fn save_thread(&self, slug: &str, t: &ThreadMeta) -> Result<()> {
        self.write_json(&self.thread_dir(slug, &t.id).join("thread.json"), t)
    }
    pub(crate) fn save_thread_cached_head(&self, slug: &str, t: &ThreadMeta) -> Result<()> {
        self.write_json_atomic_nosync(&self.thread_dir(slug, &t.id).join("thread.json"), t)
    }
    pub fn list_threads(&self, slug: &str) -> Vec<ThreadMeta> {
        let Ok(rd) = fs::read_dir(self.project_dir(slug).join("threads")) else { return Vec::new() };
        let paths: Vec<PathBuf> = rd.flatten().map(|e| e.path().join("thread.json")).collect();
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
        let fs_ref = self.fs.as_ref();
        let parse_one = |p: &Path| -> Option<ThreadMeta> {
            let bytes = fs_ref.read(p).ok()?;
            serde_json::from_slice(&bytes).ok()
        };
        let mut out: Vec<ThreadMeta> = if paths.len() < 16 || workers <= 1 {
            paths.iter().filter_map(|p| parse_one(p)).collect()
        } else {
            let chunk = paths.len().div_ceil(workers);
            std::thread::scope(|scope| {
                let handles: Vec<_> = paths
                    .chunks(chunk)
                    .map(|slice| scope.spawn(move || slice.iter().filter_map(|p| parse_one(p)).collect::<Vec<_>>()))
                    .collect();
                handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
            })
        };
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }
    pub fn transcript_path(&self, slug: &str, tid: &str) -> PathBuf {
        self.thread_dir(slug, tid).join("transcript.jsonl")
    }
    /// Append-only per-turn declared-write ledger (`threads/<tid>/turn_changes.jsonl`).
    pub fn turn_changes_path(&self, slug: &str, tid: &str) -> PathBuf {
        self.thread_dir(slug, tid).join("turn_changes.jsonl")
    }
    pub fn read_turn_changes(&self, slug: &str, tid: &str) -> Vec<crate::checkpoint::TurnChangeRecord> {
        self.read_jsonl(&self.turn_changes_path(slug, tid))
    }
    pub fn append_turn_change(&self, slug: &str, tid: &str, record: &crate::checkpoint::TurnChangeRecord) -> Result<()> {
        self.append_jsonl(&self.turn_changes_path(slug, tid), record)
    }
    /// Raw CLI stdout lines archived for one thread (rotated beside it as `raw.jsonl.1`).
    pub fn raw_log_path(&self, slug: &str, tid: &str) -> PathBuf {
        self.thread_dir(slug, tid).join("raw.jsonl")
    }
    /// Remove a thread's raw CLI archive (`raw.jsonl` and its rotated backup).
    pub fn remove_raw_logs(&self, slug: &str, tid: &str) {
        loom_engine::archive::RawArchive::remove_logs(&self.raw_log_path(slug, tid));
    }
    pub fn transcript(&self, slug: &str, tid: &str) -> Vec<TranscriptItem> {
        self.transcript_folded(slug, tid).0
    }
    /// [`Store::transcript`], and whether the file holds replaced rows (see [`fold_transcript`]).
    pub(crate) fn transcript_folded(&self, slug: &str, tid: &str) -> (Vec<TranscriptItem>, bool) {
        let Ok(raw) = self.fs.read(&self.transcript_path(slug, tid)) else { return (Vec::new(), false) };
        let (text, folded) = fold_transcript(&raw);
        (read_rows_from_str(&text), folded)
    }
    /// The transcript's lines as [`Store::transcript`] reads them.
    pub(crate) fn transcript_text(&self, slug: &str, tid: &str) -> Option<String> {
        let raw = self.fs.read(&self.transcript_path(slug, tid)).ok()?;
        Some(fold_transcript(&raw).0.into_owned())
    }

    pub fn usage(&self, slug: &str) -> Vec<UsageRow> {
        read_jsonl_from_str(&self.fs.read_lines(&self.project_dir(slug).join("usage.jsonl")))
    }
    /// Usage totals of every active project, biggest spender first, and their sum. A project
    /// with no `usage.jsonl` (or an empty one) counts as zero.
    pub fn usage_all(&self, now: i64) -> (Vec<crate::usage::ProjectUsage>, crate::usage::Totals, Vec<crate::usage::Window>) {
        let mut every = Vec::new();
        let (rows, total) = crate::usage::by_project(self.list_projects().into_iter().map(|p| {
            let rows = self.usage(&p.slug);
            every.extend(rows.iter().cloned());
            (p.slug, p.name, rows)
        }));
        (rows, total, crate::usage::windows(&every, now))
    }
    pub fn append_usage(&self, slug: &str, row: &UsageRow) -> Result<()> {
        self.append_jsonl(&self.project_dir(slug).join("usage.jsonl"), row)
    }

    pub fn pipeline_path(&self, slug: &str) -> PathBuf {
        self.project_dir(slug).join("pipeline.jsonl")
    }

    pub fn pipeline(&self, slug: &str) -> Vec<PipelineEvent> {
        read_jsonl_from_str(&self.fs.read_lines(&self.pipeline_path(slug)))
    }

    pub fn append_pipeline(&self, slug: &str, event: &PipelineEvent) -> Result<()> {
        self.append_jsonl(&self.pipeline_path(slug), event)
    }

    pub fn genui_health_path(&self, slug: &str) -> PathBuf {
        self.project_dir(slug).join("genui_health.jsonl")
    }

    pub fn genui_health(&self, slug: &str) -> Vec<GenUiEvent> {
        read_jsonl_from_str(&self.fs.read_lines(&self.genui_health_path(slug)))
    }

    pub fn append_genui_health(&self, slug: &str, event: &GenUiEvent) -> Result<()> {
        self.append_jsonl(&self.genui_health_path(slug), event)
    }

    /// Maximum number of entries retained in active `projects/<slug>/friction.jsonl` before
    /// older entries rotate to `friction.jsonl.1`.
    pub const FRICTION_MAX_ENTRIES: usize = 200;

    pub fn friction_path(&self, slug: &str) -> PathBuf {
        self.project_dir(slug).join("friction.jsonl")
    }

    pub fn friction_backup_path(&self, slug: &str) -> PathBuf {
        self.project_dir(slug).join("friction.jsonl.1")
    }

    pub fn friction(&self, slug: &str) -> Vec<FrictionEntry> {
        self.read_jsonl(&self.friction_path(slug))
    }

    pub fn friction_count(&self, slug: &str) -> usize {
        self.friction(slug).len()
    }

    /// Append worker-reported harness issues to `projects/<slug>/friction.jsonl`, enforcing
    /// [`Store::FRICTION_MAX_ENTRIES`] with single-generation rotation to `friction.jsonl.1`.
    /// Returns the active entry count in `friction.jsonl` after the write.
    pub fn append_friction(&self, slug: &str, entries: &[FrictionEntry]) -> Result<usize> {
        self.append_friction_bounded(slug, entries, Self::FRICTION_MAX_ENTRIES)
    }

    pub fn append_friction_bounded(&self, slug: &str, entries: &[FrictionEntry], max_entries: usize) -> Result<usize> {
        self.append_jsonl_bounded(&self.friction_path(slug), &self.friction_backup_path(slug), entries, max_entries)
    }

    fn write_friction_entries(&self, slug: &str, entries: &[FrictionEntry]) -> Result<()> {
        let mut out = String::new();
        for row in entries {
            out.push_str(&serde_json::to_string(row)?);
            out.push('\n');
        }
        self.write_atomic(&self.friction_path(slug), out.as_bytes())
    }

    /// Remove the first matching tooling note from `projects/<slug>/friction.jsonl` atomically
    /// and return the remaining active entries.
    pub fn dismiss_friction(&self, slug: &str, entry: &FrictionEntry) -> Result<Vec<FrictionEntry>> {
        let mut active = self.friction(slug);
        if let Some(pos) = active.iter().position(|e| e == entry) {
            active.remove(pos);
            self.write_friction_entries(slug, &active)?;
        }
        Ok(active)
    }

    /// Clear all active tooling notes from `projects/<slug>/friction.jsonl` atomically and
    /// return the previously active entries (for Undo).
    pub fn dismiss_all_friction(&self, slug: &str) -> Result<Vec<FrictionEntry>> {
        let removed = self.friction(slug);
        if !removed.is_empty() {
            self.write_friction_entries(slug, &[])?;
        }
        Ok(removed)
    }

    /// Restore previously dismissed tooling notes into `projects/<slug>/friction.jsonl`
    /// atomically (deduplicating exact matches, preserving chronological `ts` order, and
    /// enforcing [`Store::FRICTION_MAX_ENTRIES`]). Returns the resulting active entries.
    pub fn restore_friction(&self, slug: &str, entries: &[FrictionEntry]) -> Result<Vec<FrictionEntry>> {
        let mut active = self.friction(slug);
        if entries.is_empty() {
            return Ok(active);
        }
        let mut changed = false;
        for row in entries {
            if !active.iter().any(|e| e == row) {
                active.push(row.clone());
                changed = true;
            }
        }
        if !changed {
            return Ok(active);
        }
        active.sort_by_key(|e| e.ts);
        if active.len() > Self::FRICTION_MAX_ENTRIES {
            let drop = active.len() - Self::FRICTION_MAX_ENTRIES;
            active.drain(..drop);
        }
        self.write_friction_entries(slug, &active)?;
        Ok(active)
    }

    fn append_jsonl_bounded<T: Clone + Serialize + DeserializeOwned>(
        &self,
        path: &Path,
        backup_path: &Path,
        entries: &[T],
        max_entries: usize,
    ) -> Result<usize> {
        let existing: Vec<T> = self.read_jsonl(path);
        if entries.is_empty() || max_entries == 0 {
            return Ok(existing.len());
        }
        if existing.len() + entries.len() <= max_entries {
            for row in entries {
                self.append_jsonl(path, row)?;
            }
            return Ok(existing.len() + entries.len());
        }
        let mut all = existing;
        all.extend(entries.iter().cloned());
        let split = all.len() - max_entries;
        let (evicted, kept) = all.split_at(split);
        if !evicted.is_empty() {
            let mut bak = String::new();
            for row in evicted {
                bak.push_str(&serde_json::to_string(row)?);
                bak.push('\n');
            }
            self.write_atomic(backup_path, bak.as_bytes())?;
        }
        let mut out = String::new();
        for row in kept {
            out.push_str(&serde_json::to_string(row)?);
            out.push('\n');
        }
        self.write_atomic(path, out.as_bytes())?;
        Ok(kept.len())
    }

    // ---- phase 3 lane A (Q1 handoff, Q3 import): add above this line ----
    // ----
    /// Where a thread's merge-check list lives.
    pub fn checks_path(&self, slug: &str, tid: &str) -> PathBuf {
        self.thread_dir(slug, tid).join("checks.json")
    }
    pub fn checks(&self, slug: &str, tid: &str) -> Vec<crate::checks::Check> {
        self.read_json(&self.checks_path(slug, tid)).unwrap_or_default()
    }
    /// The safeguards a gate (merge, Auto-pilot) decides on. A `checks.json` that exists but cannot
    /// be read comes back as one blocking safeguard, never as an empty list: an unreadable file
    /// must not look like "no safeguards".
    pub fn checks_for_gate(&self, slug: &str, tid: &str) -> Vec<crate::checks::Check> {
        match self.read_json::<Vec<crate::checks::Check>>(&self.checks_path(slug, tid)) {
            Ok(list) => list,
            Err(e) if e.root_cause().downcast_ref::<io::Error>().is_some_and(|io| io.kind() == io::ErrorKind::NotFound) => Vec::new(),
            Err(_) => vec![crate::checks::unreadable()],
        }
    }
    pub fn save_checks(&self, slug: &str, tid: &str, c: &[crate::checks::Check]) -> Result<()> {
        self.write_json(&self.checks_path(slug, tid), &c)
    }
    /// Where a thread's latest pre-land Advisor review lives.
    pub fn advisor_path(&self, slug: &str, tid: &str) -> PathBuf {
        self.thread_dir(slug, tid).join("advisor.json")
    }
    pub fn advisor(&self, slug: &str, tid: &str) -> Option<crate::advisor::AdvisorRecord> {
        self.read_json(&self.advisor_path(slug, tid)).ok()
    }
    pub fn save_advisor(&self, slug: &str, tid: &str, r: &crate::advisor::AdvisorRecord) -> Result<()> {
        self.write_json(&self.advisor_path(slug, tid), r)
    }
    /// Persisted gated remote operations (`remote_ops.json`, D1) for a project.
    pub fn remote_ops_path(&self, slug: &str) -> PathBuf {
        self.project_dir(slug).join("remote_ops.json")
    }
    pub fn remote_ops(&self, slug: &str) -> Vec<crate::remote::RemoteOpRecord> {
        self.read_json(&self.remote_ops_path(slug)).unwrap_or_default()
    }
    pub fn save_remote_ops(&self, slug: &str, ops: &[crate::remote::RemoteOpRecord]) -> Result<()> {
        self.write_json(&self.remote_ops_path(slug), &ops)
    }
    /// Persisted cross-project Coordinator queries (`project_queries.json`).
    pub fn project_queries_path(&self, slug: &str) -> PathBuf {
        self.project_dir(slug).join("project_queries.json")
    }
    pub fn project_queries(&self, slug: &str) -> Vec<crate::model::ProjectQueryRecord> {
        self.read_json(&self.project_queries_path(slug)).unwrap_or_default()
    }
    pub fn save_project_queries(&self, slug: &str, queries: &[crate::model::ProjectQueryRecord]) -> Result<()> {
        self.write_json(&self.project_queries_path(slug), &queries)
    }
    /// Persisted dismissed Ideas titles (`ideas_dismissed.json`, newest first, capped at 50).
    pub fn ideas_dismissed_path(&self, slug: &str) -> PathBuf { self.project_dir(slug).join("ideas_dismissed.json") }
    pub fn ideas_dismissed(&self, slug: &str) -> Vec<String> { self.read_json(&self.ideas_dismissed_path(slug)).unwrap_or_default() }
    pub fn save_ideas_dismissed(&self, slug: &str, titles: &[String]) -> Result<()> { self.write_json(&self.ideas_dismissed_path(slug), &titles) }
    /// Maximum entries retained in active `projects/<slug>/ideas_outcomes.jsonl` before rotation.
    pub const IDEAS_OUTCOMES_MAX_ENTRIES: usize = 200;
    pub fn ideas_outcomes_path(&self, slug: &str) -> PathBuf { self.project_dir(slug).join("ideas_outcomes.jsonl") }
    pub fn ideas_outcomes_backup_path(&self, slug: &str) -> PathBuf { self.project_dir(slug).join("ideas_outcomes.jsonl.1") }
    pub fn ideas_outcomes(&self, slug: &str) -> Vec<crate::ideas::IdeaOutcomeEvent> { self.read_jsonl(&self.ideas_outcomes_path(slug)) }
    pub fn append_ideas_outcomes(&self, slug: &str, entries: &[crate::ideas::IdeaOutcomeEvent]) -> Result<usize> {
        self.append_jsonl_bounded(&self.ideas_outcomes_path(slug), &self.ideas_outcomes_backup_path(slug), entries, Self::IDEAS_OUTCOMES_MAX_ENTRIES)
    }
    /// Remove the most recent `Dismissed` outcome event matching `title` (paired with Dismiss Undo).
    pub fn undo_last_dismissed_idea_outcome(&self, slug: &str, title: &str) -> Result<bool> {
        let mut entries = self.ideas_outcomes(slug);
        let Some(pos) = entries.iter().rposition(|e| {
            e.event == crate::ideas::IdeaOutcomeKind::Dismissed
                && e.title.as_deref().is_some_and(|t| t.trim().eq_ignore_ascii_case(title.trim()))
        }) else {
            return Ok(false);
        };
        entries.remove(pos);
        let mut out = String::new();
        for row in &entries {
            out.push_str(&serde_json::to_string(row)?);
            out.push('\n');
        }
        self.write_atomic(&self.ideas_outcomes_path(slug), out.as_bytes())?;
        Ok(true)
    }
    /// Local routing calibration directory (`projects/<slug>/routing/`).
    pub fn routing_dir(&self, slug: &str) -> PathBuf {
        self.project_dir(slug).join("routing")
    }
    pub fn routing_stats_path(&self, slug: &str) -> PathBuf {
        self.routing_dir(slug).join("stats.json")
    }
    pub fn routing_catalog_seen_path(&self, slug: &str) -> PathBuf {
        self.routing_dir(slug).join("catalog_seen.json")
    }
    pub fn routing_log_path(&self, slug: &str) -> PathBuf {
        self.routing_dir(slug).join("log.jsonl")
    }
    pub fn routing_rules_path(&self, slug: &str) -> PathBuf {
        self.routing_dir(slug).join("rules.md")
    }
    pub fn routing_rules(&self, slug: &str) -> String {
        self.fs.read_to_string(&self.routing_rules_path(slug)).unwrap_or_default()
    }
    /// Save `projects/<slug>/routing/rules.md` after taking a [`crate::memory::HistoryBatch`] snapshot
    /// so `undo_routing_rules` can restore the previous file (or delete it if newly created).
    pub fn save_routing_rules(&self, slug: &str, text: &str, ts: i64) -> Result<()> {
        const MAX_ROUTING_HISTORY: usize = 20;
        let dir = self.routing_dir(slug);
        self.fs.create_dir_all(&dir)?;
        let mut batch = crate::memory::HistoryBatch::new();
        batch.snapshot_file(&dir, "rules.md", ts)?;
        crate::memory::HistoryBatch::prune_history_in_dir(&dir, MAX_ROUTING_HISTORY);
        if text.trim().is_empty() {
            let p = self.routing_rules_path(slug);
            match self.fs.remove_file(&p) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(e.into()),
            }
        }
        self.write_atomic(&self.routing_rules_path(slug), text.as_bytes())
    }
    /// Append one Markdown rule line to `projects/<slug>/routing/rules.md` with a `HistoryBatch` snapshot.
    pub fn append_routing_rule(&self, slug: &str, rule_line: &str, ts: i64) -> Result<String> {
        let current = self.routing_rules(slug);
        let next = crate::routing::append_rule_markdown(&current, rule_line);
        if next != current {
            self.save_routing_rules(slug, &next, ts)?;
        }
        Ok(next)
    }
    pub fn undo_routing_rules(&self, slug: &str) -> Result<Option<String>> {
        crate::memory::HistoryBatch::undo_in_dir(&self.routing_dir(slug))
    }
    pub fn routing_rules_history_len(&self, slug: &str) -> usize {
        crate::memory::HistoryBatch::history_len_in_dir(&self.routing_dir(slug))
    }
    pub fn routing_stats(&self, slug: &str) -> crate::routing::RoutingStats {
        self.read_json(&self.routing_stats_path(slug)).unwrap_or_default()
    }
    pub fn save_routing_stats(&self, slug: &str, stats: &crate::routing::RoutingStats) -> Result<()> {
        self.write_json(&self.routing_stats_path(slug), stats)
    }
    pub fn routing_catalog_seen(&self, slug: &str) -> crate::routing::CatalogSeen {
        self.read_json(&self.routing_catalog_seen_path(slug)).unwrap_or_default()
    }
    pub fn save_routing_catalog_seen(&self, slug: &str, seen: &crate::routing::CatalogSeen) -> Result<()> {
        self.write_json(&self.routing_catalog_seen_path(slug), seen)
    }
    pub fn append_routing_log(&self, slug: &str, entry: &crate::routing::RoutingLogEntry) -> Result<()> {
        self.append_jsonl(&self.routing_log_path(slug), entry)
    }
    pub fn routing_log(&self, slug: &str) -> Vec<crate::routing::RoutingLogEntry> {
        self.read_jsonl(&self.routing_log_path(slug))
    }
    pub fn thread_prompt_snippet(&self, slug: &str, tid: &str, max_chars: usize) -> Option<String> {
        let s = self.fs.read_to_string(&self.thread_dir(slug, tid).join("prompt.md")).ok()?;
        let t = s.trim();
        (!t.is_empty()).then(|| t.chars().take(max_chars).collect())
    }
    // ---- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line ----
}

#[cfg(test)]
pub(crate) fn temp_home(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let base = std::env::var("LOOM_TEST_TMP").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    let p = base.join(format!("loom-test-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unreadable_config_keeps_the_safety_gates_on() {
        // Known good: a valid config that opts in to Auto-pilot and auto mode is honored.
        let store = Store::new(temp_home("cfg-gates"));
        fs::write(store.config_path(), r#"{"default_autopilot":true,"default_permission_mode":"auto"}"#).unwrap();
        let good = store.load_config();
        assert!(good.default_autopilot && good.default_permission_mode == crate::model::PermissionMode::Auto);
        // Known bad: truncated, wrong-typed, unknown-mode, binary and empty files all fall back to
        // the defaults, where Auto-pilot is off and the permission mode still asks.
        for bad in [&b"{\"default_autopilot\":true,\"default_perm"[..], br#"{"default_autopilot":"yes"}"#, &[0xff, 0xfe, 0x00, 0x7b][..], b""] {
            fs::write(store.config_path(), bad).unwrap();
            let c = store.load_config();
            assert!(!c.default_autopilot, "{}", String::from_utf8_lossy(bad));
            assert_eq!(c.default_permission_mode, crate::model::PermissionMode::AcceptEdits, "{}", String::from_utf8_lossy(bad));
        }
        // A mode word Loom does not know reads as a mode that asks (manual), never as auto.
        fs::write(store.config_path(), r#"{"default_autopilot":true,"default_permission_mode":"yolo"}"#).unwrap();
        assert_eq!(store.load_config().default_permission_mode, crate::model::PermissionMode::Manual);
        let _ = fs::remove_file(store.config_path());
        assert!(!store.load_config().default_autopilot, "a missing config is the default too");
    }

    #[test]
    fn an_unreadable_safeguards_file_blocks_the_merge_guard_instead_of_reading_as_none() {
        use crate::checks::{Status, refusal};
        let store = Store::new(temp_home("checks-gate"));
        let path = store.checks_path("demo", "t-0001");
        // A thread with no file has no safeguards: nothing blocks.
        assert!(store.checks_for_gate("demo", "t-0001").is_empty());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        // Known good: a readable list is returned as it is, settled or not.
        store.save_checks("demo", "t-0001", &[crate::checks::Check { id: 1, text: "ok".into(), status: Status::Confirmed, ..Default::default() }]).unwrap();
        let list = store.checks_for_gate("demo", "t-0001");
        assert_eq!(list.len(), 1);
        assert_eq!(refusal(&list, None), None);
        // Known bad: a damaged file is one blocking safeguard, so the merge guard refuses.
        for bad in [&b"[{\"id\":1,\"text\""[..], br#"{"not":"a list"}"#, &[0xff, 0x00][..]] {
            fs::write(&path, bad).unwrap();
            let list = store.checks_for_gate("demo", "t-0001");
            assert_eq!(list.len(), 1, "{}", String::from_utf8_lossy(bad));
            assert_eq!(list[0].status, Status::NeedsYou);
            assert!(refusal(&list, None).is_some_and(|r| r.contains("could not be read")));
            assert!(store.checks("demo", "t-0001").is_empty(), "the editing read is unchanged, so the stand-in is never saved");
        }
    }

    #[test]
    fn jsonl_round_trips_and_survives_a_torn_last_line() {
        let home = temp_home("jsonl");
        let p = home.join("a/b.jsonl");
        let e = |n| ConvEntry { n, ts: 1, body: crate::model::ConvBody::User { text: format!("m{n}"), attachments: vec![] } };
        append_jsonl(&p, &e(1)).unwrap();
        append_jsonl(&p, &e(2)).unwrap();
        fs::OpenOptions::new().append(true).open(&p).unwrap().write_all(b"{\"n\":3,\"ts\"").unwrap();
        let rows: Vec<ConvEntry> = read_rows(&p);
        assert_eq!(&rows[..2], &[e(1), e(2)]);
        // The torn line is kept as it was, so a rewrite does not lose it.
        assert!(matches!(rows[2].body, crate::model::ConvBody::Unknown(_)));
        // The next append starts a new line instead of joining the torn one.
        append_jsonl(&p, &e(4)).unwrap();
        let rows: Vec<ConvEntry> = read_rows(&p);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[3], e(4));
        write_rows(&p, &rows).unwrap();
        assert!(fs::read_to_string(&p).unwrap().contains("
{\"n\":3,\"ts\"
"));
    }

    #[test]
    fn stored_genui_cards_read_as_fallback_text_and_are_written_back_untouched() {
        let s = Store::new(temp_home("legacy-ui"));
        let card = |fallback: &str| format!(r#"{{"v":1,"id":"c","key":"k","fallback":"{fallback}","component":{{"kind":"chart","series":[1]}}}}"#);
        let conv = format!(r#"{{"n":1,"ts":1,"kind":"coordinator","text":"Here.","ui":[{}]}}"#, card("Build (1 of 2 done)"));
        let only_cards = format!(r#"{{"n":2,"ts":2,"kind":"coordinator","text":"","ui":[{},{{"v":9,"id":"x"}}]}}"#, card("Table (2 rows)"));
        write_atomic(&s.conversation_path("demo"), format!("{conv}\n{only_cards}\n").as_bytes()).unwrap();
        let rows = s.conversation("demo");
        assert_eq!(rows[0].text(), "Here.", "the stored text is not changed");
        let cards = |e: &ConvEntry| {
            if let crate::model::ConvBody::Coordinator { text, ui, .. } = &e.body {
                crate::model::with_card_text(text, ui).into_owned()
            } else {
                String::new()
            }
        };
        assert_eq!(cards(&rows[0]), "Here.\n\nBuild (1 of 2 done)");
        assert_eq!(cards(&rows[1]), "Table (2 rows)");
        // A rewrite of the file keeps every card field as it was.
        write_rows(&s.conversation_path("demo"), &rows).unwrap();
        let back = fs::read_to_string(s.conversation_path("demo")).unwrap();
        let (a, b): (serde_json::Value, serde_json::Value) = (serde_json::from_str(&conv).unwrap(), serde_json::from_str(back.lines().next().unwrap()).unwrap());
        assert_eq!(a["ui"], b["ui"]);
        let item = format!(r#"{{"n":1,"ts":1,"kind":"report","text":"Done.","status":"done","ui":[{}]}}"#, card("Plan (1 of 1 done)"));
        write_atomic(&s.transcript_path("demo", "t-0001"), format!("{item}\n").as_bytes()).unwrap();
        let items = s.transcript("demo", "t-0001");
        let report = items[0].report().unwrap();
        assert_eq!(crate::model::with_card_text(&report.text, &report.ui), "Done.\n\nPlan (1 of 1 done)");
    }

    #[test]
    fn free_slug_avoids_active_and_archived_projects() {
        let s = Store::new(temp_home("slug"));
        fs::create_dir_all(s.project_dir("demo")).unwrap();
        fs::create_dir_all(s.archive_dir().join("demo-2")).unwrap();
        assert_eq!(s.free_slug("Demo"), "demo-3");
        assert_eq!(s.free_slug("Other"), "other");
        assert_ne!(s.free_slug(crate::tour::TOUR_NAME), crate::tour::TOUR_SLUG);
        assert_ne!(s.free_slug(crate::tour::TOUR_SLUG), crate::tour::TOUR_SLUG);
    }

    #[test]
    fn instructions_limit_is_enforced_on_save() {
        let s = Store::new(temp_home("instr"));
        s.save_instructions("p", &"x".repeat(INSTRUCTIONS_LIMIT)).unwrap();
        assert!(s.save_instructions("p", &"x".repeat(INSTRUCTIONS_LIMIT + 1)).is_err());
        assert_eq!(s.instructions("p").len(), INSTRUCTIONS_LIMIT);
    }

    fn bare_project(slug: &str) -> Project {
        serde_json::from_value(serde_json::json!({"id": slug, "slug": slug, "name": slug.to_uppercase(), "created": 0})).unwrap()
    }

    #[test]
    fn a_project_worktree_root_overrides_the_loom_folder() {
        let s = Store::new(temp_home("wtroot"));
        let cfg = Config { worktree_root: Some("/tmp/loom-wt".into()), ..Config::default() };
        let mut p = bare_project("p");
        assert_eq!(s.project_worktree_root(&cfg, &p), PathBuf::from("/tmp/loom-wt"), "None inherits the Loom folder");
        p.worktree_root = Some("  ".into());
        assert_eq!(s.project_worktree_root(&cfg, &p), PathBuf::from("/tmp/loom-wt"), "a blank override is no override");
        p.worktree_root = Some("/Volumes/Fast/wt".into());
        assert_eq!(s.project_worktree_root(&cfg, &p), PathBuf::from("/Volumes/Fast/wt"));
        // It round-trips through project.json, and an old file without it loads as None.
        s.save_project(&p).unwrap();
        assert_eq!(s.list_projects()[0].worktree_root.as_deref(), Some("/Volumes/Fast/wt"));
        assert_eq!(bare_project("q").worktree_root, None);
    }

    #[test]
    fn usage_all_reads_every_project_and_skips_missing_files() {
        let s = Store::new(temp_home("usage-all"));
        s.save_project(&bare_project("a")).unwrap();
        s.save_project(&bare_project("b")).unwrap();
        let u = loom_engine::TurnUsage { input: 7, output: 3, ..Default::default() };
        s.append_usage("a", &crate::usage::row(1, "coordinator", None, "pi", "m", &u, Some(0.1))).unwrap();
        // b has no usage.jsonl; a torn line in a is skipped.
        fs::OpenOptions::new().append(true).open(s.project_dir("a").join("usage.jsonl")).unwrap().write_all(b"{\"ts\":").unwrap();
        let (rows, total, windows) = s.usage_all(i64::MAX);
        assert_eq!(windows[2].total, total, "all time holds every row");
        assert_eq!(windows[0].total.turns, 0, "nothing is within a day of the far future");
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].slug.as_str(), rows[0].totals.turns), ("a", 1));
        assert_eq!((rows[1].slug.as_str(), rows[1].totals.turns), ("b", 0));
        assert_eq!((total.tokens(), total.cost_usd), (10, Some(0.1)));

        // pipeline.jsonl roundtrip and torn-line resilience.
        let ev = PipelineEvent {
            ts: 42,
            tid: "t-0001".into(),
            phase: TurnPhase::Rebase,
            trigger: "host_rebase".into(),
            duration_ms: 120,
            cost_usd: Some(0.0),
            outcome: PipelineOutcome::Resolved,
            findings_delta: None,
            preset: None,
            risk_tier: None,
        };
        s.append_pipeline("a", &ev).unwrap();
        fs::OpenOptions::new().append(true).open(s.pipeline_path("a")).unwrap().write_all(b"{\"ts\":").unwrap();
        assert_eq!(s.pipeline("a"), vec![ev]);
        assert!(s.pipeline("b").is_empty());

        // genui_health.jsonl roundtrip and zero-prompt-leakage guarantee.
        let secret = "SUPER_SECRET_USER_PROMPT_TOKEN_991";
        let g = GenUiEvent::from_reply(
            77,
            "coordinator",
            None,
            2,
            &format!("{secret}\n\n```openui\nroot = Card([Text(\"{secret}\")], title: \"Status\")\n```"),
        );
        s.append_genui_health("a", &g).unwrap();
        let raw = fs::read_to_string(s.genui_health_path("a")).unwrap();
        assert!(!raw.contains(secret), "genui_health.jsonl must never record prompt or reply text");
        assert_eq!(s.genui_health("a"), vec![g]);
        assert!(s.genui_health("b").is_empty());
    }

    #[test]
    fn app_layers_and_appearance_persist_in_config_json() {
        let s = Store::new(temp_home("cfg-layers"));
        // An old config.json without the new fields loads with their defaults.
        fs::write(s.home.join("config.json"), b"{\"keep_awake\": false}").unwrap();
        let old = s.load_config();
        assert_eq!((old.instructions.as_str(), old.env.len(), old.appearance), ("", 0, Appearance::System));
        let mut c = old.clone();
        c.instructions = "Write in plain English.".into();
        c.env.insert("TZ".into(), "UTC".into());
        c.appearance = Appearance::Dark;
        s.save_config(&c).unwrap();
        let back = s.load_config();
        assert_eq!(back, c);
        assert!(fs::read_to_string(s.home.join("config.json")).unwrap().contains("\"appearance\": \"dark\""));
    }

    #[test]
    fn rows_keep_a_line_this_build_cannot_read_as_it_was() {
        #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
        struct R {
            n: u32,
        }
        let dir = temp_home("rows");
        let path = dir.join("rows.jsonl");
        // A good row, a row from a newer build (wrong shape), a torn last line, a blank line.
        let raw = "{\"n\":1}\n{\"n\":\"later\",\"extra\":[1,2]}\n\n{\"n\":";
        fs::write(&path, raw).unwrap();
        let mut rows = read_rows::<Row<R>>(&path);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0], Row::Known(R { n: 1 }));
        assert_eq!(rows[1], Row::Unknown("{\"n\":\"later\",\"extra\":[1,2]}".into()));
        assert_eq!(rows[2], Row::Unknown("{\"n\":".into()));
        assert_eq!(read_jsonl::<R>(&path), vec![R { n: 1 }], "the read-only view skips them");
        // Change the known row; the other two come back byte for byte.
        rows[0].known_mut().unwrap().n = 9;
        write_rows(&path, &rows).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "{\"n\":9}\n{\"n\":\"later\",\"extra\":[1,2]}\n{\"n\":\n");
        // A missing file has no rows.
        assert!(read_rows::<Row<R>>(&dir.join("none.jsonl")).is_empty());
    }

    #[test]
    fn a_row_cut_inside_a_character_costs_only_itself() {
        let s = Store::new(temp_home("cut-char"));
        let path = s.conversation_path("demo");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for text in ["one", "two"] {
            s.append_jsonl(&path, &serde_json::json!({"kind": "you", "ts": 1, "text": text})).unwrap();
        }
        // The disk filled up in the middle of `é`, then Loom started again and went on.
        let whole = fs::read(&path).unwrap();
        fs::write(&path, [whole.as_slice(), b"{\"kind\":\"you\",\"text\":\"caf\xc3"].concat()).unwrap();
        s.append_jsonl(&path, &serde_json::json!({"kind": "you", "ts": 2, "text": "three"})).unwrap();
        assert_eq!(s.conversation("demo").len(), 4);
        assert_eq!(s.read_jsonl::<serde_json::Value>(&path).len(), 3);
        let rows = s.read_rows::<Row<serde_json::Value>>(&path);
        assert_eq!(rows.iter().filter(|r| r.known().is_some()).count(), 3);
        s.write_rows(&path, &rows).unwrap();
        assert_eq!(s.conversation("demo").len(), 4);
        assert_eq!(read_rows::<Row<serde_json::Value>>(&path).len(), 4);
        assert_eq!(read_jsonl::<serde_json::Value>(&path).len(), 3);
    }

    fn collect_jsonl_files(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                collect_jsonl_files(&p, out);
            } else if matches!(p.file_name().and_then(|n| n.to_str()), Some("conversation.jsonl" | "transcript.jsonl")) {
                out.push(p);
            }
        }
    }

    fn strip_empty_json(v: &serde_json::Value) -> Option<serde_json::Value> {
        use serde_json::Value;
        match v {
            Value::Null => None,
            Value::String(x) if x.is_empty() => None,
            Value::Array(a) if a.is_empty() => None,
            Value::Array(a) => Some(Value::Array(a.iter().map(|x| strip_empty_json(x).unwrap_or(Value::Null)).collect())),
            Value::Object(o) => Some(Value::Object(o.iter().filter_map(|(k, x)| Some((k.clone(), strip_empty_json(x)?))).collect())).filter(|o| o.as_object().is_some_and(|o| !o.is_empty())),
            Value::Bool(_) | Value::Number(_) | Value::String(_) => Some(v.clone()),
        }
    }

    fn check_jsonl_roundtrip<T: Line + PartialEq>(file: &Path, out: &Path, known: impl Fn(&T) -> bool) -> usize {
        let raw = fs::read_to_string(file).unwrap();
        let lines: Vec<&str> = raw.lines().filter(|l| !l.trim().is_empty()).collect();
        let rows = read_rows::<T>(file);
        assert_eq!(rows.len(), lines.len(), "{}: a row was dropped", file.display());
        write_rows(out, &rows).unwrap();
        let written = fs::read_to_string(out).unwrap();
        assert_eq!(written.lines().count(), lines.len(), "{}: a row was dropped on write", file.display());
        assert!(read_rows::<T>(out) == rows, "{}: the written file reads back different", file.display());
        for (i, (line, back)) in lines.iter().zip(written.lines()).enumerate() {
            assert!(known(&rows[i]), "{}: row {} no longer loads", file.display(), i + 1);
            let (a, b): (serde_json::Value, serde_json::Value) = (serde_json::from_str(line).unwrap(), serde_json::from_str(back).unwrap());
            let upgraded = a.get("status").and_then(|s| s.as_str()) == Some("interrupted_user");
            for (k, v) in a.as_object().unwrap() {
                if upgraded && matches!(k.as_str(), "status" | "asked") {
                    continue;
                }
                assert!(strip_empty_json(v) == b.get(k).and_then(strip_empty_json), "{}: row {}: field {k} is lost or changed on write", file.display(), i + 1);
            }
        }
        rows.len()
    }

    /// Reads the copy of real data in `LOOM_DATA_COPY` (a path under `.scratch/data-copy`). It never
    /// reads the installed app's folder. Run: `LOOM_DATA_COPY=.scratch/data-copy cargo test -p loom-core -- --ignored data_copy`.
    #[test]
    #[ignore]
    fn data_copy_every_project_thread_and_row_still_loads() {
        let Ok(path) = std::env::var("LOOM_DATA_COPY") else { panic!("set LOOM_DATA_COPY to a copy of the data folder") };
        assert!(!path.contains("Application Support"), "the test reads a copy, never the app's own folder");
        let s = Store::new(path.clone());
        let _ = s.load_config().project_defaults();
        for p in s.list_projects() {
            for t in s.list_threads(&p.slug) {
                let dir = s.thread_dir(&p.slug, &t.id);
                for file in ["checkpoints.jsonl", "comments.jsonl"] {
                    let raw = fs::read_to_string(dir.join(file)).unwrap_or_default();
                    let lines = raw.lines().filter(|l| !l.trim().is_empty()).count();
                    let ck = read_rows::<Row<crate::checkpoint::Checkpoint>>(&dir.join(file));
                    if file == "checkpoints.jsonl" {
                        let unknown = ck.iter().filter(|r| r.known().is_none()).count();
                        assert_eq!(ck.len(), lines, "{}/{}: a row was dropped", p.slug, t.id);
                        assert_eq!(unknown, 0, "{}/{}: a checkpoint row no longer loads", p.slug, t.id);
                    }
                }
            }
        }
        let mut files = Vec::new();
        collect_jsonl_files(Path::new(&path), &mut files);
        let out = temp_home("data-copy").join("rewrite.jsonl");
        let mut n = 0;
        for f in &files {
            n += if f.ends_with("conversation.jsonl") {
                check_jsonl_roundtrip::<ConvEntry>(f, &out, |e| !matches!(e.body, crate::model::ConvBody::Unknown(_)))
            } else {
                check_jsonl_roundtrip::<crate::model::TranscriptItem>(f, &out, |i| !matches!(i.body, crate::model::Item::Unknown(_)))
            };
        }
        eprintln!("{} files, {n} rows", files.len());
    }

    fn has_eio(err: &anyhow::Error) -> bool {
        err.chain().any(|cause| {
            cause
                .downcast_ref::<io::Error>()
                .and_then(io::Error::raw_os_error)
                == Some(libc::EIO)
        })
    }

    #[test]
    fn fault_fs_write_atomic_preserves_prior_content_at_every_crash_boundary() {
        let home = temp_home("fault-atomic");
        let fault = Arc::new(FaultFs::os().with_tracing());
        let store = Store::with_fs(&home, fault.clone());
        let target = home.join("projects/demo/threads/t-0001/thread.json");

        // Commit initial v1 payload cleanly.
        let v1 = br#"{"version":1,"state":"queued"}"#;
        store.write_atomic(&target, v1).unwrap();
        assert_eq!(fs::read(&target).unwrap(), v1);

        // Every atomic phase failure must propagate POSIX EIO and leave v1 completely intact.
        let v2 = br#"{"version":2,"state":"working","payload":"extra-bytes-for-partial-write"}"#;
        for (op, kind) in [
            (FsOp::CreateTmp, FaultKind::Eio),
            (FsOp::WriteTmp, FaultKind::Eio),
            (FsOp::WriteTmp, FaultKind::PartialWriteEio { prefix_bytes: 12 }),
            (FsOp::SyncTmp, FaultKind::Eio),
            (FsOp::Rename, FaultKind::Eio),
        ] {
            fault.clear_rules();
            fault.clear_trace();
            fault.fail_next(op, Some("thread.json"), kind);

            let err = store.write_atomic(&target, v2).expect_err("expected injected EIO");
            assert!(has_eio(&err), "expected EIO for {op:?}/{kind:?}, got: {err:#}");
            assert_eq!(fs::read(&target).unwrap(), v1, "prior v1 corrupted after {op:?}/{kind:?}");

            let trace = fault.trace();
            if matches!(op, FsOp::CreateTmp | FsOp::WriteTmp | FsOp::SyncTmp) {
                assert!(
                    !trace.iter().any(|e| e.op == FsOp::Rename),
                    "rename must not run when {op:?} failed: {trace:?}"
                );
            }
        }

        // Power-loss simulation: WriteTmp fails with partial write AND cleanup Remove also fails
        // with EIO, leaving an orphan `.tmp*` file beside `thread.json`; target remains intact.
        fault.clear_rules();
        fault.fail_next(FsOp::WriteTmp, Some("thread.json"), FaultKind::PartialWriteEio { prefix_bytes: 10 });
        fault.fail_next(FsOp::Remove, Some("thread.json"), FaultKind::Eio);
        let err = store.write_atomic(&target, v2).expect_err("expected injected EIO");
        assert!(has_eio(&err));
        assert_eq!(fs::read(&target).unwrap(), v1);
        let dir_entries: Vec<String> = fs::read_dir(target.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(dir_entries.iter().any(|n| n.contains(".tmp")), "expected orphan tmp file: {dir_entries:?}");

        // Once faults clear, the next write_atomic commits v2 cleanly.
        fault.clear_rules();
        store.write_atomic(&target, v2).unwrap();
        assert_eq!(fs::read(&target).unwrap(), v2);
    }

    #[test]
    fn fault_fs_create_dir_and_partial_append_recover_cleanly() {
        let home = temp_home("fault-append");
        let fault = Arc::new(FaultFs::os());
        let store = Store::with_fs(&home, fault.clone());

        // CreateDir EIO when parent does not yet exist.
        let nested = home.join("brand_new/sub/config.json");
        fault.fail_next(FsOp::CreateDir, Some("brand_new"), FaultKind::Eio);
        let err = store.write_atomic(&nested, b"{}").expect_err("expected CreateDir EIO");
        assert!(has_eio(&err));
        assert!(!nested.exists());

        // Append JSONL: commit row 1, then inject a torn PartialWriteEio on row 2, then commit row 3.
        let log = home.join("projects/demo/conversation.jsonl");
        let entry = |n: u64| ConvEntry {
            n,
            ts: n as i64,
            body: crate::model::ConvBody::User { text: format!("msg-{n}"), attachments: vec![] },
        };
        store.append_jsonl(&log, &entry(1)).unwrap();

        fault.clear_rules();
        fault.fail_next(FsOp::Append, Some("conversation.jsonl"), FaultKind::PartialWriteEio { prefix_bytes: 14 });
        let err = store.append_jsonl(&log, &entry(2)).expect_err("expected Append EIO");
        assert!(has_eio(&err));

        // Row 1 is intact; the torn line is preserved as Unknown; row 3 starts on a fresh line.
        fault.clear_rules();
        store.append_jsonl(&log, &entry(3)).unwrap();
        let rows: Vec<ConvEntry> = store.read_rows(&log);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0], entry(1));
        assert!(matches!(rows[1].body, crate::model::ConvBody::Unknown(_)));
        assert_eq!(rows[2], entry(3));
    }

    #[test]
    fn os_fs_sync_classifies_unsupported_mounts_vs_real_io_errors() {
        for code in [libc::EINVAL, libc::ENOTSUP, libc::EOPNOTSUPP, libc::ENOSYS] {
            assert!(is_unsupported_fsync_err(&io::Error::from_raw_os_error(code)), "errno {code} should be ignored on unsupported mounts");
        }
        for code in [libc::EIO, libc::ENOSPC] {
            assert!(!is_unsupported_fsync_err(&io::Error::from_raw_os_error(code)), "errno {code} must abort write_atomic before rename");
        }
    }

    #[test]
    fn friction_appends_and_rotates_with_bounded_retention() {
        let home = temp_home("friction");
        let store = Store::new(&home);
        let entry = |i: u32| FrictionEntry {
            ts: 1_800_000_000 + i as i64,
            thread: format!("t-{i:04}"),
            turn: i,
            what: format!("issue {i}"),
            evidence: format!("ev {i}"),
        };
        assert_eq!(store.friction_count("demo"), 0);
        // Within cap: fast append path, no backup file yet.
        let n = store.append_friction_bounded("demo", &[entry(1), entry(2)], 3).unwrap();
        assert_eq!(n, 2);
        assert_eq!(store.friction("demo"), vec![entry(1), entry(2)]);
        assert!(!store.friction_backup_path("demo").exists());

        // Cross cap: active file keeps newest 3, evicted rows rotate to friction.jsonl.1.
        let n = store.append_friction_bounded("demo", &[entry(3), entry(4), entry(5)], 3).unwrap();
        assert_eq!(n, 3);
        assert_eq!(store.friction("demo"), vec![entry(3), entry(4), entry(5)]);
        let bak: Vec<FrictionEntry> = store.read_jsonl(&store.friction_backup_path("demo"));
        assert_eq!(bak, vec![entry(1), entry(2)]);

        // Another overflow replaces the single rotated backup rather than growing unboundedly.
        let n = store.append_friction_bounded("demo", &[entry(6)], 3).unwrap();
        assert_eq!(n, 3);
        assert_eq!(store.friction("demo"), vec![entry(4), entry(5), entry(6)]);
        let bak: Vec<FrictionEntry> = store.read_jsonl(&store.friction_backup_path("demo"));
        assert_eq!(bak, vec![entry(3)]);

        // Backup write failure propagates an error and leaves active friction.jsonl intact.
        let fault = Arc::new(FaultFs::os());
        let fstore = Store::with_fs(&home, fault.clone());
        fault.fail_next(FsOp::SyncTmp, Some("friction.jsonl.1"), FaultKind::Eio);
        let err = fstore.append_friction_bounded("demo", &[entry(7)], 3).expect_err("expected backup EIO");
        assert!(has_eio(&err));
        assert_eq!(fstore.friction("demo"), vec![entry(4), entry(5), entry(6)]);
    }

    #[test]
    fn friction_dismiss_dismiss_all_and_restore_persist_atomically() {
        let home = temp_home("friction-dismiss");
        let store = Store::new(&home);
        let entry = |i: u32| FrictionEntry {
            ts: 1_800_000_000 + i as i64,
            thread: format!("t-{i:04}"),
            turn: i,
            what: format!("tooling note {i}"),
            evidence: format!("stderr {i}"),
        };
        store.append_friction("demo", &[entry(1), entry(2), entry(3)]).unwrap();

        // Dismiss one entry and confirm persistence on reload.
        let left = store.dismiss_friction("demo", &entry(2)).unwrap();
        assert_eq!(left, vec![entry(1), entry(3)]);
        assert_eq!(store.friction("demo"), vec![entry(1), entry(3)]);

        // Restore the dismissed entry back into chronological order; idempotent on repeat.
        let restored = store.restore_friction("demo", &[entry(2)]).unwrap();
        assert_eq!(restored, vec![entry(1), entry(2), entry(3)]);
        assert_eq!(store.friction("demo"), vec![entry(1), entry(2), entry(3)]);
        assert_eq!(store.restore_friction("demo", &[entry(2)]).unwrap(), vec![entry(1), entry(2), entry(3)]);

        // Dismiss all and confirm reload is empty, then restore all.
        let removed = store.dismiss_all_friction("demo").unwrap();
        assert_eq!(removed, vec![entry(1), entry(2), entry(3)]);
        assert!(store.friction("demo").is_empty());
        assert_eq!(store.friction_count("demo"), 0);

        let back = store.restore_friction("demo", &removed).unwrap();
        assert_eq!(back, vec![entry(1), entry(2), entry(3)]);
        assert_eq!(store.friction("demo"), vec![entry(1), entry(2), entry(3)]);

        // EIO during dismiss leaves existing friction.jsonl intact.
        let fault = Arc::new(FaultFs::os());
        let fstore = Store::with_fs(&home, fault.clone());
        fault.fail_next(FsOp::SyncTmp, Some("friction.jsonl"), FaultKind::Eio);
        let err = fstore.dismiss_friction("demo", &entry(1)).expect_err("expected EIO");
        assert!(has_eio(&err));
        assert_eq!(fstore.friction("demo"), vec![entry(1), entry(2), entry(3)]);
    }
}
