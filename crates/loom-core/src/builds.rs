//! Build folders in thread worktrees. Both jobs run off the hub thread.
//!
//! - **Clean up.** The hourly sweep removes build output (`target`, `node_modules`, ...) from the
//!   worktrees of threads that were merged or marked done long enough ago. It removes a folder
//!   only inside a linked git worktree, only when git ignores it and it holds no tracked file,
//!   and only while no build holds Cargo's locks and no running program comes from it. The
//!   worktree, its branch and every tracked file stay; building again makes the folder again.
//! - **Reuse.** Loom keeps one recent Rust build per repository (a seed, made from a done
//!   thread's `target/debug`. When no done thread has one, the repository's own `target/debug`
//!   serves). A seed has no `incremental` folder. A new worktree's `target` starts as one APFS
//!   `clonefile(2)` of it,
//!   when the seed and the worktree use the same `rustc`. A clone shares the seed's disk blocks
//!   until a file changes. Never a full copy: off APFS, or across volumes, nothing is reused.
//!   Reuse is safe because a new worktree's checkout writes every tracked file now, after the
//!   seed was built: Cargo sees the worktree's own crates as changed and builds them again, and
//!   reuses only what their sources do not touch (registry and git dependencies).
//!
//! Loom's own files for this live in `.loom` (seeds, staging, trash) inside each worktree folder
//! (a project's own, or the Loom folder), on the volume of its worktrees, so a move is one
//! rename and a clone is possible.

use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::Instant;

/// Build output folders, each with the files at the worktree root that mark the tool that makes
/// it. A folder counts only when one of its markers is there.
pub const BUILD_DIRS: &[(&str, &[&str])] = &[
    ("target", &["Cargo.toml", "pom.xml"]),
    (".blaze", &["Cargo.toml"]),
    (".build", &["Package.swift"]),
    ("node_modules", &["package.json"]),
    (".next", &["package.json"]),
    ("build", &["build.gradle", "build.gradle.kts", "settings.gradle", "settings.gradle.kts"]),
    (".gradle", &["build.gradle", "build.gradle.kts", "settings.gradle", "settings.gradle.kts"]),
    (".zig-cache", &["build.zig"]),
    ("zig-out", &["build.zig"]),
];

/// Readers clone a seed; the sweep takes it to replace or remove one, so a clone never reads a
/// seed that is being swapped out.
static SEED_LOCK: RwLock<()> = RwLock::new(());

/// `<root>/.loom`: Loom's own folder beside the project folders (a project slug never starts
/// with a dot).
pub fn loom_dir(root: &Path) -> PathBuf {
    root.join(".loom")
}

/// Where the seed of one repository of one project lives.
pub fn seed_dir(root: &Path, slug: &str, repo: &str) -> PathBuf {
    loom_dir(root).join("seeds").join(slug).join(repo)
}

fn trash_dir(root: &Path) -> PathBuf {
    loom_dir(root).join("trash")
}

fn staging_dir(root: &Path) -> PathBuf {
    loom_dir(root).join("staging")
}

/// A name no other staging or trash entry has.
fn unique(label: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{label}-{}-{nanos}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst))
}

fn is_real_dir(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_dir())
}

/// The build folders at the root of `worktree`: names from [`BUILD_DIRS`] whose marker file is
/// there and whose folder is a real directory (a symlink is never followed).
pub fn present(worktree: &Path) -> Vec<&'static str> {
    BUILD_DIRS.iter().filter(|(name, markers)| markers.iter().any(|m| worktree.join(m).is_file()) && is_real_dir(&worktree.join(name))).map(|(name, _)| *name).collect()
}

/// Why `<worktree>/<name>` must stay, or `None` when it may go: the worktree must be a linked git
/// worktree (its `.git` is a file, never a main checkout's folder), and the build folder a real
/// directory that git ignores and that holds no tracked file.
pub fn refusal(worktree: &Path, name: &str) -> Option<String> {
    if !std::fs::symlink_metadata(worktree.join(".git")).is_ok_and(|m| m.file_type().is_file()) {
        return Some("the folder is not a linked git worktree".into());
    }
    if !is_real_dir(&worktree.join(name)) {
        return Some(format!("{name} is not a folder"));
    }
    match crate::git::git(worktree, &["ls-files", "-z", "--", name]) {
        Ok(o) if o.ok && o.stdout.is_empty() => {}
        Ok(o) if o.ok => return Some(format!("{name} holds tracked files")),
        Ok(o) => return Some(format!("git ls-files failed: {}", o.stderr.trim())),
        Err(e) => return Some(format!("git ls-files failed: {e:#}")),
    }
    match crate::git::git(worktree, &["check-ignore", "-q", "--", name]) {
        Ok(o) if o.ok => None,
        Ok(_) => Some(format!("git does not ignore {name}")),
        Err(e) => Some(format!("git check-ignore failed: {e:#}")),
    }
}

/// Why a build folder inside a research thread's cloned work directory (`threads/<tid>/work/<repo>`)
/// must stay, or `None` when it may go: must be a real directory inside a git clone/worktree
/// under `work_root`, ignored by git, with zero tracked files.
pub fn refusal_in_research_clone(repo_dir: &Path, work_root: &Path, name: &str) -> Option<String> {
    if !repo_dir.starts_with(work_root) || !repo_dir.join(".git").exists() {
        return Some("the folder is not a git clone inside thread work".into());
    }
    if !is_real_dir(&repo_dir.join(name)) {
        return Some(format!("{name} is not a folder"));
    }
    match crate::git::git(repo_dir, &["ls-files", "-z", "--", name]) {
        Ok(o) if o.ok && o.stdout.is_empty() => {}
        Ok(o) if o.ok => return Some(format!("{name} holds tracked files")),
        Ok(o) => return Some(format!("git ls-files failed: {}", o.stderr.trim())),
        Err(e) => return Some(format!("git ls-files failed: {e:#}")),
    }
    match crate::git::git(repo_dir, &["check-ignore", "-q", "--", name]) {
        Ok(o) if o.ok => None,
        Ok(_) => Some(format!("git does not ignore {name}")),
        Err(e) => Some(format!("git check-ignore failed: {e:#}")),
    }
}

/// The executable of every running process, or `None` when they cannot be listed.
pub fn running_executables() -> Option<Vec<PathBuf>> {
    crate::procs::ProcessTable::capture().map(|t| t.executables())
}

/// The first running program that comes from inside `dir`.
pub fn runs_from<'a>(exes: &'a [PathBuf], dir: &Path) -> Option<&'a PathBuf> {
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    exes.iter().find(|e| e.starts_with(&dir))
}

/// Cargo's lock files in a build folder: `.cargo*lock` in each profile folder, and one level
/// further down for a target triple (`<triple>/<profile>/.cargo-lock`).
fn cargo_lock_files(dir: &Path) -> Vec<PathBuf> {
    fn locks_in(dir: &Path, out: &mut Vec<PathBuf>, subdirs: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            match e.file_type() {
                Ok(t) if t.is_file() && name.starts_with(".cargo") && name.ends_with("lock") => out.push(e.path()),
                Ok(t) if t.is_dir() => subdirs.push(e.path()),
                _ => {}
            }
        }
    }
    let (mut out, mut profiles, mut nested) = (Vec::new(), Vec::new(), Vec::new());
    locks_in(dir, &mut out, &mut profiles);
    for p in &profiles {
        locks_in(p, &mut out, &mut nested);
    }
    for n in &nested {
        locks_in(n, &mut out, &mut Vec::new());
    }
    out
}

/// Held `flock(2)` guard; `LOCK_UN` on drop avoids ghost locks across concurrent `fork`+`exec`.
#[derive(Debug)]
struct CargoLock(std::fs::File);
impl Drop for CargoLock {
    fn drop(&mut self) {
        // SAFETY: `self.0` owns a valid open descriptor for the whole `drop` call.
        unsafe { libc::flock(std::os::unix::io::AsRawFd::as_raw_fd(&self.0), libc::LOCK_UN); }
    }
}

/// Hold every Cargo lock file in `dir` exclusively; dropping the guards unlocks them.
fn lock_cargo(dir: &Path) -> Result<Vec<CargoLock>, String> {
    let mut held = Vec::new();
    for path in cargo_lock_files(dir) {
        let Ok(file) = std::fs::File::open(&path) else { continue };
        // SAFETY: flock on a descriptor this function owns; it touches no memory.
        if unsafe { libc::flock(std::os::unix::io::AsRawFd::as_raw_fd(&file), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(format!("a build is running (it holds {})", path.strip_prefix(dir).unwrap_or(&path).display()));
        }
        held.push(CargoLock(file));
    }
    Ok(held)
}

/// Move `dir` into the trash with one rename, then delete it there. When the rename cannot reach
/// the trash (another volume), delete it in place.
fn discard(dir: &Path, trash: &Path, label: &str) -> std::io::Result<()> {
    let _ = std::fs::create_dir_all(trash);
    let dest = trash.join(unique(label));
    match std::fs::rename(dir, &dest) {
        Ok(()) => std::fs::remove_dir_all(&dest),
        Err(_) => std::fs::remove_dir_all(dir),
    }
}

/// Delete what an interrupted sweep left in the trash, and staging older than an hour (a clone
/// that a preparation started a moment ago is still in use).
fn empty_trash(root: &Path) {
    if let Ok(rd) = std::fs::read_dir(trash_dir(root)) {
        for e in rd.flatten() {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
    if let Ok(rd) = std::fs::read_dir(staging_dir(root)) {
        for e in rd.flatten() {
            let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age.as_secs() > 3600);
            if old {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
}

fn volume(path: &Path) -> Option<libc::statfs> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: an all-zero statfs is a valid value to fill; the path is NUL-terminated.
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a NUL-terminated path and `s` is a valid, writable statfs.
    (unsafe { libc::statfs(c.as_ptr(), &mut s) } == 0).then_some(s)
}

/// Bytes free to programs on the volume that holds `path`.
pub fn free_bytes(path: &Path) -> Option<u64> {
    volume(path).map(|s| s.f_bavail.saturating_mul(u64::from(s.f_bsize)))
}

pub(crate) fn on_apfs(path: &Path) -> bool {
    volume(path).is_some_and(|s| s.f_fstypename.starts_with(&b"apfs\0".map(|b| b as libc::c_char)))
}

/// Clone the file or folder tree `src` to `dst` (which must not exist) with one `clonefile(2)`.
fn clone_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    const CLONE_NOFOLLOW: u32 = 0x0001;
    let s = std::ffi::CString::new(src.as_os_str().as_bytes())?;
    let d = std::ffi::CString::new(dst.as_os_str().as_bytes())?;
    // SAFETY: both paths are NUL-terminated and live across the call.
    if unsafe { libc::clonefile(s.as_ptr(), d.as_ptr(), CLONE_NOFOLLOW) } == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// Rename `from` to `to` only when nothing is at `to`: an install never replaces a folder.
fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let f = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    let t = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both paths are NUL-terminated and live across the call.
    if unsafe { libc::renamex_np(f.as_ptr(), t.as_ptr(), libc::RENAME_EXCL) } == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// Why a clone could not be made, in words.
fn clone_error(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(libc::EXDEV) => "the build and the worktree are on different volumes".into(),
        Some(libc::ENOTSUP) => "the volume does not support APFS clones".into(),
        _ if e.kind() == std::io::ErrorKind::Unsupported => "APFS clones are only on macOS".into(),
        _ => format!("the clone failed ({e})"),
    }
}

// ---- toolchains ---------------------------------------------------------------------------

/// The `rustc --version` line that a thread working in `dir` gets: `rustc` found on the PATH
/// Loom gives workers, after the project's environment. `None` when there is no `rustc`.
pub fn current_rustc(dir: &Path, env: &[(String, String)]) -> Option<String> {
    let path = env.iter().rev().find(|(k, _)| k == "PATH").map(|(_, v)| v.clone()).unwrap_or_else(loom_engine::resolve::child_path_env);
    let rustc = path.split(':').filter(|d| !d.is_empty()).map(|d| Path::new(d).join("rustc")).find(|p| p.is_file())?;
    let mut cmd = std::process::Command::new(rustc);
    cmd.arg("--version").current_dir(dir).envs(env.iter().cloned()).env("PATH", &path);
    let out = loom_engine::proc::output_locked(&mut cmd).ok()?;
    let line = String::from_utf8_lossy(&out.stdout).lines().next().unwrap_or("").trim().to_owned();
    (out.status.success() && line.starts_with("rustc ")).then_some(line)
}

/// The `rustc --version` line recorded at the start of a compiled crate's metadata (`.rmeta`).
/// Its place in the header differs between compiler versions, so it is found by its text and
/// read with the length byte before it.
fn rmeta_rustc(path: &Path) -> Option<String> {
    let mut head = [0u8; 256];
    let n = std::fs::File::open(path).ok()?.read(&mut head).ok()?;
    let head = &head[..n];
    if !head.starts_with(b"rust") {
        return None;
    }
    let at = head.windows(6).position(|w| w == b"rustc ")?;
    let printable = head[at..].iter().take_while(|b| (0x20..0x7f).contains(*b)).count();
    let len = at.checked_sub(1).map(|i| head[i] as usize).filter(|l| (6..=printable).contains(l)).unwrap_or(printable);
    std::str::from_utf8(&head[at..at + len]).ok().map(str::to_owned)
}

/// The compilers that built the crates in `target/debug`, each with its number of crates, most
/// first. Reads Cargo's old layout (`deps/`) and its new one (`build/<package>/<hash>/out/`).
pub fn target_rustcs(target: &Path) -> Vec<(String, usize)> {
    let debug = target.join("debug");
    let mut files: Vec<PathBuf> = Vec::new();
    let mut take = |dir: &Path| {
        if let Ok(rd) = std::fs::read_dir(dir) {
            files.extend(rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "rmeta")));
        }
    };
    take(&debug.join("deps"));
    for package in std::fs::read_dir(debug.join("build")).into_iter().flatten().flatten() {
        for unit in std::fs::read_dir(package.path()).into_iter().flatten().flatten() {
            take(&unit.path().join("out"));
        }
    }
    let mut counts: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for f in &files {
        if let Some(v) = rmeta_rustc(f) {
            *counts.entry(v).or_default() += 1;
        }
    }
    let mut out: Vec<(String, usize)> = counts.into_iter().collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    out
}

/// When `target/debug` last changed: the newest change time among its entries (unix seconds).
pub fn built_at(target: &Path) -> Option<i64> {
    let rd = std::fs::read_dir(target.join("debug")).ok()?;
    rd.flatten().filter_map(|e| e.metadata().ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).max()
}

// ---- seeds --------------------------------------------------------------------------------

/// What a seed was made from (`seed.json` beside its `target`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeedInfo {
    /// The thread whose build it is.
    pub from: String,
    /// `rustc --version` of every crate in it.
    pub rustc: String,
    /// When the thread's build last changed (unix seconds).
    pub built_at: i64,
    /// When Loom made the seed.
    pub made: i64,
}

pub fn read_seed(dir: &Path) -> Option<SeedInfo> {
    crate::store::read_json(&dir.join("seed.json")).ok()
}

/// Remove a seed folder (under the seed lock, so no clone reads it while it goes).
fn drop_seed(root: &Path, dir: &Path) {
    let _w = SEED_LOCK.write().unwrap_or_else(|e| e.into_inner());
    let _ = discard(dir, &trash_dir(root), "seed");
}

/// Remove every seed of a deleted project.
pub fn remove_project_seeds(root: &Path, slug: &str) {
    let dir = loom_dir(root).join("seeds").join(slug);
    for repo in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        drop_seed(root, &repo.path());
    }
    let _ = std::fs::remove_dir(&dir);
}

/// Whether `path` is a Rust checkout that has a `target/debug` folder.
fn has_rust_build(path: &Path) -> bool {
    path.join("Cargo.toml").is_file() && is_real_dir(&path.join("target/debug"))
}

/// Make the newest build among `sources` (done threads' worktrees) the repository's seed, when
/// every crate in it comes from `rustc` and it is newer than the seed there is. When no done
/// thread has such a build, the repository's own checkout (`fallback`) may be the source, if no
/// build holds its Cargo locks. A seed that `rustc` cannot use is removed. Returns the thread
/// the new seed came from (`repo` for the checkout).
fn refresh_seed(root: &Path, slug: &str, repo: &str, rustc: &str, sources: &[(String, PathBuf)], fallback: Option<&Path>, now: i64) -> Result<Option<String>, String> {
    let dir = seed_dir(root, slug, repo);
    let mut seed = read_seed(&dir);
    if seed.as_ref().is_some_and(|s| s.rustc != rustc) || (seed.is_none() && dir.exists()) {
        drop_seed(root, &dir);
        seed = None;
    }
    let mut builds: Vec<(i64, &str, PathBuf)> = sources
        .iter()
        .filter(|(_, wt)| wt.join("Cargo.toml").is_file() && is_real_dir(&wt.join("target/debug")))
        .filter_map(|(tid, wt)| Some((built_at(&wt.join("target"))?, tid.as_str(), wt.join("target"))))
        .filter(|(at, _, _)| seed.as_ref().is_none_or(|s| *at > s.built_at))
        .collect();
    builds.sort_by_key(|b| std::cmp::Reverse(b.0));
    let usable = |t: &Path| matches!(target_rustcs(t).as_slice(), [(v, _)] if v == rustc);
    let from_thread = builds.into_iter().find(|(_, _, t)| usable(t)).map(|(at, tid, t)| (at, tid.to_owned(), t));
    // Last resort: the checkout's own build, so the first thread of a fresh project is seeded too.
    let picked = from_thread.or_else(|| {
        let path = fallback.filter(|p| has_rust_build(p))?;
        let target = path.join("target");
        let at = built_at(&target)?;
        (seed.as_ref().is_none_or(|s| at > s.built_at) && usable(&target) && lock_cargo(&target).is_ok()).then(|| (at, "repo".to_owned(), target))
    });
    let Some((at, tid, target)) = picked else { return Ok(None) };
    let staging = staging_dir(root).join(unique(&format!("seed-{slug}-{repo}")));
    let made = (|| -> Result<(), String> {
        std::fs::create_dir_all(staging.join("target")).map_err(|e| format!("could not make {}: {e}", staging.display()))?;
        {
            let _locks = lock_cargo(&target)?;
            clone_tree(&target.join("debug"), &staging.join("target/debug")).map_err(|e| clone_error(&e))?;
        }
        // Seeds are for CARGO_INCREMENTAL=0 builds, so incremental caches only add weight.
        let _ = std::fs::remove_dir_all(staging.join("target/debug/incremental"));
        if target.join("CACHEDIR.TAG").is_file() {
            let _ = std::fs::copy(target.join("CACHEDIR.TAG"), staging.join("target/CACHEDIR.TAG"));
        }
        let info = SeedInfo { from: tid.clone(), rustc: rustc.to_owned(), built_at: at, made: now };
        crate::store::write_json(&staging.join("seed.json"), &info).map_err(|e| format!("{e:#}"))?;
        let _w = SEED_LOCK.write().unwrap_or_else(|e| e.into_inner());
        if dir.exists() {
            let _ = discard(&dir, &trash_dir(root), "seed");
        }
        if let Some(parent) = dir.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        rename_new(&staging, &dir).map_err(|e| format!("could not put the seed in place: {e}"))
    })();
    match made {
        Ok(()) => Ok(Some(tid)),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&staging);
            Err(e)
        }
    }
}

/// What starting a new worktree's build folder did, for its thread's transcript.
#[derive(Clone, Debug, PartialEq)]
pub enum SeedOutcome {
    /// Nothing to do: not a Rust worktree, no seed, reuse off, or a build folder already there.
    Nothing,
    /// `target` is a clone of the seed made from thread `from`.
    Seeded { from: String, secs: f64 },
    /// A seed was there but not used, and why.
    Skipped(String),
}

impl SeedOutcome {
    /// The thread's transcript line, resolving the seed thread's id to its title via `label_of`.
    pub fn sentence_with(&self, label_of: impl FnOnce(&str) -> Option<String>) -> Option<String> {
        match self {
            SeedOutcome::Nothing => None,
            SeedOutcome::Seeded { from, secs } => Some(format!("Reused the build of {}: target starts as an APFS clone of it ({:.1} s).", label_of(from).map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()).unwrap_or_else(|| "a recent thread".into()), secs.max(0.1))),
            SeedOutcome::Skipped(why) => Some(format!("Did not reuse a recent build: {why}.")),
        }
    }
}

/// Start `<worktree>/target` from the repository's seed with one `clonefile(2)` and one rename,
/// when the worktree is a Rust one without a build folder and its `rustc` built the seed.
pub fn seed_worktree(root: &Path, slug: &str, repo: &str, worktree: &Path, env: &[(String, String)]) -> SeedOutcome {
    let target = worktree.join("target");
    if !worktree.join("Cargo.toml").is_file() || std::fs::symlink_metadata(&target).is_ok() {
        return SeedOutcome::Nothing;
    }
    let dir = seed_dir(root, slug, repo);
    let Some(info) = read_seed(&dir) else { return SeedOutcome::Nothing };
    let started = Instant::now();
    match current_rustc(worktree, env) {
        Some(r) if r == info.rustc => {}
        Some(r) => return SeedOutcome::Skipped(format!("it was built with {}, and this worktree uses {r}", info.rustc)),
        None => return SeedOutcome::Skipped("rustc was not found on the PATH threads get".into()),
    }
    let staging = staging_dir(root).join(unique("worktree"));
    let _ = std::fs::create_dir_all(staging_dir(root));
    {
        let _r = SEED_LOCK.read().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = clone_tree(&dir.join("target"), &staging) {
            return SeedOutcome::Skipped(clone_error(&e));
        }
    }
    match rename_new(&staging, &target) {
        Ok(()) => SeedOutcome::Seeded { from: info.from, secs: started.elapsed().as_secs_f64() },
        Err(e) => {
            let _ = std::fs::remove_dir_all(&staging);
            SeedOutcome::Skipped(format!("the clone could not be moved into the worktree ({e})"))
        }
    }
}

// ---- the sweep ----------------------------------------------------------------------------

/// A thread that is merged or marked done, as the hub saw it when the sweep started. Only
/// threads with a Loom-made worktree and no turn in flight are listed.
#[derive(Clone, Debug)]
pub struct DoneThread {
    pub tid: String,
    pub worktree: PathBuf,
    /// Done for long enough: its build output goes in this sweep.
    pub due: bool,
}

/// One repository of a project and its done threads.
#[derive(Clone, Debug)]
pub struct RepoPlan {
    pub slug: String,
    pub repo: String,
    /// The repository's own checkout (where `rustc` is asked for its version).
    pub path: PathBuf,
    /// The project's environment, as threads get it.
    pub env: Vec<(String, String)>,
    pub done: Vec<DoneThread>,
}

/// A research thread's private `work/` folder whose nested git clones may hold large ignored
/// build folders (`target/`, `node_modules/`, etc.).
#[derive(Clone, Debug)]
pub struct ResearchWork {
    pub slug: String,
    pub tid: String,
    pub work_dir: PathBuf,
    pub due: bool,
}

/// Everything one sweep of one worktree folder needs, gathered on the hub thread.
#[derive(Clone, Debug)]
pub struct SweepPlan {
    /// The worktree folder (seeds, staging and trash live in its `.loom`).
    pub root: PathBuf,
    /// Loom Settings > Workflow > Reuse recent builds.
    pub reuse: bool,
    /// Every repository of every loaded project whose worktrees go in `root`.
    pub repos: Vec<RepoPlan>,
    /// Resolved or stale idle research thread `work/` folders to sweep for cloned build outputs.
    pub research: Vec<ResearchWork>,
    pub now: i64,
}

/// What a sweep did.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SweepReport {
    /// `(slug, tid, folders)`: build output removed.
    pub removed: Vec<(String, String, Vec<String>)>,
    /// `(slug, tid, why)`: a build folder that stayed although it was due.
    pub kept: Vec<(String, String, String)>,
    /// How many bytes the volume gained over the sweep (0 when it did not grow, for example
    /// while other builds write). Not `du`: a clone's shared blocks free nothing.
    pub freed: u64,
    /// `(slug, repo, tid)`: seeds made from a thread's build.
    pub seeded: Vec<(String, String, String)>,
    /// `(slug, repo, why)`: seeds removed, or seeds that could not be made.
    pub seed_notes: Vec<(String, String, String)>,
}

impl SweepReport {
    /// Anything worth a line in the log.
    pub fn is_empty(&self) -> bool {
        self.removed.is_empty() && self.kept.is_empty() && self.seeded.is_empty() && self.seed_notes.is_empty()
    }

    /// Add another worktree folder's sweep to this one.
    pub fn absorb(&mut self, other: SweepReport) {
        self.removed.extend(other.removed);
        self.kept.extend(other.kept);
        self.freed = self.freed.saturating_add(other.freed);
        self.seeded.extend(other.seeded);
        self.seed_notes.extend(other.seed_notes);
    }
}

fn sweep_build_dir(
    root: &Path,
    dir: &Path,
    name: &str,
    tid: &str,
    refuse: Option<String>,
    procs: Option<&crate::procs::ProcessTable>,
) -> Result<(), String> {
    let why = refuse.or_else(|| match procs {
        None => Some("the running programs could not be listed".into()),
        Some(table) => crate::procs::describe_holders(name, &table.holders_of(dir)),
    });
    if let Some(why) = why {
        return Err(why);
    }
    let locks = lock_cargo(dir)?;
    let res = discard(dir, &trash_dir(root), &format!("{tid}-{name}")).map_err(|e| format!("could not remove {name}: {e}"));
    drop(locks);
    res
}

/// Refresh or remove seeds, then remove the build output of every due thread.
pub fn sweep(plan: &SweepPlan) -> SweepReport {
    let root = &plan.root;
    let mut report = SweepReport::default();
    if !root.is_dir() {
        return report;
    }
    let before = free_bytes(root);
    empty_trash(root);
    seeds(plan, &mut report);
    let procs = crate::procs::ProcessTable::capture();
    for repo in &plan.repos {
        for t in repo.done.iter().filter(|t| t.due) {
            let mut removed = Vec::new();
            for name in present(&t.worktree) {
                match sweep_build_dir(root, &t.worktree.join(name), name, &t.tid, refusal(&t.worktree, name), procs.as_ref()) {
                    Ok(()) => removed.push(name.to_owned()),
                    Err(why) => report.kept.push((repo.slug.clone(), t.tid.clone(), why)),
                }
            }
            if !removed.is_empty() {
                report.removed.push((repo.slug.clone(), t.tid.clone(), removed));
            }
        }
    }
    for rw in plan.research.iter().filter(|r| r.due && r.work_dir.is_dir()) {
        let mut removed = Vec::new();
        let Ok(entries) = std::fs::read_dir(&rw.work_dir) else { continue };
        for entry in entries.flatten() {
            let sub = entry.path();
            if !is_real_dir(&sub) || !sub.join(".git").exists() {
                continue;
            }
            for name in present(&sub) {
                let refuse = refusal_in_research_clone(&sub, &rw.work_dir, name);
                match sweep_build_dir(root, &sub.join(name), name, &rw.tid, refuse, procs.as_ref()) {
                    Ok(()) => removed.push(format!("{}/{name}", entry.file_name().to_string_lossy())),
                    Err(why) => report.kept.push((rw.slug.clone(), rw.tid.clone(), why)),
                }
            }
        }
        if !removed.is_empty() {
            report.removed.push((rw.slug.clone(), rw.tid.clone(), removed));
        }
    }
    if let (Some(b), Some(a)) = (before, free_bytes(root)) {
        report.freed = a.saturating_sub(b);
    }
    report
}

/// The seed half of a sweep: with reuse on, refresh each repository's seed from its newest
/// usable build and remove seeds of repositories Loom no longer has; with reuse off, remove all.
fn seeds(plan: &SweepPlan, report: &mut SweepReport) {
    let root = &plan.root;
    let all = loom_dir(root).join("seeds");
    let known: std::collections::HashSet<(String, String)> = if plan.reuse { plan.repos.iter().map(|r| (r.slug.clone(), r.repo.clone())).collect() } else { Default::default() };
    for project in std::fs::read_dir(&all).into_iter().flatten().flatten() {
        for repo in std::fs::read_dir(project.path()).into_iter().flatten().flatten() {
            let key = (project.file_name().to_string_lossy().into_owned(), repo.file_name().to_string_lossy().into_owned());
            if !known.contains(&key) {
                drop_seed(root, &repo.path());
                report.seed_notes.push((key.0, key.1, if plan.reuse { "removed: the repository is gone".into() } else { "removed: Reuse recent builds is off".into() }));
            }
        }
        let _ = std::fs::remove_dir(project.path());
    }
    if !plan.reuse {
        return;
    }
    for repo in &plan.repos {
        let dir = seed_dir(root, &repo.slug, &repo.repo);
        let sources: Vec<(String, PathBuf)> = repo.done.iter().filter(|t| t.worktree.join("Cargo.toml").is_file()).map(|t| (t.tid.clone(), t.worktree.clone())).collect();
        let fallback = Some(repo.path.as_path()).filter(|p| has_rust_build(p));
        if sources.is_empty() && !dir.exists() && fallback.is_none() {
            continue;
        }
        let Some(rustc) = current_rustc(&repo.path, &repo.env) else { continue };
        match refresh_seed(root, &repo.slug, &repo.repo, &rustc, &sources, fallback, plan.now) {
            Ok(Some(tid)) => report.seeded.push((repo.slug.clone(), repo.repo.clone(), tid)),
            Ok(None) => {}
            Err(why) => report.seed_notes.push((repo.slug.clone(), repo.repo.clone(), why)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::tests::init_repo;
    use crate::store::temp_home;
    use std::fs;

    fn git(dir: &Path, args: &[&str]) {
        let out = loom_engine::proc::output_locked(std::process::Command::new(loom_engine::resolve::git_program()).arg("-C").arg(dir).args(args).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1")).unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// A repository that ignores `target/`, with a Cargo.toml, and one linked worktree of it.
    fn rust_repo(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let home = temp_home(tag);
        let repo = home.join("repo");
        init_repo(&repo);
        fs::write(repo.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        fs::write(repo.join(".gitignore"), "/target\nnode_modules/\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "-m", "rust"]);
        let wt = home.join("worktrees/demo/repo/t-0001-a");
        let base = crate::git::resolve_oid(&repo, "main").unwrap();
        crate::git::ensure_worktree(&repo, "loom/demo/t-0001-a", &wt, &base).unwrap();
        (home, repo, wt)
    }

    /// A compiled crate's metadata header as `rustc` writes it (format 11, as 1.100 does).
    fn rmeta(version: &str) -> Vec<u8> {
        let mut b = b"rust\0\0\0\x0b".to_vec();
        b.extend_from_slice(&[0x93, 0x7a, 1, 0, 0, 0, 0, 0, 0x54, 0x7c, 1, 0, 0, 0, 0, 0]);
        b.extend_from_slice(&[0xab; 16]);
        b.push(version.len() as u8);
        b.extend_from_slice(version.as_bytes());
        b.extend_from_slice(&[0xc1, 0x02, 0xb7, 0x0f]);
        b
    }

    /// A Cargo 1.100 style build: one crate under `build/<package>/<hash>/out`, the lock files.
    fn fake_build(target: &Path, version: &str) {
        let out = target.join("debug/build/serde/0123456789abcdef/out");
        fs::create_dir_all(&out).unwrap();
        fs::write(out.join("libserde-0123456789abcdef.rmeta"), rmeta(version)).unwrap();
        fs::write(out.join("libserde-0123456789abcdef.rlib"), vec![7u8; 4096]).unwrap();
        for lock in [".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"] {
            fs::write(target.join("debug").join(lock), "").unwrap();
        }
        fs::write(target.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172789f06886806bc55\n").unwrap();
    }

    #[test]
    fn a_build_folder_needs_its_marker_and_a_real_folder() {
        let home = temp_home("builds-present");
        let wt = home.join("wt");
        fs::create_dir_all(wt.join("target/debug")).unwrap();
        fs::create_dir_all(wt.join("node_modules/x")).unwrap();
        assert!(present(&wt).is_empty(), "no marker files, nothing counts");
        fs::write(wt.join("Cargo.toml"), "").unwrap();
        fs::write(wt.join("package.json"), "{}").unwrap();
        assert_eq!(present(&wt), vec!["target", "node_modules"]);
        // A symlinked build folder is never followed.
        fs::remove_dir_all(wt.join("target")).unwrap();
        fs::create_dir_all(home.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(home.join("elsewhere"), wt.join("target")).unwrap();
        assert_eq!(present(&wt), vec!["node_modules"]);
    }

    #[test]
    fn only_ignored_untracked_folders_in_linked_worktrees_may_go() {
        let (_home, repo, wt) = rust_repo("builds-refusal");
        fs::create_dir_all(wt.join("target/debug")).unwrap();
        assert_eq!(refusal(&wt, "target"), None);
        // The main checkout: its .git is a folder.
        fs::create_dir_all(repo.join("target/debug")).unwrap();
        assert!(refusal(&repo, "target").unwrap().contains("not a linked git worktree"));
        // Not ignored.
        fs::create_dir_all(wt.join(".build")).unwrap();
        assert!(refusal(&wt, ".build").unwrap().contains("does not ignore"));
        // Ignored, but a file in it is tracked.
        fs::create_dir_all(wt.join("node_modules/pkg")).unwrap();
        fs::write(wt.join("node_modules/pkg/index.js"), "x").unwrap();
        git(&wt, &["add", "-f", "node_modules/pkg/index.js"]);
        assert!(refusal(&wt, "node_modules").unwrap().contains("tracked"));
    }

    #[test]
    fn a_build_holding_cargo_locks_is_left_alone() {
        use std::os::unix::io::AsRawFd;
        let home = temp_home("builds-locks");
        let target = home.join("target");
        fake_build(&target, "rustc 1.0.0 (abc 2020-01-01)");
        fs::create_dir_all(target.join("aarch64-apple-darwin/debug")).unwrap();
        fs::write(target.join("aarch64-apple-darwin/debug/.cargo-lock"), "").unwrap();
        assert_eq!(cargo_lock_files(&target).len(), 4);
        let held = lock_cargo(&target).expect("nobody builds");
        assert_eq!(held.len(), 4);
        drop(held);
        // A build holds the triple's lock: the folder is busy.
        let f = fs::File::open(target.join("aarch64-apple-darwin/debug/.cargo-lock")).unwrap();
        // SAFETY: flock takes a file descriptor that `f` keeps open.
        assert_eq!(unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) }, 0);
        let _guard = CargoLock(f);
        let err = lock_cargo(&target).unwrap_err();
        assert!(err.contains("a build is running") && err.contains(".cargo-lock"), "{err}");
    }

    #[test]
    fn a_running_program_is_found_by_its_folder() {
        let exes = vec![PathBuf::from("/w/t-0001/target/Loom Dev.app/Contents/MacOS/loom-dev"), PathBuf::from("/usr/bin/git")];
        assert!(runs_from(&exes, Path::new("/w/t-0001/target")).is_some());
        assert!(runs_from(&exes, Path::new("/w/t-0001/targets")).is_none(), "a path prefix is not a folder");
        assert!(runs_from(&exes, Path::new("/w/t-0002/target")).is_none());
        // This test's own process shows up when the list can be read.
        if let Some(all) = running_executables() {
            let me = std::env::current_exe().unwrap().canonicalize().unwrap();
            assert!(all.contains(&me), "{me:?} not among {} programs", all.len());
        }
    }

    #[test]
    fn the_compiler_is_read_from_both_metadata_layouts() {
        let home = temp_home("builds-rmeta");
        let new = home.join("new");
        fake_build(&new, "rustc 1.100.1 (20ddd0171 2026-11-25) (Homebrew)");
        assert_eq!(target_rustcs(&new), vec![("rustc 1.100.1 (20ddd0171 2026-11-25) (Homebrew)".to_owned(), 1)]);
        // The old layout and the older header (format 10: the version comes right after 8 bytes).
        let old = home.join("old");
        fs::create_dir_all(old.join("debug/deps")).unwrap();
        let v = "rustc 1.99.1 (58cf8f9c3 2026-10-13)";
        let mut b = b"rust\0\0\0\x0a[1\0\0\0\0\0\0".to_vec();
        b.push(v.len() as u8);
        b.extend_from_slice(v.as_bytes());
        b.extend_from_slice(&[0xc1, 0x02, 0x80]);
        fs::write(old.join("debug/deps/libcpufeatures-9b72.rmeta"), &b).unwrap();
        fs::write(old.join("debug/deps/libother-1.rmeta"), &b).unwrap();
        fs::write(old.join("debug/deps/not-metadata.rmeta"), b"garbage").unwrap();
        assert_eq!(target_rustcs(&old), vec![(v.to_owned(), 2)]);
        assert!(target_rustcs(&home.join("missing")).is_empty());
    }

    #[test]
    fn the_sweep_removes_due_build_output_and_keeps_everything_else() {
        let (home, repo, wt) = rust_repo("builds-sweep");
        let root = home.join("worktrees");
        fake_build(&wt.join("target"), "rustc 1.0.0 (abc 2020-01-01)");
        fs::write(wt.join("package.json"), "{}").unwrap();
        fs::create_dir_all(wt.join("node_modules/left-pad")).unwrap();
        fs::write(wt.join("notes.txt"), "untracked work\n").unwrap();
        // A second done thread that is not due yet.
        let wt2 = root.join("demo/repo/t-0002-b");
        crate::git::ensure_worktree(&repo, "loom/demo/t-0002-b", &wt2, &crate::git::resolve_oid(&repo, "main").unwrap()).unwrap();
        fake_build(&wt2.join("target"), "rustc 1.0.0 (abc 2020-01-01)");
        let plan = SweepPlan {
            root: root.clone(),
            reuse: false,
            repos: vec![RepoPlan { slug: "demo".into(), repo: "repo".into(), path: repo.clone(), env: vec![], done: vec![DoneThread { tid: "t-0001".into(), worktree: wt.clone(), due: true }, DoneThread { tid: "t-0002".into(), worktree: wt2.clone(), due: false }] }],
            research: vec![],
            now: 0,
        };
        let report = sweep(&plan);
        assert_eq!(report.removed, vec![("demo".to_owned(), "t-0001".to_owned(), vec!["target".to_owned(), "node_modules".to_owned()])], "{report:?}");
        assert!(report.kept.is_empty(), "{report:?}");
        assert!(!wt.join("target").exists() && !wt.join("node_modules").exists());
        for kept in ["Cargo.toml", ".gitignore", "README.md", "notes.txt", ".git"] {
            assert!(wt.join(kept).exists(), "{kept} stays");
        }
        assert!(wt2.join("target/debug/build").exists(), "a thread that is not due keeps its build");
        assert_eq!(fs::read_dir(trash_dir(&root)).unwrap().count(), 0, "the trash is emptied");
        // A second sweep has nothing left to do.
        assert!(sweep(&plan).removed.is_empty());
    }

    #[test]
    fn a_busy_build_folder_stays_with_its_reason() {
        use std::os::unix::io::AsRawFd;
        let (home, repo, wt) = rust_repo("builds-busy");
        fake_build(&wt.join("target"), "rustc 1.0.0 (abc 2020-01-01)");
        let lock = fs::File::open(wt.join("target/debug/.cargo-build-lock")).unwrap();
        // SAFETY: `lock` owns a valid open descriptor for the whole call.
        let locked = unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) };
        assert_eq!(locked, 0);
        let lock = CargoLock(lock);
        let plan = SweepPlan { root: home.join("worktrees"), reuse: false, repos: vec![RepoPlan { slug: "demo".into(), repo: "repo".into(), path: repo, env: vec![], done: vec![DoneThread { tid: "t-0001".into(), worktree: wt.clone(), due: true }] }], research: vec![], now: 0 };
        let report = sweep(&plan);
        assert!(report.removed.is_empty());
        assert!(report.kept[0].2.contains("a build is running"), "{report:?}");
        assert!(wt.join("target/debug/build").exists());
        drop(lock);
        assert_eq!(sweep(&plan).removed.len(), 1, "removed once the build is over");
    }

    /// The seed round trip on APFS: a done thread's build becomes the seed, a new worktree starts
    /// from a clone of it, and a different compiler is refused.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_done_build_seeds_a_new_worktree_made_by_the_same_rustc() {
        let (home, repo, wt) = rust_repo("builds-seed");
        let root = home.join("worktrees");
        let Some(rustc) = current_rustc(&repo, &[]) else {
            eprintln!("no rustc on PATH; skipping the seed round trip");
            return;
        };
        fake_build(&wt.join("target"), &rustc);
        let done = vec![DoneThread { tid: "t-0001".into(), worktree: wt.clone(), due: false }];
        let mut plan = SweepPlan { root: root.clone(), reuse: true, repos: vec![RepoPlan { slug: "demo".into(), repo: "repo".into(), path: repo.clone(), env: vec![], done }], research: vec![], now: 42 };
        let report = sweep(&plan);
        assert_eq!(report.seeded, vec![("demo".to_owned(), "repo".to_owned(), "t-0001".to_owned())], "{report:?}");
        let seed = seed_dir(&root, "demo", "repo");
        let info = read_seed(&seed).unwrap();
        assert_eq!((info.from.as_str(), info.rustc.as_str(), info.made), ("t-0001", rustc.as_str(), 42));
        assert!(seed.join("target/debug/build/serde/0123456789abcdef/out/libserde-0123456789abcdef.rlib").is_file());
        // The same build does not make a new seed again.
        assert!(sweep(&plan).seeded.is_empty());
        // The seed is a clone, so the thread's build can still go when it is due.
        plan.repos[0].done[0].due = true;
        assert_eq!(sweep(&plan).removed.len(), 1);
        assert!(seed.join("target/debug/build/serde/0123456789abcdef/out/libserde-0123456789abcdef.rlib").is_file(), "the seed outlives its source");

        // A new worktree starts from the seed.
        let wt3 = root.join("demo/repo/t-0003-c");
        crate::git::ensure_worktree(&repo, "loom/demo/t-0003-c", &wt3, &crate::git::resolve_oid(&repo, "main").unwrap()).unwrap();
        let out = seed_worktree(&root, "demo", "repo", &wt3, &[]);
        let SeedOutcome::Seeded { from, secs } = out else {
            panic!("expected a seeded build folder, got {out:?}");
        };
        assert!(from == "t-0001" && secs < 30.0);
        assert_eq!(fs::read(wt3.join("target/debug/build/serde/0123456789abcdef/out/libserde-0123456789abcdef.rlib")).unwrap(), vec![7u8; 4096]);
        assert!(!wt3.join("seed.json").exists() && !wt3.join("target/seed.json").exists());
        assert_eq!(refusal(&wt3, "target"), None, "a seeded build folder is ignored like any other");
        // A second call changes nothing: the folder is there.
        assert_eq!(seed_worktree(&root, "demo", "repo", &wt3, &[]), SeedOutcome::Nothing);

        // A seed made by another compiler is not used, and the sweep removes it.
        let mut stale = info.clone();
        stale.rustc = "rustc 0.1.0 (old 2015-05-15)".into();
        crate::store::write_json(&seed.join("seed.json"), &stale).unwrap();
        let wt4 = root.join("demo/repo/t-0004-d");
        crate::git::ensure_worktree(&repo, "loom/demo/t-0004-d", &wt4, &crate::git::resolve_oid(&repo, "main").unwrap()).unwrap();
        let out4 = seed_worktree(&root, "demo", "repo", &wt4, &[]);
        let SeedOutcome::Skipped(why) = out4 else {
            panic!("expected a refusal, got {out4:?}");
        };
        assert!(why.contains("rustc 0.1.0") && why.contains(&rustc), "{why}");
        assert!(!wt4.join("target").exists());
        plan.repos[0].done.clear();
        sweep(&plan);
        assert!(!seed.exists(), "a seed no thread can use is removed");

        // Reuse off removes every seed.
        fs::create_dir_all(seed.join("target")).unwrap();
        crate::store::write_json(&seed.join("seed.json"), &info).unwrap();
        plan.reuse = false;
        let report = sweep(&plan);
        assert!(!seed.exists() && report.seed_notes.iter().any(|n| n.2.contains("off")), "{report:?}");
    }

    #[test]
    fn a_seed_is_not_made_from_a_mixed_or_foreign_build() {
        let (home, _repo, wt) = rust_repo("builds-mixed");
        let root = home.join("worktrees");
        let rustc = "rustc 1.100.1 (20ddd0171 2026-11-25) (Homebrew)";
        fake_build(&wt.join("target"), rustc);
        // A second compiler wrote into the same folder (as env.sh's private toolchain did).
        let other = wt.join("target/debug/deps");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("libserde-99.rmeta"), rmeta("rustc 1.99.1 (58cf8f9c3 2026-10-13)")).unwrap();
        let sources = vec![("t-0001".to_owned(), wt.clone())];
        assert_eq!(refresh_seed(&root, "demo", "repo", rustc, &sources, None, 0), Ok(None));
        assert_eq!(refresh_seed(&root, "demo", "repo", "rustc 9.9.9 (x 2030-01-01)", &sources, None, 0), Ok(None));
        assert!(!seed_dir(&root, "demo", "repo").exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn checkout_build_seeds_when_no_done_thread_has_one_and_skips_when_locked() {
        use std::os::unix::io::AsRawFd;
        let (home, repo, wt) = rust_repo("builds-fallback");
        let root = home.join("worktrees");
        let Some(rustc) = current_rustc(&repo, &[]) else {
            return;
        };
        fs::write(repo.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        fake_build(&repo.join("target"), &rustc);
        let plan = SweepPlan { root: root.clone(), reuse: true, repos: vec![RepoPlan { slug: "demo".into(), repo: "repo".into(), path: repo.clone(), env: vec![], done: vec![] }], research: vec![], now: 10 };

        // Locked checkout is skipped cleanly.
        let lock = fs::File::open(repo.join("target/debug/.cargo-lock")).unwrap();
        // SAFETY: `lock` owns a valid open descriptor for the whole call.
        let locked = unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) };
        assert_eq!(locked, 0);
        let lock = CargoLock(lock);
        assert!(sweep(&plan).seeded.is_empty());
        drop(lock);

        // Unlocked checkout seeds when no done thread has a build.
        let report = sweep(&plan);
        assert_eq!(report.seeded, vec![("demo".to_owned(), "repo".to_owned(), "repo".to_owned())], "{report:?}");
        assert_eq!(read_seed(&seed_dir(&root, "demo", "repo")).unwrap().from, "repo");

        // A newer done thread replaces the checkout seed.
        fake_build(&wt.join("target"), &rustc);
        let newer = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        fs::File::options().write(true).open(wt.join("target/debug/.cargo-lock")).unwrap().set_modified(newer).unwrap();
        let done = vec![DoneThread { tid: "t-0001".into(), worktree: wt, due: false }];
        let plan2 = SweepPlan { root: root.clone(), reuse: true, repos: vec![RepoPlan { slug: "demo".into(), repo: "repo".into(), path: repo, env: vec![], done }], research: vec![], now: 20 };
        let r2 = sweep(&plan2);
        assert_eq!(r2.seeded, vec![("demo".to_owned(), "repo".to_owned(), "t-0001".to_owned())]);
    }

    #[test]
    fn sweep_removes_ignored_build_output_inside_research_thread_clones() {
        let home = temp_home("builds-research-clone");
        let root = home.join("worktrees");
        fs::create_dir_all(&root).unwrap();
        let work_dir = home.join("projects/demo/threads/t-0092/work");
        let clone = work_dir.join("loom");
        init_repo(&clone);
        fs::write(clone.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        fs::write(clone.join(".gitignore"), "/target\n").unwrap();
        git(&clone, &["add", "-A"]);
        git(&clone, &["commit", "-q", "-m", "init"]);
        fake_build(&clone.join("target"), "rustc 1.0.0 (abc 2020-01-01)");
        let plan = SweepPlan {
            root: root.clone(),
            reuse: false,
            repos: vec![],
            research: vec![ResearchWork { slug: "demo".into(), tid: "t-0092".into(), work_dir: work_dir.clone(), due: true }],
            now: 0,
        };
        let report = sweep(&plan);
        assert_eq!(report.removed, vec![("demo".to_owned(), "t-0092".to_owned(), vec!["loom/target".to_owned()])], "{report:?}");
        assert!(!clone.join("target").exists());
        assert!(clone.join("Cargo.toml").is_file(), "tracked files stay intact");
    }
}
