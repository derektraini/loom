//! Git helpers. Loom never resets or deletes a branch. Remote fetches are bounded (see
//! [`FETCH_TIMEOUT`] and [`fetch_base`]) and move only remote-tracking refs unless the user
//! explicitly syncs a clean local base ([`sync_base`]). Pushes happen only in `crate::pr` when a
//! project turned pull requests on and the user pressed the button.
//! Worktree creation disables hooks, pins the base to a commit OID once, is serialized, and is
//! idempotent ([`ensure_worktree`]; its only prune drops records of folders that no longer exist).

use crate::model::GitFacts;
use anyhow::{Context, Result, bail};
use std::fmt;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a remote fetch may take before its process group is killed and it counts as offline.
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(20);

/// One worktree mutation at a time across the app (git's own locking is per-repo and noisy).
static WORKTREE_LOCK: Mutex<()> = Mutex::new(());

pub struct Out {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

/// A git command in `dir`, without hooks, prompts or optional locks.
pub(crate) fn git_cmd(dir: &Path, args: &[impl AsRef<std::ffi::OsStr>]) -> Command {
    let mut cmd = Command::new(loom_engine::resolve::git_program());
    cmd.arg("-C")
        .arg(dir)
        .args(["-c", "core.hooksPath=/dev/null", "-c", "advice.detachedHead=false"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0");
    cmd
}

/// Like [`git_cmd`], with the login-shell `PATH` so credential helpers (such as `gh`) are found even when
/// Loom was launched from Finder. Always non-interactive so editors and SSH prompts never hang.
pub(crate) fn git_remote_cmd(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = git_cmd(dir, args);
    cmd.env("PATH", loom_engine::resolve::child_path_env())
        .env("GIT_EDITOR", "true")
        .env("GIT_SEQUENCE_EDITOR", "true")
        .env("GIT_MERGE_AUTOEDIT", "no");
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    cmd
}

pub fn git(dir: &Path, args: &[&str]) -> Result<Out> {
    // Spawns are serialized app-wide: see `loom_engine::proc::spawn_locked`.
    let out = loom_engine::proc::output_locked(&mut git_cmd(dir, args))
        .with_context(|| format!("run git {}", args.join(" ")))?;
    Ok(Out { ok: out.status.success(), stdout: String::from_utf8_lossy(&out.stdout).into_owned(), stderr: String::from_utf8_lossy(&out.stderr).into_owned() })
}

pub(crate) fn git_ok(dir: &Path, args: &[&str]) -> Result<String> {
    let o = git(dir, args)?;
    if !o.ok {
        bail!("git {}: {}", args.join(" "), o.stderr.trim());
    }
    Ok(o.stdout.trim().to_owned())
}

/// Configured git commit identity (`user.name` and `user.email`) resolved from git config.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitIdentity {
    pub name: Option<String>,
    pub email: Option<String>,
}

/// Read effective `user.name` and `user.email` for `dir` (local > global > system).
pub fn configured_identity(dir: &Path) -> GitIdentity {
    configured_identity_with_env(dir, &[])
}

/// Like [`configured_identity`], applying `extra_env` (ignoring `GIT_CONFIG_GLOBAL=/dev/null`).
pub fn configured_identity_with_env(dir: &Path, extra_env: &[(String, String)]) -> GitIdentity {
    // A project `PATH` can choose another git, but never one inside the checkout: a pull request's author may have put it there.
    let outside = |p: &PathBuf| p.is_absolute() && !p.starts_with(dir);
    let path = extra_env.iter().rfind(|(k, _)| k == "PATH").map(|(_, v)| std::env::join_paths(std::env::split_paths(v).filter(outside).chain(["/usr/bin".into()])).unwrap_or_default());
    let mut cmd = Command::new(if path.is_some() { "git".into() } else { loom_engine::resolve::git_program() });
    cmd.current_dir(dir)
        .args(["-c", "core.hooksPath=/dev/null", "-c", "advice.detachedHead=false", "config", "--get-regexp", "-z", r"^user\.(name|email)$"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0");
    for (k, v) in extra_env.iter().filter(|(k, v)| !(k == "GIT_CONFIG_GLOBAL" && v.trim() == "/dev/null")) {
        cmd.env(k, v);
    }
    cmd.env("PATH", path.unwrap_or_else(|| loom_engine::resolve::child_path_env().into()));
    let Ok(out) = loom_engine::proc::output_locked(&mut cmd) else {
        return GitIdentity::default();
    };
    let mut id = GitIdentity::default();
    for rec in out.stdout.split(|&b| b == 0) {
        let Ok(entry) = std::str::from_utf8(rec) else { continue };
        let Some((key, val)) = entry.split_once('\n') else { continue };
        let v = val.trim();
        let slot = match key {
            "user.name" => &mut id.name,
            "user.email" => &mut id.email,
            _ => continue,
        };
        *slot = (!v.is_empty()).then(|| v.to_owned());
    }
    id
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

/// Resolve `HEAD^{commit}` directly from `.git` metadata without spawning `git`, falling back
/// to [`resolve_oid`] on any non-standard layout (reftable, annotated tags, alternates, unborn
/// or corrupt refs). Reads fresh from disk on every call.
pub fn resolve_head_oid(dir: &Path) -> Result<String> {
    let mut out = resolve_heads(&[dir]);
    out.pop().unwrap_or_else(|| resolve_oid(dir, "HEAD"))
}

/// Batch version of [`resolve_head_oid`]: shares each repository's `packed-refs` and pack `.idx`
/// slices only across this single call (no cross-call caching) and resolves in parallel.
pub fn resolve_heads(dirs: &[&Path]) -> Vec<Result<String>> {
    if dirs.is_empty() {
        return Vec::new();
    }
    #[cfg(not(unix))]
    {
        return dirs.iter().map(|d| resolve_oid(d, "HEAD")).collect();
    }
    #[cfg(unix)]
    {
        head_fast::resolve_batch(dirs)
    }
}

/// Per-operation handle for resolving multiple worktrees' `HEAD^{commit}` in an existing worker
/// pool without spawning nested threads. Drop after the operation; never cached across calls.
pub(crate) struct HeadResolver {
    #[cfg(unix)]
    inner: head_fast::Resolver,
}

impl HeadResolver {
    pub(crate) fn new() -> Self {
        Self {
            #[cfg(unix)]
            inner: head_fast::Resolver::new(),
        }
    }

    pub(crate) fn resolve(&self, dir: &Path) -> Result<String> {
        #[cfg(unix)]
        {
            self.inner.resolve(dir)
        }
        #[cfg(not(unix))]
        {
            resolve_oid(dir, "HEAD")
        }
    }
}

#[cfg(unix)]
mod head_fast {
    use super::resolve_oid;
    use anyhow::Result;
    use std::collections::HashMap;
    use std::fs::{self, File};
    use std::io::Read;
    use std::os::unix::fs::FileExt;
    use std::path::{Component, Path, PathBuf};
    use std::sync::{Arc, OnceLock, RwLock};

    struct WorktreeMeta {
        gitdir: PathBuf,
        commondir: PathBuf,
        head: String,
    }

    fn read_small_trimmed(path: &Path) -> std::io::Result<String> {
        let mut f = File::open(path)?;
        let mut buf = [0u8; 512];
        let n = f.read(&mut buf)?;
        if n == buf.len() {
            return fs::read_to_string(path).map(|s| s.trim().to_owned());
        }
        std::str::from_utf8(&buf[..n])
            .map(|s| s.trim().to_owned())
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }

    /// Git writes commits at the front of each `.pack` file; lazily buffering the leading slice
    /// on the first hit lets commit-type & OFS_DELTA chain checks run in memory with zero `pread`.
    const PACK_HEAD_BUF: usize = 320 * 1024;

    struct PackIdx {
        data: Vec<u8>,
        count: usize,
        pack: File,
        head: OnceLock<Vec<u8>>,
    }

    impl PackIdx {
        fn load(idx_path: &Path) -> Option<Self> {
            let data = fs::read(idx_path).ok()?;
            if data.len() < 1032 + 40 || &data[..8] != b"\xfftOc\x00\x00\x00\x02" {
                return None;
            }
            let count = u32::from_be_bytes(data[1028..1032].try_into().ok()?) as usize;
            let min_len = 1032usize.checked_add(count.checked_mul(28)?)?.checked_add(40)?;
            if data.len() < min_len {
                return None;
            }
            let pack = File::open(idx_path.with_extension("pack")).ok()?;
            Some(PackIdx { data, count, pack, head: OnceLock::new() })
        }

        fn read_header(&self, offset: u64, buf: &mut [u8; 64]) -> Option<usize> {
            let head = self.head.get_or_init(|| {
                let mut h = vec![0u8; PACK_HEAD_BUF];
                let n = self.pack.read_at(&mut h, 0).unwrap_or(0);
                h.truncate(n);
                h
            });
            if let Ok(off) = usize::try_from(offset)
                && off < head.len()
            {
                let avail = (head.len() - off).min(buf.len());
                if avail >= 32 || off + avail == head.len() {
                    buf[..avail].copy_from_slice(&head[off..off + avail]);
                    return Some(avail);
                }
            }
            self.pack.read_at(buf, offset).ok()
        }

        fn lookup(&self, oid: &[u8; 20]) -> Option<u64> {
            let b0 = oid[0] as usize;
            let lo = if b0 == 0 {
                0
            } else {
                let off = 8 + (b0 - 1) * 4;
                u32::from_be_bytes(self.data[off..off + 4].try_into().ok()?) as usize
            };
            let hi_off = 8 + b0 * 4;
            let hi = u32::from_be_bytes(self.data[hi_off..hi_off + 4].try_into().ok()?) as usize;
            if lo >= hi || hi > self.count {
                return None;
            }
            // Binary search directly over the sorted 20-byte SHA table in the raw .idx buffer.
            let (mut l, mut r) = (lo, hi);
            while l < r {
                let mid = l + (r - l) / 2;
                let sha_off = 1032 + mid * 20;
                match self.data[sha_off..sha_off + 20].cmp(oid) {
                    std::cmp::Ordering::Less => l = mid + 1,
                    std::cmp::Ordering::Greater => r = mid,
                    std::cmp::Ordering::Equal => {
                        let o32_off = 1032 + self.count * 24 + mid * 4;
                        let o32 = u32::from_be_bytes(self.data[o32_off..o32_off + 4].try_into().ok()?);
                        if o32 & 0x8000_0000 == 0 {
                            return Some(u64::from(o32));
                        }
                        let o64_idx = (o32 & 0x7fff_ffff) as usize;
                        let o64_off = 1032 + self.count * 28 + o64_idx.checked_mul(8)?;
                        let bytes: [u8; 8] = self.data.get(o64_off..o64_off + 8)?.try_into().ok()?;
                        return Some(u64::from_be_bytes(bytes));
                    }
                }
            }
            None
        }
    }

    struct CommonRepo {
        commondir: PathBuf,
        reftable: bool,
        packed_refs: OnceLock<HashMap<String, String>>,
        packs: OnceLock<Vec<PackIdx>>,
        /// Per-parent-directory loose ref file names, populated lazily for this single batch call
        /// so packed refs skip ENOENT `open()` syscalls on their parent directory.
        loose_dirs: RwLock<HashMap<PathBuf, Arc<std::collections::HashSet<std::ffi::OsString>>>>,
    }

    impl CommonRepo {
        fn new(commondir: PathBuf) -> Self {
            let reftable = commondir.join("reftable").is_dir();
            CommonRepo { commondir, reftable, packed_refs: OnceLock::new(), packs: OnceLock::new(), loose_dirs: RwLock::new(HashMap::new()) }
        }

        fn loose_ref_might_exist(&self, loose_path: &Path) -> bool {
            let (Some(parent), Some(name)) = (loose_path.parent(), loose_path.file_name()) else {
                return true;
            };
            if let Ok(guard) = self.loose_dirs.read()
                && let Some(set) = guard.get(parent)
            {
                return set.contains(name);
            }
            let mut guard = self.loose_dirs.write().unwrap_or_else(|e| e.into_inner());
            let set = guard.entry(parent.to_path_buf()).or_insert_with(|| {
                Arc::new(
                    fs::read_dir(parent)
                        .map(|rd| rd.flatten().map(|e| e.file_name()).collect())
                        .unwrap_or_default(),
                )
            });
            set.contains(name)
        }

        fn packed_ref(&self, name: &str) -> Option<&str> {
            let map = self.packed_refs.get_or_init(|| {
                let mut m = HashMap::new();
                if let Ok(s) = fs::read_to_string(self.commondir.join("packed-refs")) {
                    for line in s.lines() {
                        if line.is_empty() || line.starts_with('#') || line.starts_with('^') {
                            continue;
                        }
                        if let Some((oid, rname)) = line.split_once(' ') {
                            m.insert(rname.trim().to_owned(), oid.trim().to_owned());
                        }
                    }
                }
                m
            });
            map.get(name).map(String::as_str)
        }

        fn packs(&self) -> &[PackIdx] {
            self.packs.get_or_init(|| {
                let mut out = Vec::new();
                if let Ok(rd) = fs::read_dir(self.commondir.join("objects/pack")) {
                    for e in rd.flatten() {
                        let p = e.path();
                        if p.extension().and_then(|s| s.to_str()) == Some("idx")
                            && let Some(idx) = PackIdx::load(&p)
                        {
                            out.push(idx);
                        }
                    }
                }
                out.sort_by_key(|a| std::cmp::Reverse(a.count));
                out
            })
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Verify {
        Commit,
        NotCommit,
        Fallback,
    }

    fn normalize_lexical(path: &Path) -> PathBuf {
        let mut out = PathBuf::new();
        for c in path.components() {
            match c {
                Component::CurDir => {}
                Component::ParentDir => {
                    if !out.pop() {
                        out.push(c);
                    }
                }
                Component::Prefix(_) | Component::RootDir | Component::Normal(_) => out.push(c),
            }
        }
        out
    }

    fn read_worktree_meta(dir: &Path) -> Option<WorktreeMeta> {
        let dotgit = dir.join(".git");
        let gitdir = match read_small_trimmed(&dotgit) {
            Ok(s) => {
                let raw = s.strip_prefix("gitdir:")?.trim();
                let p = Path::new(raw);
                if p.is_absolute() { normalize_lexical(p) } else { normalize_lexical(&dir.join(p)) }
            }
            Err(_) if dotgit.is_dir() => dotgit,
            Err(_) => return None,
        };
        let commondir = match read_small_trimmed(&gitdir.join("commondir")) {
            Ok(raw) => {
                if raw.is_empty() {
                    return None;
                }
                let p = Path::new(&raw);
                if p.is_absolute() { normalize_lexical(p) } else { normalize_lexical(&gitdir.join(p)) }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => gitdir.clone(),
            Err(_) => return None,
        };
        let head = read_small_trimmed(&gitdir.join("HEAD")).ok()?;
        if head.is_empty() {
            return None;
        }
        Some(WorktreeMeta { gitdir, commondir, head })
    }

    /// The real common git folder of `dir`, when git itself would accept its `.git` and no per-worktree config applies.
    pub(super) fn common_dir(dir: &Path) -> Option<PathBuf> {
        let m = read_worktree_meta(dir).filter(|m| (m.head.starts_with("ref: refs/") || parse_hex_oid(&m.head).is_some()) && !m.gitdir.join("config.worktree").exists())?;
        fs::canonicalize(m.commondir).ok()
    }

    fn is_per_worktree_ref(refname: &str) -> bool {
        !refname.starts_with("refs/")
            || refname.starts_with("refs/bisect/")
            || refname.starts_with("refs/worktree/")
            || refname.starts_with("refs/rewritten/")
    }

    fn parse_hex_oid(s: &str) -> Option<[u8; 20]> {
        if s.len() != 40 {
            return None;
        }
        let b = s.as_bytes();
        let mut out = [0u8; 20];
        let nibble = |c: u8| -> Option<u8> {
            match c {
                b'0'..=b'9' => Some(c - b'0'),
                b'a'..=b'f' => Some(c - b'a' + 10),
                b'A'..=b'F' => Some(c - b'A' + 10),
                _ => None,
            }
        };
        for i in 0..20 {
            out[i] = (nibble(b[i * 2])? << 4) | nibble(b[i * 2 + 1])?;
        }
        Some(out)
    }

    fn hex_oid(oid: &[u8; 20]) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut s = String::with_capacity(40);
        for &b in oid {
            s.push(HEX[(b >> 4) as usize] as char);
            s.push(HEX[(b & 0x0f) as usize] as char);
        }
        s
    }

    fn resolve_symref(meta: &WorktreeMeta, common: &CommonRepo) -> Option<(String, [u8; 20])> {
        let mut cur = meta.head.clone();
        for _ in 0..10 {
            if let Some(rest) = cur.strip_prefix("ref:") {
                let refname = rest.trim();
                if refname.is_empty() || refname.starts_with('/') || refname.contains("..") || refname.contains('\0') {
                    return None;
                }
                let per_wt = is_per_worktree_ref(refname);
                let root = if per_wt { &meta.gitdir } else { &common.commondir };
                let loose = root.join(refname);
                if !per_wt && !common.loose_ref_might_exist(&loose) {
                    cur = common.packed_ref(refname)?.to_owned();
                    continue;
                }
                match read_small_trimmed(&loose) {
                    Ok(next) => cur = next,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        if per_wt {
                            return None;
                        }
                        cur = common.packed_ref(refname)?.to_owned();
                    }
                    Err(_) => return None,
                }
            } else {
                let oid = parse_hex_oid(&cur)?;
                return Some((cur.to_ascii_lowercase(), oid));
            }
        }
        None
    }

    fn verify_pack_entry(common: &CommonRepo, pack_idx: &PackIdx, mut offset: u64, depth: u8) -> Verify {
        let mut buf = [0u8; 64];
        for _ in 0..64 {
            let Some(n) = pack_idx.read_header(offset, &mut buf) else { return Verify::Fallback };
            if n == 0 {
                return Verify::Fallback;
            }
            let b0 = buf[0];
            let typ = (b0 >> 4) & 7;
            let mut idx = 1usize;
            let mut cont = b0 & 0x80 != 0;
            while cont {
                if idx >= n {
                    return Verify::Fallback;
                }
                cont = buf[idx] & 0x80 != 0;
                idx += 1;
            }
            match typ {
                1 => return Verify::Commit,
                2 | 3 => return Verify::NotCommit,
                4 => return Verify::Fallback,
                6 => {
                    // OBJ_OFS_DELTA: negative offset to base object inside the same packfile.
                    if idx >= n {
                        return Verify::Fallback;
                    }
                    let mut b = buf[idx];
                    idx += 1;
                    let mut ofs = u64::from(b & 0x7f);
                    while b & 0x80 != 0 {
                        if idx >= n {
                            return Verify::Fallback;
                        }
                        b = buf[idx];
                        idx += 1;
                        let Some(next) = ofs.checked_add(1).and_then(|v| v.checked_shl(7)) else { return Verify::Fallback };
                        ofs = next | u64::from(b & 0x7f);
                    }
                    let Some(base_off) = offset.checked_sub(ofs) else { return Verify::Fallback };
                    offset = base_off;
                }
                7 => {
                    // OBJ_REF_DELTA: 20-byte SHA-1 of base object.
                    if depth >= 32 || idx + 20 > n {
                        return Verify::Fallback;
                    }
                    let Ok(base_oid): std::result::Result<[u8; 20], _> = buf[idx..idx + 20].try_into() else {
                        return Verify::Fallback;
                    };
                    return verify_oid_bytes(common, &hex_oid(&base_oid), &base_oid, depth + 1);
                }
                _ => return Verify::Fallback,
            }
        }
        Verify::Fallback
    }

    fn verify_loose_object(common: &CommonRepo, oid_hex: &str) -> Option<Verify> {
        let path = common.commondir.join("objects").join(&oid_hex[..2]).join(&oid_hex[2..]);
        let mut f = File::open(path).ok()?;
        let mut buf = [0u8; 512];
        let n = f.read(&mut buf).ok()?;
        let prefix = inflate_zlib_prefix(&buf[..n], 8)?;
        if prefix.starts_with(b"commit ") {
            Some(Verify::Commit)
        } else if prefix.starts_with(b"tree ") || prefix.starts_with(b"blob ") {
            Some(Verify::NotCommit)
        } else {
            Some(Verify::Fallback)
        }
    }

    fn verify_oid_bytes(common: &CommonRepo, oid_hex: &str, oid: &[u8; 20], depth: u8) -> Verify {
        // Check packed objects first (in-memory binary search, zero syscalls) to avoid ENOENT
        // opens on the majority of commits that live in packfiles.
        for pack_idx in common.packs() {
            if let Some(offset) = pack_idx.lookup(oid) {
                return verify_pack_entry(common, pack_idx, offset, depth);
            }
        }
        if let Some(v) = verify_loose_object(common, oid_hex) {
            return v;
        }
        Verify::Fallback
    }

    fn get_or_open_repo(repos: &RwLock<HashMap<PathBuf, Arc<CommonRepo>>>, commondir: &Path) -> Arc<CommonRepo> {
        if let Ok(guard) = repos.read()
            && let Some(r) = guard.get(commondir)
        {
            return Arc::clone(r);
        }
        let mut guard = repos.write().unwrap_or_else(|e| e.into_inner());
        Arc::clone(guard.entry(commondir.to_path_buf()).or_insert_with(|| Arc::new(CommonRepo::new(commondir.to_path_buf()))))
    }

    fn resolve_dir(dir: &Path, repos: &RwLock<HashMap<PathBuf, Arc<CommonRepo>>>) -> Result<String> {
        let Some(meta) = read_worktree_meta(dir) else {
            if !dir.is_dir() {
                anyhow::bail!("cannot resolve `HEAD` to a commit (does the repository have any commits?)");
            }
            return resolve_oid(dir, "HEAD");
        };
        let common = get_or_open_repo(repos, &meta.commondir);
        if !common.reftable
            && let Some((oid_hex, oid)) = resolve_symref(&meta, &common)
        {
            match verify_oid_bytes(&common, &oid_hex, &oid, 0) {
                Verify::Commit => return Ok(oid_hex),
                Verify::NotCommit => anyhow::bail!("cannot resolve `HEAD` to a commit (does the repository have any commits?)"),
                Verify::Fallback => {}
            }
        }
        resolve_oid(dir, "HEAD")
    }

    pub(super) struct Resolver {
        repos: RwLock<HashMap<PathBuf, Arc<CommonRepo>>>,
    }

    impl Resolver {
        pub(super) fn new() -> Self {
            Self { repos: RwLock::new(HashMap::new()) }
        }

        pub(super) fn resolve(&self, dir: &Path) -> Result<String> {
            resolve_dir(dir, &self.repos)
        }
    }

    pub(super) fn resolve_batch(dirs: &[&Path]) -> Vec<Result<String>> {
        let resolver = Resolver::new();
        // Cap at 4 workers: on macOS APFS, more concurrent `open()` threads contend on VFS locks.
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).min(4);
        if dirs.len() < 8 || workers <= 1 {
            return dirs.iter().map(|d| resolver.resolve(d)).collect();
        }
        let chunk = dirs.len().div_ceil(workers);
        let resolver_ref = &resolver;
        std::thread::scope(|s| {
            let handles: Vec<_> = dirs
                .chunks(chunk)
                .map(|slice| (slice.len(), s.spawn(move || slice.iter().map(|d| resolver_ref.resolve(d)).collect::<Vec<_>>())))
                .collect();
            handles
                .into_iter()
                .flat_map(|(len, h)| h.join().unwrap_or_else(|_| (0..len).map(|_| Err(anyhow::anyhow!("head resolver worker panicked"))).collect()))
                .collect()
        })
    }

    // ---- Minimal RFC 1950 + RFC 1951 zlib prefix inflater (for verifying loose object headers) ----

    struct BitReader<'a> {
        data: &'a [u8],
        pos: usize,
    }

    impl<'a> BitReader<'a> {
        fn read_bits(&mut self, n: u8) -> Option<u32> {
            let mut v = 0u32;
            for i in 0..n {
                let byte_i = self.pos >> 3;
                let bit_i = self.pos & 7;
                let b = *self.data.get(byte_i)?;
                v |= u32::from((b >> bit_i) & 1) << i;
                self.pos += 1;
            }
            Some(v)
        }

        fn align_byte(&mut self) {
            self.pos = (self.pos + 7) & !7;
        }

        fn read_bytes(&mut self, n: usize) -> Option<&'a [u8]> {
            let start = self.pos >> 3;
            let end = start.checked_add(n)?;
            let slice = self.data.get(start..end)?;
            self.pos = end << 3;
            Some(slice)
        }
    }

    struct Huff {
        count: [u16; 16],
        syms: Vec<u16>,
    }

    impl Huff {
        fn from_lengths(lengths: &[u8]) -> Option<Self> {
            let mut count = [0u16; 16];
            for &l in lengths {
                if l > 15 {
                    return None;
                }
                count[l as usize] += 1;
            }
            if count[0] as usize == lengths.len() {
                return Some(Huff { count, syms: Vec::new() });
            }
            let mut left = 1i32;
            for &c in &count[1..=15] {
                left = (left << 1) - i32::from(c);
                if left < 0 {
                    return None;
                }
            }
            let mut offs = [0usize; 16];
            let mut total = 0usize;
            for len in 1..=15 {
                offs[len] = total;
                total += count[len] as usize;
            }
            let mut syms = vec![0u16; total];
            for (sym, &l) in lengths.iter().enumerate() {
                if l > 0 {
                    let i = offs[l as usize];
                    syms[i] = sym as u16;
                    offs[l as usize] = i + 1;
                }
            }
            Some(Huff { count, syms })
        }

        fn decode(&self, br: &mut BitReader<'_>) -> Option<u16> {
            let (mut code, mut first, mut index) = (0i32, 0i32, 0usize);
            for len in 1..=15 {
                code |= br.read_bits(1)? as i32;
                let c = i32::from(self.count[len]);
                if code - c < first {
                    return self.syms.get(index + (code - first) as usize).copied();
                }
                index += c as usize;
                first = (first + c) << 1;
                code <<= 1;
            }
            None
        }
    }

    fn fixed_trees() -> Option<(Huff, Huff)> {
        let mut lit = [0u8; 288];
        lit[0..144].fill(8);
        lit[144..256].fill(9);
        lit[256..280].fill(7);
        lit[280..288].fill(8);
        let dist = [5u8; 32];
        Some((Huff::from_lengths(&lit)?, Huff::from_lengths(&dist)?))
    }

    fn dynamic_trees(br: &mut BitReader<'_>) -> Option<(Huff, Huff)> {
        const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
        let hlit = br.read_bits(5)? as usize + 257;
        let hdist = br.read_bits(5)? as usize + 1;
        let hclen = br.read_bits(4)? as usize + 4;
        if hlit > 286 || hdist > 30 {
            return None;
        }
        let mut cl_lens = [0u8; 19];
        for i in 0..hclen {
            cl_lens[ORDER[i]] = br.read_bits(3)? as u8;
        }
        let cl_huff = Huff::from_lengths(&cl_lens)?;
        let total = hlit + hdist;
        let mut lens = Vec::with_capacity(total);
        while lens.len() < total {
            let sym = cl_huff.decode(br)?;
            match sym {
                0..=15 => lens.push(sym as u8),
                16 => {
                    let prev = *lens.last()?;
                    let rep = br.read_bits(2)? as usize + 3;
                    for _ in 0..rep {
                        lens.push(prev);
                    }
                }
                17 => {
                    let rep = br.read_bits(3)? as usize + 3;
                    lens.resize(lens.len() + rep, 0);
                }
                18 => {
                    let rep = br.read_bits(7)? as usize + 11;
                    lens.resize(lens.len() + rep, 0);
                }
                _ => return None,
            }
        }
        if lens.len() != total {
            return None;
        }
        Some((Huff::from_lengths(&lens[..hlit])?, Huff::from_lengths(&lens[hlit..])?))
    }

    const LEN_BASE: [usize; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
    const LEN_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
    const DIST_BASE: [usize; 30] = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
    const DIST_EXTRA: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

    fn decode_huffman_block(br: &mut BitReader<'_>, lit: &Huff, dist: &Huff, out: &mut Vec<u8>, want: usize) -> Option<()> {
        while out.len() < want {
            let sym = lit.decode(br)?;
            match sym {
                0..=255 => out.push(sym as u8),
                256 => break,
                257..=285 => {
                    let i = (sym - 257) as usize;
                    let length = LEN_BASE[i] + br.read_bits(LEN_EXTRA[i])? as usize;
                    let dsym = dist.decode(br)? as usize;
                    if dsym >= 30 {
                        return None;
                    }
                    let distance = DIST_BASE[dsym] + br.read_bits(DIST_EXTRA[dsym])? as usize;
                    if distance == 0 || distance > out.len() {
                        return None;
                    }
                    for _ in 0..length {
                        let b = out[out.len() - distance];
                        out.push(b);
                        if out.len() >= want {
                            break;
                        }
                    }
                }
                _ => return None,
            }
        }
        Some(())
    }

    pub(super) fn inflate_zlib_prefix(src: &[u8], want: usize) -> Option<Vec<u8>> {
        if src.len() < 2 {
            return None;
        }
        let (cmf, flg) = (src[0], src[1]);
        if (cmf & 0x0f) != 8 || (cmf >> 4) > 7 || (((u16::from(cmf) << 8) | u16::from(flg)) % 31) != 0 || (flg & 0x20) != 0 {
            return None;
        }
        let mut br = BitReader { data: &src[2..], pos: 0 };
        let mut out = Vec::with_capacity(want);
        while out.len() < want {
            let bfinal = br.read_bits(1)?;
            let btype = br.read_bits(2)?;
            match btype {
                0 => {
                    br.align_byte();
                    let hdr = br.read_bytes(4)?;
                    let len = u16::from_le_bytes([hdr[0], hdr[1]]);
                    let nlen = u16::from_le_bytes([hdr[2], hdr[3]]);
                    if len != !nlen {
                        return None;
                    }
                    let take = usize::from(len).min(want - out.len());
                    let data = br.read_bytes(usize::from(len))?;
                    out.extend_from_slice(&data[..take]);
                }
                1 | 2 => {
                    let (lit, dist) = if btype == 1 { fixed_trees()? } else { dynamic_trees(&mut br)? };
                    decode_huffman_block(&mut br, &lit, &dist, &mut out, want)?;
                }
                _ => return None,
            }
            if bfinal == 1 {
                break;
            }
        }
        Some(out)
    }
}

pub fn branch_exists(repo: &Path, branch: &str) -> bool {
    git(repo, &["show-ref", "--verify", "--quiet", &format!("refs/heads/{branch}")]).map(|o| o.ok).unwrap_or(false)
}

/// What [`ensure_worktree`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorktreeReady {
    /// The worktree was created (possibly after clearing an empty or partial folder or a stale record).
    Created,
    /// `path` already was a valid worktree on the branch; nothing changed.
    Reused,
}

struct WorktreeEntry {
    path: PathBuf,
    branch: Option<String>,
    prunable: bool,
}

fn canon(p: &Path) -> PathBuf {
    if let Ok(c) = p.canonicalize() {
        return c;
    }
    match (p.parent().and_then(|d| d.canonicalize().ok()), p.file_name()) {
        (Some(d), Some(n)) => d.join(n),
        _ => p.to_path_buf(),
    }
}

fn list_worktrees(repo: &Path) -> Result<Vec<WorktreeEntry>> {
    let text = git_ok(repo, &["worktree", "list", "--porcelain"])?;
    let mut v: Vec<WorktreeEntry> = Vec::new();
    for line in text.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            v.push(WorktreeEntry { path: canon(Path::new(p)), branch: None, prunable: false });
        } else if let Some(b) = line.strip_prefix("branch ") {
            if let Some(e) = v.last_mut() {
                e.branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_owned());
            }
        } else if line.starts_with("prunable")
            && let Some(e) = v.last_mut() {
                e.prunable = true;
            }
    }
    Ok(v)
}

/// Make `path` a worktree on `branch`, safe to call again after a crash. Reuses a valid worktree
/// already on the branch; clears an empty or partial folder and stale records (`git worktree
/// prune`) and adds it (on the existing branch, else a new one from `base_oid`); refuses, naming
/// the path and the next step, when `path` holds anything else. Hooks off, serialized, never forced.
pub fn ensure_worktree(repo: &Path, branch: &str, path: &Path, base_oid: &str) -> Result<WorktreeReady> {
    let _guard = WORKTREE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let shown = path.display();
    if path.exists() {
        let want = canon(path);
        let entry = list_worktrees(repo)?.into_iter().find(|e| e.path == want);
        let valid = path.join(".git").exists() && git(path, &["rev-parse", "--git-dir"]).map(|o| o.ok).unwrap_or(false);
        match entry {
            Some(e) if valid && !e.prunable => {
                if e.branch.as_deref() == Some(branch) {
                    return Ok(WorktreeReady::Reused);
                }
                let on = e.branch.as_deref().map(|b| format!("branch {b}")).unwrap_or_else(|| "a detached HEAD".into());
                bail!("{shown} is already a worktree on {on}, not {branch}. Next step: pick another folder, or remove it with `git worktree remove {shown}` and retry.");
            }
            _ => {
                let mut names = std::fs::read_dir(path).with_context(|| format!("read {shown}"))?.filter_map(|e| e.ok()).map(|e| e.file_name());
                let clearable = names.all(|n| n == ".git");
                if !clearable {
                    bail!("{shown} already exists and holds files that are not this worktree. Next step: move or delete that folder, then retry.");
                }
                std::fs::remove_dir_all(path).with_context(|| format!("clear partial worktree folder {shown}"))?;
            }
        }
    }
    // Drop records whose folder is gone (a crash between `git worktree add` steps, or a deleted folder).
    git_ok(repo, &["worktree", "prune"]).context("prune stale worktree records")?;
    let want = canon(path);
    if let Some(other) = list_worktrees(repo)?.into_iter().find(|e| e.branch.as_deref() == Some(branch) && e.path != want) {
        bail!("branch {branch} is already checked out at {}, so {shown} cannot use it. Next step: reuse that folder, or remove it with `git worktree remove` and retry.", other.path.display());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let p = path.to_string_lossy();
    if branch_exists(repo, branch) {
        git_ok(repo, &["worktree", "add", &p, branch])
    } else {
        git_ok(repo, &["worktree", "add", "-b", branch, &p, base_oid])
    }
    .with_context(|| format!("create worktree {p}"))?;
    Ok(WorktreeReady::Created)
}

/// The effective diff/ahead base commit for a worktree branch whose stored fork point is
/// `base_oid` and target base branch is `base_branch`.
///
/// Normally this is `base_oid`. When the branch has rebased onto a newer `base_branch` (or
/// `origin/<base_branch>`), `merge-base(<ref>, HEAD)` is closer to `HEAD` than the stale
/// fork-point `base_oid`, so returning it avoids attributing already-merged base commits to the
/// thread.
///
/// Keeps `base_oid` when `HEAD` is already an ancestor of the base ref (e.g. a landed branch, so
/// `facts().landed` stays true and post-merge diffs remain visible), when `base_oid` is strictly
/// closer to `HEAD` than the merge-base (e.g. a stacked branch retargeted after its prerequisite
/// was squash-merged, before rebasing), or when `base_branch` cannot be resolved.
pub fn effective_base(worktree: &Path, base_oid: &str, base_branch: &str) -> String {
    let Ok(head) = git_ok(worktree, &["rev-parse", "HEAD"]) else {
        return base_oid.to_owned();
    };
    effective_base_for_head(worktree, base_oid, base_branch, &head)
}

fn effective_base_for_head(worktree: &Path, base_oid: &str, base_branch: &str, head: &str) -> String {
    if base_branch.is_empty() || head.is_empty() {
        return base_oid.to_owned();
    }
    let is_ancestor = |a: &str, b: &str| {
        git(worktree, &["merge-base", "--is-ancestor", a, b]).map(|o| o.ok).unwrap_or(false)
    };
    let mb_of = |r: &str| {
        git_ok(worktree, &["merge-base", r, head]).ok().filter(|s| !s.is_empty() && s != head)
    };
    let mb = match (mb_of(base_branch), mb_of(&format!("origin/{base_branch}"))) {
        (Some(l), Some(r)) => {
            if l != r && is_ancestor(&l, &r) { r } else { l }
        }
        (Some(l), None) => l,
        (None, Some(r)) => r,
        (None, None) => return base_oid.to_owned(),
    };
    if mb == base_oid {
        return base_oid.to_owned();
    }
    // Stacked branch retargeted after prerequisite squash-merge: `base_oid` is still on HEAD's
    // ancestry and newer than `merge-base(base_branch, HEAD)`. Do not walk backwards.
    if is_ancestor(&mb, base_oid) && is_ancestor(base_oid, head) {
        return base_oid.to_owned();
    }
    mb
}

/// Commits ahead of the effective base (refreshed via merge-base when the branch has rebased onto
/// a newer `base_branch`), uncommitted changes, whether the work has landed on the base branch
/// (observed, so a merge done outside the app is noticed too), and the branch head.
pub fn facts(worktree: &Path, base_oid: &str, repo: &Path, base_branch: &str) -> GitFacts {
    facts_and_base(worktree, base_oid, repo, base_branch).0
}

/// Like [`facts`], also returning the effective base commit OID so callers can persist a
/// refreshed `workspace.base_oid` without computing `merge-base` twice.
pub fn facts_and_base(worktree: &Path, base_oid: &str, repo: &Path, base_branch: &str) -> (GitFacts, String) {
    let head = git_ok(worktree, &["rev-parse", "HEAD"]).ok().filter(|s| !s.is_empty());
    let eff = head.as_deref().map_or_else(|| base_oid.to_owned(), |h| effective_base_for_head(worktree, base_oid, base_branch, h));
    let ahead = git_ok(worktree, &["rev-list", "--count", &format!("{eff}..HEAD")]).ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    let dirty = git_ok(worktree, &["status", "--porcelain"]).map(|s| !s.is_empty()).unwrap_or(false);
    let landed = ahead > 0
        && !dirty
        && head.as_deref().is_some_and(|h| git(repo, &["merge-base", "--is-ancestor", h, base_branch]).map(|o| o.ok).unwrap_or(false));
    (GitFacts { ahead, dirty, landed, head }, eff)
}

/// Most untracked files whose contents [`diff`] loads. A build folder that is not ignored can hold
/// tens of thousands; the rest are counted in [`left_out_section`].
const UNTRACKED_MAX_FILES: usize = 2_000;
/// Most bytes of untracked files [`diff`] loads, all files together.
const UNTRACKED_MAX_BYTES: u64 = 64 << 20;
/// Most untracked files diffed one process at a time when [`diff_untracked_at_once`] fails.
const UNTRACKED_MAX_SPAWNS: usize = 200;
/// Most names [`left_out_section`] writes.
const LEFT_OUT_MAX_NAMES: usize = 5;

/// Everything the thread changed relative to its pinned base: commits, staged, unstaged and
/// untracked files, as one unified diff. Tracked files come first, then untracked files in
/// `git ls-files` order, then a note that names the untracked files that were too many or too big.
pub fn diff(worktree: &Path, base_oid: &str) -> Result<String> {
    let mut out = git(worktree, &["diff", "--no-color", "--no-ext-diff", base_oid])?.stdout;
    let listed = git(worktree, &["ls-files", "-z", "--others", "--exclude-standard"]).ok().filter(|o| o.ok).map(|o| o.stdout).unwrap_or_default();
    let (shown, mut left_out) = pick_untracked(worktree, &listed, UNTRACKED_MAX_FILES, UNTRACKED_MAX_BYTES);
    if !shown.is_empty() {
        match diff_untracked_at_once(worktree, &shown, base_oid.len()) {
            Ok(d) => out.push_str(&d),
            Err(_) => {
                let (now, rest) = shown.split_at(shown.len().min(UNTRACKED_MAX_SPAWNS));
                out.push_str(&diff_untracked_one_by_one(worktree, now));
                left_out.splice(0..0, rest.iter().map(|f| f.0));
            }
        }
    }
    out.push_str(&left_out_section(&left_out));
    Ok(out)
}

/// An untracked file: its path and its git file mode.
type Untracked<'a> = (&'a str, &'static str);

/// Split a `ls-files -z --others` listing into the files to diff and the paths over a limit.
/// Nested repositories (listed as `dir/`) and files that are already gone are in neither.
fn pick_untracked<'a>(worktree: &Path, listed: &'a str, max_files: usize, max_bytes: u64) -> (Vec<Untracked<'a>>, Vec<&'a str>) {
    use std::os::unix::fs::PermissionsExt;
    let (mut shown, mut left_out, mut bytes) = (Vec::new(), Vec::new(), 0u64);
    for path in listed.split('\0').filter(|p| !p.is_empty() && !p.ends_with('/')) {
        if shown.len() >= max_files {
            left_out.push(path);
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(worktree.join(path)) else { continue };
        if bytes.saturating_add(meta.len()) > max_bytes {
            left_out.push(path);
            continue;
        }
        bytes += meta.len();
        let executable = meta.permissions().mode() & 0o100 != 0;
        let mode = if meta.is_symlink() { "120000" } else if executable { "100755" } else { "100644" };
        shown.push((path, mode));
    }
    (shown, left_out)
}

/// The sections of `files`, from one `git diff` of the empty tree against a private index that
/// lists only them. The worktree's own index is never opened for writing, and no object is
/// written: the entries carry a placeholder id and no file times, so git reads the files.
fn diff_untracked_at_once(worktree: &Path, files: &[Untracked<'_>], oid_len: usize) -> Result<String> {
    // Index paths start at the top of the worktree; the listing starts at `worktree`.
    if !worktree.join(".git").exists() {
        bail!("{} is not the top of a worktree", worktree.display());
    }
    let empty_tree = if oid_len == 64 { "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321" } else { "4b825dc642cb6eb9a060e54bf8d69288fbee4904" };
    let entries: String = files.iter().map(|f| format!("{} {empty_tree} 0\t{}\0", f.1, f.0)).collect();
    let index = crate::checkpoint::TempIndex::new();
    let run = |args: &[&str], input: &str| -> Result<String> {
        use std::io::Write;
        let mut cmd = Command::new(loom_engine::resolve::git_program());
        cmd.arg("-C")
            .arg(worktree)
            // A split index would leave its shared half in the repository.
            .args(["-c", "core.hooksPath=/dev/null", "-c", "core.splitIndex=false", "-c", "core.fsmonitor=false"])
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_INDEX_FILE", index.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = loom_engine::proc::spawn_locked(&mut cmd)?;
        let wrote = child.stdin.take().map_or(Ok(()), |mut pipe| pipe.write_all(input.as_bytes()));
        let out = child.wait_with_output()?;
        wrote?;
        if !out.status.success() {
            bail!("git {}: {}", args.join(" "), out.status);
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    };
    run(&["update-index", "-z", "--index-info"], &entries)?;
    // `-O/dev/null` cancels a `diff.orderFile`, which never applied across untracked files.
    run(&["diff", "--no-color", "--no-ext-diff", "-O/dev/null", empty_tree], "")
}

fn diff_untracked_one_by_one(worktree: &Path, files: &[Untracked<'_>]) -> String {
    let mut out = String::new();
    for f in files {
        // `--no-index` exits 1 when files differ; that is the success case here.
        if let Ok(o) = git(worktree, &["diff", "--no-color", "--no-ext-diff", "--no-index", "--", "/dev/null", f.0]) {
            out.push_str(&o.stdout);
        }
    }
    out
}

/// A last section that says which untracked files the diff does not show, so Review never drops
/// one silently. Empty when nothing was left out. It has no lines, which Review would count as
/// changes and offer to edit.
fn left_out_section(paths: &[&str]) -> String {
    if paths.is_empty() {
        return String::new();
    }
    let mut names: Vec<String> = paths.iter().take(LEFT_OUT_MAX_NAMES).map(|p| p.escape_debug().to_string()).collect();
    if paths.len() > LEFT_OUT_MAX_NAMES {
        names.push(format!("and {} more", paths.len() - LEFT_OUT_MAX_NAMES));
    }
    let title = format!("{} not shown, too many or too large: {}", crate::words::plural(paths.len(), "new file"), names.join(", "));
    format!("diff --git a/{title} b/{title}\nnew file mode 100644\n--- /dev/null\n+++ b/{title}\n")
}

/// Committed diff (`base_oid..HEAD`) as `(stat, unified_diff)`, used by the pre-land Advisor.
pub fn diff_range(worktree: &Path, base_oid: &str) -> Result<(String, String)> {
    let range = format!("{base_oid}..HEAD");
    let stat = git_ok(worktree, &["diff", "--stat", "--no-color", "--no-ext-diff", &range]).unwrap_or_default();
    let out = git(worktree, &["diff", "--no-color", "--no-ext-diff", &range])?;
    if !out.ok {
        bail!("git diff {range}: {}", out.stderr.trim());
    }
    Ok((stat, out.stdout))
}

/// Compute the whitespace-sensitive, file-order-stable `git patch-id --verbatim` hash for a
/// unified diff string (`--verbatim` implies `--stable` and preserves all whitespace so
/// indentation or string-literal spacing edits invalidate carry-forward).
/// Returns `None` when the diff is empty or `git patch-id` fails.
pub fn patch_id_of_diff(diff: &str) -> Option<String> {
    if diff.trim().is_empty() {
        return None;
    }
    let mut cmd = git_cmd(Path::new("."), &["patch-id", "--verbatim"]);
    let mut child = loom_engine::proc::spawn_locked(cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())).ok()?;
    {
        use std::io::Write;
        let mut stdin = child.stdin.take()?;
        if stdin.write_all(diff.as_bytes()).is_err() {
            let _ = child.wait();
            return None;
        }
    }
    let out = child.wait_with_output().ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let pid = stdout.split_whitespace().next()?;
    (!pid.is_empty()).then(|| pid.to_owned())
}

/// Compute the stable git patch-id of the committed diff `base_oid..head`.
/// Returns `None` when `base_oid` or `head` is empty, equal, has no diff, or git fails.
pub fn diff_patch_id(worktree: &Path, base_oid: &str, head: &str) -> Option<String> {
    if base_oid.is_empty() || head.is_empty() || base_oid == head {
        return None;
    }
    let range = format!("{base_oid}..{head}");
    let out = git(worktree, &["diff", "--no-color", "--no-ext-diff", &range]).ok()?;
    if !out.ok {
        return None;
    }
    patch_id_of_diff(&out.stdout)
}

/// True when a file modified in `old_base..new_base` can alter dependencies, toolchain, build
/// configuration, or verification behavior across the repository, so carry-forward must fail closed.
pub fn is_carry_forward_sensitive(path: &str) -> bool {
    const SENSITIVE_PATHS: &[&str] = &["scripts/verify.py", "scripts/verify.sh", "scripts/env.sh", "bin/agent-cli"];
    const SENSITIVE_NAMES: &[&str] = &[
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        "rust-toolchain",
        "package.json",
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "Package.swift",
        "Package.resolved",
        "pyproject.toml",
        "uv.lock",
        "go.mod",
        "go.sum",
        "Makefile",
        "justfile",
    ];
    if SENSITIVE_PATHS.contains(&path) {
        return true;
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    SENSITIVE_NAMES.contains(&name)
}

/// True when moving a branch's base from `old_base` to `new_base` is safe for patch-id
/// carry-forward:
///
/// - `old_base == new_base` (no base move, e.g. commit message amend or sign-at-land) is safe.
/// - Otherwise `old_base` must be an ancestor of `new_base`, `old_base..new_base` must not touch
///   any build/dependency/harness-sensitive file, and `old_base..new_base` must not overlap any
///   file changed by the thread in `new_base..new_head`.
///
/// Fails closed (`false`) on any git error or missing object.
pub fn base_move_is_safe(worktree: &Path, old_base: &str, new_base: &str, new_head: &str) -> bool {
    if old_base.is_empty() || new_base.is_empty() || new_head.is_empty() {
        return false;
    }
    if old_base == new_base {
        return true;
    }
    if !is_ancestor(worktree, old_base, new_base) {
        return false;
    }
    let Ok(base_raw) = git_ok(worktree, &["diff", "--name-only", &format!("{old_base}..{new_base}")]) else {
        return false;
    };
    let Ok(thread_raw) = git_ok(worktree, &["diff", "--name-only", &format!("{new_base}..{new_head}")]) else {
        return false;
    };
    let thread_files: std::collections::HashSet<&str> = thread_raw.lines().filter(|l| !l.is_empty()).collect();
    for f in base_raw.lines().filter(|l| !l.is_empty()) {
        if is_carry_forward_sensitive(f) || thread_files.contains(f) {
            return false;
        }
    }
    true
}

pub fn changed_files(worktree: &Path, base_oid: &str) -> Vec<String> {
    let mut v: Vec<String> = git_ok(worktree, &["diff", "--name-only", base_oid]).unwrap_or_default().lines().map(str::to_owned).collect();
    v.extend(git_ok(worktree, &["ls-files", "--others", "--exclude-standard"]).unwrap_or_default().lines().map(str::to_owned));
    v.retain(|l| !l.is_empty());
    v.sort();
    v.dedup();
    v
}

/// Relative paths modified by `worktree` against `origin/<base_branch>` (falling back to
/// `<base_branch>` or `fallback_base_oid` when offline). Uses three-dot merge-base diff so commits
/// landed on `origin/<base_branch>` by other threads do not falsely appear as modified here, plus
/// any uncommitted or untracked changes in the worktree.
pub fn modified_files_against_base(worktree: &Path, base_branch: &str, fallback_base_oid: Option<&str>) -> Vec<String> {
    if !worktree.is_dir() {
        return Vec::new();
    }
    let origin_ref = format!("origin/{base_branch}");
    let target = if git_ok(worktree, &["rev-parse", "--verify", "--quiet", &origin_ref]).is_ok() {
        Some(origin_ref)
    } else if git_ok(worktree, &["rev-parse", "--verify", "--quiet", base_branch]).is_ok() {
        Some(base_branch.to_owned())
    } else {
        fallback_base_oid.filter(|s| !s.is_empty()).map(str::to_owned)
    };
    let Some(base_ref) = target else {
        return Vec::new();
    };
    let range = format!("{base_ref}...HEAD");
    let mut v: Vec<String> = git_ok(worktree, &["diff", "--name-only", &range])
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    v.extend(git_ok(worktree, &["diff", "--name-only", "HEAD"]).unwrap_or_default().lines().map(str::to_owned));
    v.extend(git_ok(worktree, &["ls-files", "--others", "--exclude-standard"]).unwrap_or_default().lines().map(str::to_owned));
    v.retain(|l| !l.is_empty());
    v.sort();
    v.dedup();
    v
}

/// Lines the thread added to test files that already existed at its pinned base which skip a test
/// or mark it as expected to fail, as `file: line` (at most 20). Only modified files count: a new
/// test file may skip a case on purpose, but a newly skipped old test usually hides a failure.
/// Pattern from zaidmukaddam/egin (`silenced_tests` in `src/agent/run.rs`).
pub fn silenced_tests(worktree: &Path, base_oid: &str) -> Vec<String> {
    silenced_in_one_diff(worktree, base_oid).unwrap_or_else(|| {
        let names = git_ok(worktree, &["diff", "--diff-filter=M", "--name-only", "--no-renames", base_oid]).unwrap_or_default();
        names.lines().filter(|f| crate::advisor::is_test_path(f)).flat_map(|f| silenced_in(worktree, base_oid, f)).take(20).collect()
    })
}

/// [`silenced_tests`] from one diff, read by line so a huge one is never held; `None` if git fails.
/// The pathspecs cover every `is_test_path` name, so git skips the rest of the tree; settings that change their meaning are dropped.
fn silenced_in_one_diff(worktree: &Path, base_oid: &str) -> Option<Vec<String>> {
    let args = ["diff", "--no-color", "--no-ext-diff", "--no-renames", "--diff-filter=M", "--submodule=short", "--src-prefix=a/", "--dst-prefix=b/", "-U0", base_oid, "--", ":(icase)*test*", ":(icase)*spec*"];
    let mut child = loom_engine::proc::spawn_locked(git_cmd(worktree, &args).env_remove("GIT_LITERAL_PATHSPECS").env_remove("GIT_NOGLOB_PATHSPECS").env_remove("GIT_GLOB_PATHSPECS").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())).ok()?;
    let mut lines = std::io::BufReader::new(child.stdout.take()?).split(b'\n');
    // `left` is how many more lines this file may report, or `None` inside its header.
    let (mut out, mut file, mut left) = (Vec::new(), String::new(), None);
    while out.len() < 20 && let Some(Ok(line)) = lines.next() {
        let line = String::from_utf8_lossy(&line);
        if line.starts_with("diff --git ") {
            left = None;
        } else if left.is_none() && let Some(f) = line.strip_prefix("+++ ") {
            file = f.strip_prefix("b/").map_or("", |f| f.strip_suffix('\t').unwrap_or(f)).to_owned();
            left = Some(if crate::advisor::is_test_path(&file) { 5 } else { 0 });
        } else if left == Some(5) && (line.starts_with("+Subproject commit ") || file.starts_with(':') || file.contains(['*', '?', '['])) {
            // `diff.submodule` picks what a submodule shows, and a glob name can match more files.
            out.extend(silenced_in(worktree, base_oid, &file));
            left = Some(0);
        } else if let Some(n @ 1..) = left && let Some(l) = silencing_line(&line) {
            out.push(format!("{file}: {l}"));
            left = Some(n - 1);
        }
    }
    drop(lines);
    let full = out.len() >= 20 && { _ = child.kill(); true };
    out.truncate(20);
    (child.wait().ok()?.success() || full).then_some(out)
}

/// The first five silencing lines of one file, from a diff of its own.
fn silenced_in(worktree: &Path, base_oid: &str, f: &str) -> Vec<String> {
    let patch = git_ok(worktree, &["diff", "--no-color", "--no-ext-diff", "-U0", base_oid, "--", f]).unwrap_or_default();
    patch.lines().filter_map(silencing_line).take(5).map(|l| format!("{f}: {l}")).collect()
}

/// An added line of a unified diff that skips a test or expects it to fail, trimmed and clipped.
fn silencing_line(line: &str) -> Option<String> {
    static RE: std::sync::LazyLock<Option<regex::Regex>> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"pytest\.mark\.(xfail|skip)|pytest\.(xfail|skip)\(|unittest\.(skip|expectedFailure)|@skip\b|\.skip\(|\bx(it|describe|test)\(|@Ignore\b|@Disabled\b|t\.Skip(Now|f)?\(|#\[ignore\b|\bxfail\b").ok()
    });
    let l = line.strip_prefix('+').filter(|l| !l.starts_with("++"))?.trim();
    RE.as_ref()?.is_match(l).then(|| l.chars().take(160).collect())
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
    let o = git(repo, &["-c", "user.name=Loom", "-c", "user.email=loom@localhost", "-c", "commit.gpgsign=false", "merge", "--no-ff", "--no-edit", "-m", &msg, branch])?;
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

/// `s` as one word of a POSIX shell command line.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// True when the rebase target ref (`origin/<base>` or local `<base>`, matching [`try_clean_rebase`])
/// has commits that are not ancestors of `head`.
pub fn base_moved_ahead(worktree: &Path, base_branch: &str, head: &str) -> bool {
    if base_branch.is_empty() || head.is_empty() {
        return false;
    }
    let Ok((_, target_oid)) = pick_rebase_target(worktree, base_branch) else {
        return false;
    };
    target_oid != head && !is_ancestor(worktree, &target_oid, head)
}

/// [`base_moved_ahead`] for many threads of `repo` on `base`. On first use, one walk lists which tips of `refs` lack the
/// base. Every other head, and any error, gets the single check, so only that check can ever answer "not moved". The local
/// base must exist: any other name (`HEAD`) can mean a different commit in each worktree.
pub fn base_moved_ahead_many<'a>(repo: &'a Path, base: &'a str, refs: &'a [String]) -> impl Fn(&Path, &str, &str) -> bool + 'a {
    let behind = std::cell::LazyCell::new(move || {
        let common = head_fast::common_dir(repo).filter(|_| refs.len() > 1 && branch_exists(repo, base))?;
        let target = pick_rebase_target(repo, base).ok()?.1;
        let args: Vec<&str> = ["for-each-ref", "--format=%(objectname)", "--no-contains", &target].into_iter().chain(refs.iter().map(String::as_str)).collect();
        Some((common, git_ok(repo, &args).ok()?.lines().map(str::to_owned).collect::<std::collections::HashSet<_>>()))
    });
    move |wt, b, head| behind.as_ref().is_some_and(|(common, tips)| b == base && tips.contains(head) && head_fast::common_dir(wt).as_ref() == Some(common)) || base_moved_ahead(wt, b, head)
}

/// Outcome of a host-side clean `git rebase` attempt before Land (or on explicit `AskRebase`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostRebaseOutcome {
    /// Branch already contains the freshest base ref; no rebase needed.
    AlreadyUpToDate {
        head: String,
        base_oid: String,
        target: String,
        fetch_note: Option<String>,
    },
    /// Rebase applied cleanly with 0 conflicts and no stale `REBASE_HEAD`.
    Clean {
        old_head: String,
        new_head: String,
        new_base_oid: String,
        target: String,
        fetch_note: Option<String>,
    },
    /// Rebase hit actual textual conflict(s) and was cleanly aborted back to `old_head`.
    Conflict {
        target: String,
        conflicts: Vec<String>,
        fetch_note: Option<String>,
    },
    /// Could not start or complete the rebase for a non-conflict reason (dirty tree, git error).
    Failed {
        target: String,
        reason: String,
    },
}

fn resolve_git_dir(worktree: &Path) -> Option<PathBuf> {
    if !worktree.is_dir() { return None; }
    let dot_git = worktree.join(".git");
    if dot_git.is_dir() { return Some(dot_git); }
    if dot_git.is_file()
        && let Ok(content) = std::fs::read_to_string(&dot_git)
        && let Some(rest) = content.lines().next().and_then(|l| l.strip_prefix("gitdir:"))
    {
        let p = PathBuf::from(rest.trim());
        return Some(if p.is_absolute() { p } else { worktree.join(p) });
    }
    git_ok(worktree, &["rev-parse", "--git-dir"]).ok().map(|p| {
        let pb = PathBuf::from(p);
        if pb.is_absolute() { pb } else { worktree.join(pb) }
    })
}

/// Remove orphaned per-worktree pseudo-refs (`REBASE_HEAD`, `CHERRY_PICK_HEAD`, `AUTO_MERGE`,
/// `MERGE_RR`) left when a sandboxed `git rebase --continue` cannot lock `<commonDir>/packed-refs`.
/// Preserves all files while any real rebase, merge, cherry-pick, or revert is active.
pub fn cleanup_stale_rebase_refs(worktree: &Path) -> Vec<String> {
    let Some(git_dir) = resolve_git_dir(worktree) else { return Vec::new(); };
    if !["REBASE_HEAD", "CHERRY_PICK_HEAD", "AUTO_MERGE", "MERGE_RR"].iter().any(|n| git_dir.join(n).is_file())
        || git_dir.join("rebase-merge").exists()
        || git_dir.join("rebase-apply").exists()
    {
        return Vec::new();
    }
    let mut removed = Vec::new();
    let mut pruned_rebase = false;
    let rebase_head = git_dir.join("REBASE_HEAD");
    if rebase_head.is_file() && std::fs::remove_file(&rebase_head).is_ok() {
        removed.push("REBASE_HEAD".to_owned());
        pruned_rebase = true;
    }
    if !["CHERRY_PICK_HEAD", "AUTO_MERGE", "MERGE_RR"].iter().any(|n| git_dir.join(n).is_file())
        || git_dir.join("MERGE_HEAD").exists()
        || git_dir.join("sequencer").exists()
        || git_dir.join("REVERT_HEAD").exists()
        || !matches!(git_ok(worktree, &["ls-files", "--unmerged"]), Ok(out) if out.is_empty())
    {
        return removed;
    }
    let cp = git_dir.join("CHERRY_PICK_HEAD");
    if cp.is_file() {
        let active_cp = !pruned_rebase
            && (git_dir.join("MERGE_MSG").exists()
                || !matches!(git(worktree, &["diff", "--cached", "--quiet"]), Ok(o) if o.ok));
        if active_cp || std::fs::remove_file(&cp).is_err() {
            return removed;
        }
        removed.push("CHERRY_PICK_HEAD".to_owned());
    }
    for name in ["AUTO_MERGE", "MERGE_RR"] {
        let p = git_dir.join(name);
        if p.is_file() && std::fs::remove_file(&p).is_ok() {
            removed.push(name.to_owned());
        }
    }
    removed
}

fn rebase_in_progress(worktree: &Path) -> bool {
    if resolve_oid(worktree, "REBASE_HEAD").is_ok() || resolve_oid(worktree, "MERGE_HEAD").is_ok() {
        return true;
    }
    for marker in ["rebase-merge", "rebase-apply"] {
        if let Ok(p) = git_ok(worktree, &["rev-parse", "--git-path", marker]) {
            let path = if Path::new(&p).is_absolute() { PathBuf::from(&p) } else { worktree.join(&p) };
            if path.exists() {
                return true;
            }
        }
    }
    false
}

fn pick_rebase_target(worktree: &Path, base_branch: &str) -> std::result::Result<(String, String), String> {
    let remote_oid = resolve_oid(worktree, &format!("refs/remotes/origin/{base_branch}")).ok();
    let local_oid = resolve_oid(worktree, &format!("refs/heads/{base_branch}")).ok();
    match (remote_oid, local_oid) {
        (Some(r), Some(l)) => {
            if r == l || is_ancestor(worktree, &r, &l) {
                Ok((base_branch.to_owned(), l))
            } else if merge_base(worktree, &l, &r).is_some() {
                Ok((format!("origin/{base_branch}"), r))
            } else {
                Ok((base_branch.to_owned(), l))
            }
        }
        (Some(r), None) => Ok((format!("origin/{base_branch}"), r)),
        (None, Some(l)) => Ok((base_branch.to_owned(), l)),
        (None, None) => resolve_oid(worktree, base_branch)
            .map(|oid| (base_branch.to_owned(), oid))
            .map_err(|e| e.to_string()),
    }
}

fn check_rebase_preconditions(worktree: &Path) -> std::result::Result<(), String> {
    if !worktree.is_dir() {
        return Err("Worktree folder does not exist.".into());
    }
    if rebase_in_progress(worktree) {
        return Err("A rebase or merge is already in progress in this worktree.".into());
    }
    match git_ok(worktree, &["status", "--porcelain", "--untracked-files=no"]) {
        Ok(s) if s.is_empty() => Ok(()),
        Ok(_) => Err("Worktree has uncommitted changes.".into()),
        Err(e) => Err(e.to_string()),
    }
}

fn abort_rebase_and_classify(worktree: &Path, target: String, fetch_note: Option<String>, out: &Out) -> HostRebaseOutcome {
    let conflicts: Vec<String> = git_ok(worktree, &["diff", "--name-only", "--diff-filter=U"])
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect();
    if rebase_in_progress(worktree) {
        let _ = git(worktree, &["rebase", "--abort"]);
    }
    let combined = format!("{}\n{}", out.stdout, out.stderr);
    if !conflicts.is_empty() || combined.contains("CONFLICT") || combined.contains("could not apply") {
        HostRebaseOutcome::Conflict { target, conflicts, fetch_note }
    } else {
        HostRebaseOutcome::Failed { target, reason: first_err_line(&out.stderr) }
    }
}

/// Host-side clean `git rebase` fast-path: fetches `origin/<base>` (bounded, offline-safe),
/// rebases cleanly onto `origin/<base>` (or local `<base>` when local is strictly ahead or no
/// remote exists) with `commit.gpgsign=false` (Hub signs at Land), and immediately runs
/// `git rebase --abort` on any textual conflict so zero stale `REBASE_HEAD` remains.
pub fn try_clean_rebase(
    worktree: &Path,
    base_branch: &str,
    current_base_oid: Option<&str>,
    timeout: Duration,
) -> HostRebaseOutcome {
    cleanup_stale_rebase_refs(worktree);
    if let Err(reason) = check_rebase_preconditions(worktree) {
        return HostRebaseOutcome::Failed { target: base_branch.to_owned(), reason };
    }
    let fetch_note = match fetch_base(worktree, base_branch, timeout) {
        Ok(()) | Err(FetchError::NoRemote | FetchError::NoBranch) => None,
        Err(FetchError::Failed(reason)) => Some(format!("Could not fetch origin/{base_branch} ({reason}); rebasing against existing refs.")),
    };
    let (target, target_oid) = match pick_rebase_target(worktree, base_branch) {
        Ok(pair) => pair,
        Err(reason) => return HostRebaseOutcome::Failed { target: base_branch.to_owned(), reason },
    };
    let old_head = match resolve_head_oid(worktree) {
        Ok(h) => h,
        Err(e) => return HostRebaseOutcome::Failed { target, reason: e.to_string() },
    };
    if target_oid == old_head || is_ancestor(worktree, &target_oid, &old_head) {
        let base_oid = repin_base_oid(worktree, base_branch, current_base_oid).unwrap_or(target_oid);
        return HostRebaseOutcome::AlreadyUpToDate { head: old_head, base_oid, target, fetch_note };
    }
    let id = configured_identity(worktree);
    let mut args: Vec<&str> = vec!["-c", "commit.gpgsign=false", "-c", "rerere.enabled=false"];
    if id.name.is_none() {
        args.extend(["-c", "user.name=Loom"]);
    }
    if id.email.is_none() {
        args.extend(["-c", "user.email=loom@localhost"]);
    }
    if target.starts_with('-') {
        return HostRebaseOutcome::Failed { target, reason: "invalid base ref name".into() };
    }
    // A fork point that is not in the target (the parent branch was squash-merged or rewritten):
    // replay only this branch's own commits, or the parent's commits come along and conflict.
    let fork = current_base_oid.filter(|b| !is_ancestor(worktree, b, &target_oid) && is_ancestor(worktree, b, &old_head));
    match fork {
        Some(fork) => args.extend(["rebase", "--onto", &target, fork]),
        None => args.extend(["rebase", &target]),
    }
    let out = match git(worktree, &args) {
        Ok(o) => o,
        Err(e) => return HostRebaseOutcome::Failed { target, reason: e.to_string() },
    };
    if out.ok && !rebase_in_progress(worktree) {
        let new_head = match resolve_head_oid(worktree) {
            Ok(h) => h,
            Err(e) => return HostRebaseOutcome::Failed { target, reason: e.to_string() },
        };
        let new_base_oid = repin_base_oid(worktree, base_branch, current_base_oid).unwrap_or(target_oid);
        return HostRebaseOutcome::Clean { old_head, new_head, new_base_oid, target, fetch_note };
    }
    abort_rebase_and_classify(worktree, target, fetch_note, &out)
}

/// Check whether merging `head` into `origin/<base>` (falling back to local `<base>`) would
/// conflict, without modifying any working tree or index. Returns `Some(base_oid)` on conflict,
/// or `None` when the merge is clean, `base` is already an ancestor of `head`, or `base` cannot
/// be resolved.
pub fn merge_conflict_with_base(worktree: &Path, base_branch: &str, head: &str) -> Option<String> {
    if base_branch.is_empty() || head.is_empty() {
        return None;
    }
    let remote_ref = format!("refs/remotes/origin/{base_branch}");
    let base_oid = resolve_oid(worktree, &remote_ref)
        .or_else(|_| resolve_oid(worktree, base_branch))
        .ok()?;
    if base_oid == head || is_ancestor(worktree, &base_oid, head) {
        return None;
    }
    // `git merge-tree --write-tree --name-only` exits 0 on clean merge and 1 on conflict (printing
    // the tree OID and conflicted file paths to stdout) without touching the working tree or index.
    let out = git(worktree, &["merge-tree", "--write-tree", "--name-only", &base_oid, head]).ok()?;
    (!out.ok && !out.stdout.trim().is_empty()).then_some(base_oid)
}

/// A command the user can paste into a terminal. Every argument is single-quoted.
pub fn merge_command(repo: &Path, base: &str, branch: &str) -> String {
    let r = sh_quote(&repo.to_string_lossy());
    format!("git -C {r} checkout {} && git -C {r} merge --no-ff {}", sh_quote(base), sh_quote(branch))
}

/// Why a bounded remote fetch did not update its tracking ref.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FetchError {
    /// The repository has no `origin` remote.
    NoRemote,
    /// The remote answered, but has no branch matching the requested ref.
    NoBranch,
    /// Network error, auth failure, timeout, or other git error.
    Failed(String),
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FetchError::NoRemote => write!(f, "no `origin` remote"),
            FetchError::NoBranch => write!(f, "remote branch not found"),
            FetchError::Failed(reason) => write!(f, "{reason}"),
        }
    }
}

fn first_err_line(s: &str) -> String {
    let line = s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("no details");
    line.strip_prefix("fatal: ")
        .or_else(|| line.strip_prefix("error: "))
        .unwrap_or(line)
        .chars()
        .take(160)
        .collect()
}

/// Validate a git branch or ref name from external data before passing it to `git` commands.
pub fn is_safe_ref_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('-') && !name.starts_with('/') && !name.ends_with('/') && !name.ends_with('.') && !name.contains("..") && !name.contains("@{") && !name.bytes().any(|b| b <= 0x20 || b == 0x7f || matches!(b, b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\'))
}

/// Bounded `git fetch <remote> <refspec>`: kills its whole process group (ssh, credential helpers)
/// after `timeout`, so an unreachable host never hangs worktree creation, rebase, or rebuild.
/// Updates only remote-tracking refs; never touches local branches or the working tree.
pub fn fetch_ref(repo: &Path, path: Option<&str>, remote: &str, refspec: &str, timeout: Duration) -> std::result::Result<(), FetchError> {
    use std::io::Read;
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo)
        .args(["-c", "core.hooksPath=/dev/null", "fetch", "--quiet", "--no-tags", "--no-write-fetch-head", remote, refspec])
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    if let Some(p) = path {
        cmd.env("PATH", p);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = loom_engine::proc::spawn_locked(&mut cmd).map_err(|e| FetchError::Failed(e.to_string()))?;
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Ok(None) => {
                #[cfg(unix)]
                {
                    // SAFETY: the child leads its own process group (`process_group(0)` above).
                    unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
                }
                #[cfg(not(unix))]
                {
                    let _ = child.kill();
                }
                let _ = child.wait();
                return Err(FetchError::Failed(format!("no answer in {} s", timeout.as_secs())));
            }
            Err(e) => return Err(FetchError::Failed(e.to_string())),
        }
    };
    let mut err = String::new();
    if let Some(mut e) = child.stderr.take() {
        let _ = e.read_to_string(&mut err);
    }
    if status.success() {
        Ok(())
    } else if err.contains("couldn't find remote ref") {
        Err(FetchError::NoBranch)
    } else {
        Err(FetchError::Failed(first_err_line(&err)))
    }
}

/// Bounded `git fetch origin +refs/heads/<base>:refs/remotes/origin/<base>`.
/// Returns [`FetchError::NoRemote`] immediately when the repository has no `origin` remote.
pub fn fetch_base(repo: &Path, base: &str, timeout: Duration) -> std::result::Result<(), FetchError> {
    let has_origin = git(repo, &["remote", "get-url", "origin"]).is_ok_and(|o| o.ok && !o.stdout.trim().is_empty());
    if !has_origin {
        return Err(FetchError::NoRemote);
    }
    let path = loom_engine::resolve::child_path_env();
    let refspec = format!("+refs/heads/{base}:refs/remotes/origin/{base}");
    fetch_ref(repo, Some(&path), "origin", &refspec, timeout)
}

/// True when `ancestor` is an ancestor of `descendant` (or the same commit).
pub fn is_ancestor(repo: &Path, ancestor: &str, descendant: &str) -> bool {
    git(repo, &["merge-base", "--is-ancestor", ancestor, descendant]).is_ok_and(|o| o.ok)
}

/// Common ancestor commit OID of `a` and `b`, or `None` if either ref is missing or histories are unrelated.
pub fn merge_base(repo: &Path, a: &str, b: &str) -> Option<String> {
    git_ok(repo, &["merge-base", a, b]).ok().filter(|s| !s.is_empty())
}

/// Fetch `origin/<base>` (bounded by `timeout`) and resolve the fresh base OID for a new worktree.
/// Returns `(oid, optional_offline_note)`:
/// - When `origin/<base>` is fetched and shares history with local `<base>`: prefers `origin/<base>`
///   when it is ahead or diverged, and keeps local `<base>` when local is strictly ahead.
/// - When there is no `origin` or no remote `<base>` (for example a local-only repo or a stacked
///   local branch): falls back quietly to local `<base>`.
/// - When the fetch fails or times out: falls back to local `<base>` with a calm note.
pub fn fresh_base_oid(repo: &Path, base: &str, timeout: Duration) -> Result<(String, Option<String>)> {
    match fetch_base(repo, base, timeout) {
        Ok(()) => {
            let remote_oid = resolve_oid(repo, &format!("refs/remotes/origin/{base}")).ok();
            let local_oid = resolve_oid(repo, &format!("refs/heads/{base}")).ok();
            let oid = match (remote_oid, local_oid) {
                (Some(r), Some(l)) => {
                    if r == l || is_ancestor(repo, &r, &l) {
                        l
                    } else if merge_base(repo, &l, &r).is_some() {
                        r
                    } else {
                        // Unrelated histories: stay on the local base branch.
                        l
                    }
                }
                (Some(r), None) => r,
                (None, Some(l)) => l,
                (None, None) => resolve_oid(repo, base)?,
            };
            Ok((oid, None))
        }
        Err(FetchError::NoRemote | FetchError::NoBranch) => Ok((resolve_oid(repo, base)?, None)),
        Err(FetchError::Failed(reason)) => {
            let oid = resolve_oid(repo, base).or_else(|_| resolve_oid(repo, &format!("refs/remotes/origin/{base}")))?;
            Ok((oid, Some(format!("Could not fetch origin/{base} ({reason}); forked from local {base}."))))
        }
    }
}

/// Compute an updated `base_oid` (`merge-base(HEAD, origin/<base>)`, falling back to local `<base>`)
/// after a rebase or merge of a newer base. Returns `Some(new_oid)` only when `base_oid` should move:
/// - Never pins to `HEAD` (an empty or already-merged branch keeps its prior `base_oid`).
/// - Never moves `base_oid` backwards on a branch stacked on an unmerged or squash-merged prerequisite.
pub fn repin_base_oid(worktree: &Path, base: &str, current_base_oid: Option<&str>) -> Option<String> {
    let head = resolve_head_oid(worktree).ok()?;
    let mb_remote = merge_base(worktree, "HEAD", &format!("refs/remotes/origin/{base}"));
    let mb_local = merge_base(worktree, "HEAD", &format!("refs/heads/{base}"));
    let new_base = match (mb_remote, mb_local) {
        (Some(r), Some(l)) => {
            if r != l && is_ancestor(worktree, &r, &l) {
                l
            } else {
                r
            }
        }
        (Some(r), None) => r,
        (None, Some(l)) => l,
        (None, None) => return None,
    };
    if new_base == head {
        return None;
    }
    if let Some(old) = current_base_oid {
        if old == new_base {
            return None;
        }
        if !is_ancestor(worktree, old, &new_base) && is_ancestor(worktree, old, &head) {
            return None;
        }
    }
    Some(new_base)
}

/// Outcome of fetching `origin/<base>` and fast-forwarding a clean local `<base>` checkout.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub enum BaseSync {
    /// Fast-forwarded `commits` commits from `origin/<base>`.
    FastForwarded { base: String, commits: usize },
    /// Local `<base>` already matches `origin/<base>`.
    UpToDate { base: String },
    /// Local `<base>` is `commits` commits ahead of `origin/<base>` (nothing to pull).
    LocalAhead { base: String, commits: usize },
    /// Local `<base>` and `origin/<base>` each have commits the other lacks.
    Diverged { base: String, ahead: usize, behind: usize },
    /// `origin/<base>` is `behind` commits ahead, but the checkout cannot fast-forward.
    Blocked { base: String, behind: usize, reason: String },
    /// The fetch failed or timed out.
    Offline { base: String, reason: String },
    /// Nothing to sync (no `origin` remote or no `origin/<base>`).
    Skipped { base: String, reason: String },
}

impl BaseSync {
    /// Plain one-sentence summary suitable for a toast or transcript note.
    pub fn summary(&self) -> String {
        let n = |k: usize| crate::words::plural(k, "commit");
        match self {
            BaseSync::FastForwarded { base, commits } => format!("Fast-forwarded local {base} by {} from origin/{base}.", n(*commits)),
            BaseSync::UpToDate { base } => format!("Local {base} is up to date with origin/{base}."),
            BaseSync::LocalAhead { base, commits } => format!("Local {base} is {} ahead of origin/{base}; left as-is.", n(*commits)),
            BaseSync::Diverged { base, ahead, behind } => format!("Local {base} diverged from origin/{base} ({ahead} local, {behind} remote); left as-is."),
            BaseSync::Blocked { base, behind, reason } => format!("Could not fast-forward local {base} ({} behind origin/{base}): {reason}", n(*behind)),
            BaseSync::Offline { base, reason } => format!("Could not fetch origin/{base}: {reason}."),
            BaseSync::Skipped { reason, .. } => reason.clone(),
        }
    }
}

/// Why `base` cannot be fast-forwarded in `repo`, if it cannot.
/// Unlike [`merge_blocker`], being on another branch (or a non-rebasing detached HEAD) in `repo`
/// is allowed as long as `base` is not checked out in another worktree; updating
/// `refs/heads/<base>` directly leaves the checked-out branch and working tree untouched.
pub fn fast_forward_blocker(repo: &Path, base: &str) -> Option<String> {
    match current_branch(repo) {
        Ok(ref b) if b == base => {
            if rebase_in_progress(repo) {
                return Some("A rebase or merge is in progress in the repository.".into());
            }
            return match git_ok(repo, &["status", "--porcelain", "--untracked-files=no"]) {
                Ok(s) if s.is_empty() => None,
                Ok(_) => Some("The repository has uncommitted changes.".into()),
                Err(e) => Some(e.to_string()),
            };
        }
        Ok(_) => {}
        Err(_) => {
            if rebase_in_progress(repo) {
                return Some("A rebase or merge is in progress in the repository.".into());
            }
        }
    }
    let here = canon(repo);
    match list_worktrees(repo) {
        Ok(wts) => {
            if let Some(wt) = wts.into_iter().find(|e| !e.prunable && e.branch.as_deref() == Some(base) && e.path != here) {
                return Some(format!("`{base}` is checked out in another worktree ({}).", wt.path.display()));
            }
            None
        }
        Err(e) => Some(e.to_string()),
    }
}

/// Outcome of attempting to fast-forward local `refs/heads/<base>` to `refs/remotes/origin/<base>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FastForwardError {
    /// Local `<base>` has commits not in `origin/<base>` (diverged).
    NotFastForward,
    /// Another git error occurred (for example a concurrent ref update or missing ref).
    Git(String),
}

/// Fast-forward local `<base>` to `refs/remotes/origin/<base>` after [`fast_forward_blocker`]
/// cleared `repo`. Uses `git merge --ff-only` when `repo` is currently on `<base>`, or an
/// ancestor check + compare-and-swap `git update-ref` when `repo` is on another branch (leaving
/// the checked-out branch and working tree untouched).
pub fn fast_forward_to_tracking(repo: &Path, base: &str) -> std::result::Result<(), FastForwardError> {
    let tracking = format!("refs/remotes/origin/{base}");
    let local_ref = format!("refs/heads/{base}");
    if matches!(current_branch(repo), Ok(ref b) if b == base) {
        return match git(repo, &["merge", "--ff-only", "--quiet", &tracking]) {
            Ok(o) if o.ok => Ok(()),
            Ok(o) => {
                let local_oid = resolve_oid(repo, &local_ref).ok();
                let remote_oid = resolve_oid(repo, &tracking).ok();
                if let (Some(l), Some(r)) = (local_oid, remote_oid)
                    && !is_ancestor(repo, &l, &r)
                {
                    Err(FastForwardError::NotFastForward)
                } else {
                    Err(FastForwardError::Git(first_err_line(&o.stderr)))
                }
            }
            Err(e) => Err(FastForwardError::Git(format!("{e:#}"))),
        };
    }
    let local_oid = resolve_oid(repo, &local_ref).map_err(|e| FastForwardError::Git(format!("{e:#}")))?;
    let remote_oid = resolve_oid(repo, &tracking).map_err(|e| FastForwardError::Git(format!("{e:#}")))?;
    if local_oid == remote_oid || is_ancestor(repo, &remote_oid, &local_oid) {
        return Ok(());
    }
    if !is_ancestor(repo, &local_oid, &remote_oid) {
        return Err(FastForwardError::NotFastForward);
    }
    let msg = format!("fast-forward to origin/{base}");
    match git(repo, &["update-ref", "-m", &msg, &local_ref, &remote_oid, &local_oid]) {
        Ok(o) if o.ok => Ok(()),
        Ok(o) => Err(FastForwardError::Git(first_err_line(&o.stderr))),
        Err(e) => Err(FastForwardError::Git(format!("{e:#}"))),
    }
}

/// Fetch `origin/<base>` and fast-forward the main checkout's local `<base>` when it is a clean
/// fast-forward (either checked out cleanly on `<base>`, or while checked out on another branch
/// as long as `<base>` is not checked out in another worktree). Never forces, resets, stashes, or
/// switches branches.
pub fn sync_base(repo: &Path, base: &str, timeout: Duration) -> BaseSync {
    let base_s = base.to_owned();
    match fetch_base(repo, base, timeout) {
        Ok(()) => {}
        Err(FetchError::NoRemote) => return BaseSync::Skipped { base: base_s, reason: "The repository has no `origin` remote.".into() },
        Err(FetchError::NoBranch) => return BaseSync::Skipped { base: base_s, reason: format!("origin has no branch `{base}`.") },
        Err(FetchError::Failed(reason)) => return BaseSync::Offline { base: base_s, reason },
    }
    let tracking = format!("refs/remotes/origin/{base}");
    let local_ref = format!("refs/heads/{base}");
    let Some((ahead, behind)) = git_ok(repo, &["rev-list", "--left-right", "--count", &format!("{local_ref}...{tracking}")]).ok().and_then(|s| {
        let mut it = s.split_whitespace().map(|v| v.parse::<usize>().ok());
        Some((it.next()??, it.next()??))
    }) else {
        return BaseSync::Skipped { base: base_s, reason: format!("Could not compare local `{base}` with origin/{base}.") };
    };
    match (ahead, behind) {
        (0, 0) => return BaseSync::UpToDate { base: base_s },
        (a, 0) => return BaseSync::LocalAhead { base: base_s, commits: a },
        (a, b) if a > 0 => return BaseSync::Diverged { base: base_s, ahead: a, behind: b },
        _ => {}
    }
    if let Some(why) = fast_forward_blocker(repo, base) {
        return BaseSync::Blocked { base: base_s, behind, reason: why };
    }
    match fast_forward_to_tracking(repo, base) {
        Ok(()) => BaseSync::FastForwarded { base: base_s, commits: behind },
        Err(FastForwardError::NotFastForward) => BaseSync::Blocked {
            base: base_s,
            behind,
            reason: format!("Local `{base}` could not fast-forward to origin/{base}."),
        },
        Err(FastForwardError::Git(reason)) => BaseSync::Blocked { base: base_s, behind, reason },
    }
}

/// One of the four safety checks gating `Move main to origin…` (D7).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct MoveBaseCheck {
    pub passed: bool,
    pub label: &'static str,
    pub detail: String,
}

/// Evaluation of all four safety checks for `Move main to origin…` (D7).
/// `eligible` is true only when every check passes and local `<base>` has at least one redundant
/// Loom merge commit while behind `origin/<base>`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct MoveBaseEligibility {
    pub eligible: bool,
    pub local_oid: String,
    pub remote_oid: String,
    pub local_commits: usize,
    pub behind: usize,
    pub checks: [MoveBaseCheck; 4],
    pub reason: Option<String>,
}

/// Outcome of `Move main to origin…` (D7).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub enum MoveBaseOutcome {
    /// Local `<base>` moved to `origin/<base>` with a backup ref saved for Undo.
    Moved { base: String, from: String, to: String, backup_ref: String },
    /// One of the four safety checks failed or refs moved since preview; nothing changed.
    Refused { base: String, reason: String },
    /// Git command failed; nothing changed.
    Failed { base: String, reason: String },
}

impl MoveBaseOutcome {
    pub fn summary(&self) -> String {
        match self {
            MoveBaseOutcome::Moved { base, to, .. } => {
                let short = &to[..to.len().min(7)];
                format!("Moved local {base} to origin/{base} ({short}). Backup saved.")
            }
            MoveBaseOutcome::Refused { base, reason } => format!("Did not move local {base}: {reason}"),
            MoveBaseOutcome::Failed { base, reason } => format!("Could not move local {base}: {reason}"),
        }
    }
}

/// Local `<base>` commits not yet on `origin/<base>` (purely local ref comparison, no network).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct BaseAhead {
    pub repo: String,
    pub base: String,
    pub ahead: usize,
    pub behind: usize,
    /// Present when `ahead > 0 && behind > 0`: four-check D7 eligibility for `Move <base> to origin…`.
    pub move_to_origin: Option<MoveBaseEligibility>,
}

/// Resolve a repository's base branch without falling back to an arbitrary checked-out feature
/// branch: uses `configured` when non-empty, else `origin/HEAD`'s target, else `main` or `master`
/// if present locally. Returns `None` when no base branch can be identified safely.
pub fn resolve_base_branch(repo: &Path, configured: &str) -> Option<String> {
    let trimmed = configured.trim();
    if !trimmed.is_empty() {
        return Some(trimmed.to_owned());
    }
    if let Ok(sym) = git_ok(repo, &["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"])
        && let Some(branch) = sym.strip_prefix("origin/")
        && !branch.is_empty()
    {
        return Some(branch.to_owned());
    }
    for candidate in ["main", "master"] {
        if resolve_oid(repo, &format!("refs/heads/{candidate}")).is_ok() {
            return Some(candidate.to_owned());
        }
    }
    None
}

/// Compare local `refs/heads/<base>` against `refs/remotes/origin/<base>` without touching the
/// network. Returns `Some((ahead, behind))` when `ahead > 0`, or `None` when up to date, behind
/// only, or no `origin/<base>` tracking ref exists.
pub fn base_ahead(repo: &Path, base: &str) -> Option<(usize, usize)> {
    let tracking = format!("refs/remotes/origin/{base}");
    let local_ref = format!("refs/heads/{base}");
    let (ahead, behind) = git_ok(repo, &["rev-list", "--left-right", "--count", &format!("{local_ref}...{tracking}")]).ok().and_then(|s| {
        let mut it = s.split_whitespace().map(|v| v.parse::<usize>().ok());
        Some((it.next()??, it.next()??))
    })?;
    (ahead > 0).then_some((ahead, behind))
}

/// Outcome of pushing a local base branch to `origin/<base>` (strictly fast-forward; never forces).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub enum PushBaseOutcome {
    /// Pushed `commits` local commits to `origin/<base>`.
    Pushed { base: String, commits: usize },
    /// `origin/<base>` already matches local `<base>`.
    UpToDate { base: String },
    /// `origin/<base>` has commits local `<base>` lacks; Loom never force-pushes `<base>`.
    NonFastForward { base: String, detail: String },
    /// Push failed for another reason (network, auth, hook, missing remote, or timeout).
    Failed { base: String, reason: String },
}

impl PushBaseOutcome {
    /// Plain one-sentence summary suitable for a toast or banner.
    pub fn summary(&self) -> String {
        let n = |k: usize| crate::words::plural(k, "commit");
        match self {
            PushBaseOutcome::Pushed { base, commits } => format!("Pushed {} to origin/{base}.", n(*commits)),
            PushBaseOutcome::UpToDate { base } => format!("origin/{base} is already up to date."),
            PushBaseOutcome::NonFastForward { base, .. } => format!(
                "Push to origin/{base} was rejected (non-fast-forward): origin/{base} has newer commits. Loom never force-pushes {base}. Run `git pull --rebase origin {base}` in the repo checkout, then push again."
            ),
            PushBaseOutcome::Failed { base, reason } => format!("Could not push {base} to origin: {reason}"),
        }
    }
}

fn wait_child_with_timeout(child: &mut std::process::Child, timeout: Duration) -> Result<std::process::ExitStatus, String> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(s)) => return Ok(s),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Ok(None) => {
                #[cfg(unix)]
                // SAFETY: the child leads its own process group (`process_group(0)`).
                unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
                #[cfg(not(unix))]
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("no answer in {} s", timeout.as_secs()));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Push local `<base>` to `origin/<base>` without forcing. If the push is rejected as
/// non-fast-forward, fetches `origin/<base>` (best-effort) and returns
/// [`PushBaseOutcome::NonFastForward`] with clean recovery guidance.
pub fn push_base(repo: &Path, base: &str, timeout: Duration) -> PushBaseOutcome {
    let base_s = base.to_owned();
    let has_origin = git(repo, &["remote", "get-url", "origin"]).is_ok_and(|o| o.ok && !o.stdout.trim().is_empty());
    if !has_origin {
        return PushBaseOutcome::Failed { base: base_s, reason: "The repository has no `origin` remote.".into() };
    }
    let ahead_before = base_ahead(repo, base).map_or(0, |(a, _)| a);
    let path = loom_engine::resolve::child_path_env();
    let refspec = format!("refs/heads/{base}:refs/heads/{base}");
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo)
        .args(["push", "origin", &refspec])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("PATH", &path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = match loom_engine::proc::spawn_locked(&mut cmd) {
        Ok(c) => c,
        Err(e) => return PushBaseOutcome::Failed { base: base_s, reason: e.to_string() },
    };
    let status = match wait_child_with_timeout(&mut child, timeout) {
        Ok(s) => s,
        Err(reason) => return PushBaseOutcome::Failed { base: base_s, reason },
    };
    let mut err = String::new();
    if let Some(mut e) = child.stderr.take() {
        use std::io::Read;
        let _ = e.read_to_string(&mut err);
    }
    if status.success() {
        return if err.contains("Everything up-to-date") {
            PushBaseOutcome::UpToDate { base: base_s }
        } else {
            PushBaseOutcome::Pushed { base: base_s, commits: ahead_before.max(1) }
        };
    }
    let lower = err.to_ascii_lowercase();
    let is_nff = lower.contains("non-fast-forward")
        || lower.contains("fetch first")
        || lower.contains("[rejected]")
        || lower.contains("updates were rejected");
    let detail = crate::pr::push_error_line(&err);
    if is_nff {
        let _ = fetch_base(repo, base, timeout);
        PushBaseOutcome::NonFastForward { base: base_s, detail }
    } else {
        PushBaseOutcome::Failed { base: base_s, reason: detail }
    }
}

struct LocalCommit<'a> {
    oid: &'a str,
    parents: Vec<&'a str>,
    author: &'a str,
    committer: &'a str,
    tree: &'a str,
}

fn parse_local_commits(raw: &str) -> Vec<LocalCommit<'_>> {
    raw.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|line| {
            let mut parts = line.split('\x1f');
            let oid = parts.next()?;
            let parents: Vec<&str> = parts.next()?.split_whitespace().collect();
            Some(LocalCommit { oid, parents, author: parts.next()?, committer: parts.next()?, tree: parts.next()? })
        })
        .collect()
}

fn check_only_loom_merges(base: &str, commits: &[LocalCommit<'_>]) -> MoveBaseCheck {
    const LABEL: &str = "Only Loom merge commits";
    if commits.is_empty() {
        return MoveBaseCheck { passed: false, label: LABEL, detail: format!("No local-only commits on `{base}`.") };
    }
    if let Some(c) = commits.iter().find(|c| c.parents.len() != 2 || c.author != "Loom <loom@localhost>" || c.committer != "Loom <loom@localhost>") {
        let short = &c.oid[..c.oid.len().min(7)];
        let detail = if c.parents.len() != 2 {
            format!("Commit {short} is not a 2-parent merge.")
        } else {
            format!("Commit {short} was written by {} / {}, not Loom.", c.author, c.committer)
        };
        return MoveBaseCheck { passed: false, label: LABEL, detail };
    }
    MoveBaseCheck { passed: true, label: LABEL, detail: format!("All {} are Loom merges.", crate::words::plural(commits.len(), "local commit")) }
}

fn check_merge_parents_in_origin(repo: &Path, base: &str, tracking: &str, commits: &[LocalCommit<'_>], loom_ok: bool) -> MoveBaseCheck {
    const LABEL: &str = "All merge parents in origin";
    if commits.is_empty() || !loom_ok {
        return MoveBaseCheck { passed: false, label: LABEL, detail: "Requires only Loom merge commits first.".into() };
    }
    let local_oids: std::collections::HashSet<&str> = commits.iter().map(|c| c.oid).collect();
    if let Some((oid, missing)) = commits.iter().find_map(|c| {
        c.parents.iter().find(|p| !local_oids.contains(*p) && !is_ancestor(repo, p, tracking)).map(|p| (c.oid, *p))
    }) {
        let s_oid = &oid[..oid.len().min(7)];
        let s_p = &missing[..missing.len().min(7)];
        return MoveBaseCheck { passed: false, label: LABEL, detail: format!("Parent {s_p} of {s_oid} is not in origin/{base}.") };
    }
    MoveBaseCheck { passed: true, label: LABEL, detail: format!("Every merge parent is already reachable from origin/{base}.") }
}

fn check_clean_merge_trees(repo: &Path, commits: &[LocalCommit<'_>], loom_ok: bool) -> MoveBaseCheck {
    const LABEL: &str = "Zero hand edits in merge trees";
    if commits.is_empty() || !loom_ok {
        return MoveBaseCheck { passed: false, label: LABEL, detail: "Requires only Loom merge commits first.".into() };
    }
    for c in commits {
        let short = &c.oid[..c.oid.len().min(7)];
        match git(repo, &["merge-tree", "--write-tree", c.parents[0], c.parents[1]]) {
            Ok(o) if o.ok => {
                if o.stdout.lines().next().unwrap_or("").trim() != c.tree {
                    return MoveBaseCheck { passed: false, label: LABEL, detail: format!("Merge {short} tree differs from clean merge-tree (contains hand edits).") };
                }
            }
            _ => {
                return MoveBaseCheck { passed: false, label: LABEL, detail: format!("Merge {short} does not cleanly merge its two parents (contains conflict resolution).") };
            }
        }
    }
    MoveBaseCheck { passed: true, label: LABEL, detail: "Every merge tree matches clean `git merge-tree --write-tree`.".into() }
}

/// Evaluate the four D7 safety checks for `Move <base> to origin…`:
/// 1. Main checkout is clean and on `<base>`.
/// 2. Every local-only commit is a 2-parent merge authored and committed by `Loom <loom@localhost>`.
/// 3. Both parents of each local-only merge are already in `origin/<base>`.
/// 4. Each merge's tree equals `git merge-tree --write-tree` of its two parents (zero hand edits).
pub fn check_move_base_to_origin(repo: &Path, base: &str) -> MoveBaseEligibility {
    let tracking = format!("refs/remotes/origin/{base}");
    let local_ref = format!("refs/heads/{base}");
    let local_oid = resolve_oid(repo, &local_ref).unwrap_or_default();
    let remote_oid = resolve_oid(repo, &tracking).unwrap_or_default();
    let (ahead, behind) = base_ahead(repo, base).unwrap_or((0, 0));

    let c1 = match merge_blocker(repo, base) {
        None => MoveBaseCheck { passed: true, label: "Clean checkout on base branch", detail: format!("Checkout is clean and on `{base}`.") },
        Some(detail) => MoveBaseCheck { passed: false, label: "Clean checkout on base branch", detail },
    };
    let raw = if local_oid.is_empty() || remote_oid.is_empty() {
        String::new()
    } else {
        let range = format!("{tracking}..{local_ref}");
        git_ok(repo, &["log", "--format=%H%x1f%P%x1f%an <%ae>%x1f%cn <%ce>%x1f%T", &range]).unwrap_or_default()
    };
    let commits = parse_local_commits(&raw);
    let c2 = check_only_loom_merges(base, &commits);
    let c3 = check_merge_parents_in_origin(repo, base, &tracking, &commits, c2.passed);
    let c4 = check_clean_merge_trees(repo, &commits, c2.passed);

    let checks = [c1, c2, c3, c4];
    let reason = checks.iter().find(|c| !c.passed).map(|c| c.detail.clone());
    MoveBaseEligibility { eligible: reason.is_none() && ahead > 0, local_oid, remote_oid, local_commits: ahead, behind, checks, reason }
}

/// Move local `<base>` to `origin/<base>` after re-verifying all four D7 safety checks and exact
/// OID pins (`expected_local`, `expected_remote`). Saves a backup ref for Undo.
pub fn move_base_to_origin(repo: &Path, base: &str, expected_local: &str, expected_remote: &str, now: i64) -> MoveBaseOutcome {
    let base_s = base.to_owned();
    let elig = check_move_base_to_origin(repo, base);
    if !elig.eligible {
        return MoveBaseOutcome::Refused {
            base: base_s,
            reason: elig.reason.unwrap_or_else(|| "Safety checks did not pass.".into()),
        };
    }
    if elig.local_oid != expected_local || elig.remote_oid != expected_remote {
        return MoveBaseOutcome::Refused {
            base: base_s,
            reason: format!("Local `{base}` or origin/{base} moved since preview; refresh before moving."),
        };
    }
    let backup_ref = format!("refs/loom/backup/{base}-{now}");
    match git(repo, &["update-ref", &backup_ref, expected_local]) {
        Ok(o) if o.ok => {}
        Ok(o) => return MoveBaseOutcome::Failed { base: base_s, reason: format!("Could not save backup ref: {}", first_err_line(&o.stderr)) },
        Err(e) => return MoveBaseOutcome::Failed { base: base_s, reason: format!("Could not save backup ref: {e:#}") },
    }
    // Safe two-tree merge first: refuses without discarding local edits if the checkout became dirty.
    match git(repo, &["read-tree", "-m", "-u", expected_local, expected_remote]) {
        Ok(o) if o.ok => {}
        Ok(o) => {
            let _ = git(repo, &["update-ref", "-d", &backup_ref]);
            return MoveBaseOutcome::Refused { base: base_s, reason: format!("Checkout changed before move; nothing lost: {}", first_err_line(&o.stderr)) };
        }
        Err(e) => {
            let _ = git(repo, &["update-ref", "-d", &backup_ref]);
            return MoveBaseOutcome::Failed { base: base_s, reason: format!("{e:#}") };
        }
    }
    // Atomic compare-and-swap on refs/heads/<base>: refuses if anything moved <base> concurrently.
    let local_ref = format!("refs/heads/{base}");
    match git(repo, &["update-ref", &local_ref, expected_remote, expected_local]) {
        Ok(o) if o.ok => MoveBaseOutcome::Moved {
            base: base_s,
            from: expected_local.to_owned(),
            to: expected_remote.to_owned(),
            backup_ref,
        },
        Ok(o) => {
            let _ = git(repo, &["read-tree", "-m", "-u", expected_remote, expected_local]);
            let _ = git(repo, &["update-ref", "-d", &backup_ref]);
            MoveBaseOutcome::Refused { base: base_s, reason: format!("Local `{base}` moved concurrently: {}", first_err_line(&o.stderr)) }
        }
        Err(e) => {
            let _ = git(repo, &["read-tree", "-m", "-u", expected_remote, expected_local]);
            let _ = git(repo, &["update-ref", "-d", &backup_ref]);
            MoveBaseOutcome::Failed { base: base_s, reason: format!("{e:#}") }
        }
    }
}

/// Undo a prior `move_base_to_origin` by resetting a clean checkout on `<base>` back to its saved
/// backup ref, only if local `<base>` still sits at `expected_current` (refusing if newer commits
/// or merges arrived on `<base>` during the Undo window).
pub fn restore_base_backup(repo: &Path, base: &str, backup_ref: &str, expected_current: &str) -> Result<()> {
    if let Some(why) = merge_blocker(repo, base) {
        bail!("{why}");
    }
    let current = resolve_oid(repo, &format!("refs/heads/{base}"))?;
    if current != expected_current {
        let s_cur = &current[..current.len().min(7)];
        let s_exp = &expected_current[..expected_current.len().min(7)];
        bail!("Local `{base}` moved to {s_cur} since the move (expected {s_exp}); refusing Undo so newer commits are not lost.");
    }
    let oid = resolve_oid(repo, backup_ref).with_context(|| format!("backup ref {backup_ref} not found"))?;
    // Safe two-tree merge first: refuses without discarding local edits if the checkout became dirty.
    let rt = git(repo, &["read-tree", "-m", "-u", expected_current, &oid])?;
    if !rt.ok {
        bail!("Checkout changed before Undo; nothing lost: {}", first_err_line(&rt.stderr));
    }
    let local_ref = format!("refs/heads/{base}");
    let cas = git(repo, &["update-ref", &local_ref, &oid, expected_current])?;
    if !cas.ok {
        let _ = git(repo, &["read-tree", "-m", "-u", &oid, expected_current]);
        bail!("Local `{base}` moved concurrently: {}", first_err_line(&cas.stderr));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::store::temp_home;
    use std::fs;

    fn test_git(dir: &Path, args: &[&str]) -> Out {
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
        Out { ok: out.status.success(), stdout: String::from_utf8_lossy(&out.stdout).into_owned(), stderr: String::from_utf8_lossy(&out.stderr).into_owned() }
    }

    pub(crate) fn init_repo(dir: &Path) {
        fs::create_dir_all(dir).unwrap();
        let run = |args: &[&str]| assert!(test_git(dir, args).ok, "git {args:?}");
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "user.name", "Test"]);
        run(&["config", "user.email", "test@example.invalid"]);
        run(&["config", "commit.gpgsign", "false"]);
        fs::write(dir.join("README.md"), "hello\n").unwrap();
        run(&["add", "-A"]);
        run(&["commit", "-q", "-m", "init"]);
    }

    fn commit(dir: &Path, file: &str, content: &str, msg: &str) {
        fs::write(dir.join(file), content).unwrap();
        assert!(test_git(dir, &["add", "-A"]).ok);
        assert!(test_git(dir, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", msg]).ok);
    }

    /// `git worktree add -b <branch> <path> <base_oid>`: hooks off, serialized, never forced.
    pub(crate) fn worktree_add(repo: &Path, branch: &str, path: &Path, base_oid: &str) -> Result<()> {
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

    #[test]
    fn newly_skipped_old_tests_are_found_and_new_test_files_are_not() {
        let home = temp_home("git-silenced");
        let repo = home.join("repo");
        init_repo(&repo);
        fs::create_dir_all(repo.join("tests")).unwrap();
        commit(&repo, "tests/api.rs", "#[test]\nfn works() {}\n", "tests");
        commit(&repo, "test_calc.py", "def test_add():\n    pass\n", "py");
        let base = resolve_oid(&repo, "main").unwrap();
        let wt = home.join("wt/a");
        worktree_add(&repo, "loom/a", &wt, &base).unwrap();
        assert!(silenced_tests(&wt, &base).is_empty(), "no changes, nothing found");
        // Committed: a skip marker added to an old Rust test.
        commit(&wt, "tests/api.rs", "#[test]\n#[ignore]\nfn works() {}\n", "skip");
        // Uncommitted: an xfail added to an old Python test, and a new file that skips on purpose.
        fs::write(wt.join("test_calc.py"), "import pytest\n@pytest.mark.xfail\ndef test_add():\n    pass\n").unwrap();
        fs::write(wt.join("tests/new_case.rs"), "#[test]\n#[ignore]\nfn later() {}\n").unwrap();
        // A non-test file mentioning skip is ignored.
        commit(&wt, "README.md", "hello\nuse .skip( to skip\n", "docs");
        let found = silenced_tests(&wt, &base);
        assert_eq!(found, vec!["test_calc.py: @pytest.mark.xfail".to_owned(), "tests/api.rs: #[ignore]".to_owned()], "{found:?}");
    }

    /// [`silenced_tests`] as it was with one `git diff` per file: the reference for the tests below.
    fn silenced_by_file(worktree: &Path, base_oid: &str) -> Vec<String> {
        let names = git_ok(worktree, &["diff", "--diff-filter=M", "--name-only", "--no-renames", base_oid]).unwrap_or_default();
        let mut out = Vec::new();
        for f in names.lines().filter(|f| crate::advisor::is_test_path(f)) {
            let patch = git_ok(worktree, &["diff", "--no-color", "--no-ext-diff", "-U0", base_oid, "--", f]).unwrap_or_default();
            let hits = patch.lines().filter(|l| l.starts_with('+') && !l.starts_with("+++")).filter_map(silencing_line);
            out.extend(hits.take(5).map(|l| format!("{f}: {l}")));
            if out.len() >= 20 {
                out.truncate(20);
                break;
            }
        }
        out
    }

    fn put(path: &Path, content: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn commit_all(dir: &Path) {
        assert!(test_git(dir, &["add", "-A"]).ok);
        assert!(test_git(dir, &["commit", "-q", "--allow-empty", "-m", "c"]).ok);
    }

    /// The same result, and from the one diff alone when `alone`.
    fn assert_same_silenced(dir: &Path, base: &str, alone: bool, what: &str) -> Vec<String> {
        let want = silenced_by_file(dir, base);
        assert_eq!(silenced_tests(dir, base), want, "{what}");
        assert_eq!(silenced_in_one_diff(dir, base), alone.then(|| want.clone()), "one diff, {what}");
        want
    }

    #[test]
    fn one_diff_finds_the_same_skips_as_one_diff_per_file() {
        use std::os::unix::fs::PermissionsExt;
        const PATHS: [&str; 24] = [
            "tests/a.rs", "tests/b c.rs", "tests/ d_test.py", "tests/\u{e9}t\u{e9}.rs", "src/tests/\u{fc}.rs", "tests/q\"uote.rs", "src/tests/tab\tx.rs", "tests/back\\slash.rs",
            "tests/[id].test.ts", "tests/i.test.ts", "tests/*.rs", ":x_test.py", "a b/tests/x.rs", "b/tests/x.rs", "SPEC/Up.rb", "app/FooTest.java",
            "app/BarSpecs.swift", "x/foo-spec.js", "conftest.py", "src/lib.rs", "src/latest.ts", "docs/test_plan.md", "aspect/x.rs", "zz_test.go",
        ];
        const LINES: [&str; 16] = [
            "#[ignore]", "  it.skip('a')", "@pytest.mark.xfail", "++ b/tests/fake.rs xit(", "+xit('plus')", "-- a/tests/fake.rs", "diff --git a/tests/x.rs b/tests/x.rs", "@@ -1 +1 @@ .skip(",
            "Subproject commit 0 @skip", "plain", "other", "", "\tt.Skip(\"\u{e9}\")\r", "a\rb.skip(", "xdescribe(", "end",
        ];
        const CONFIG: [(&str, &str); 16] = [
            ("diff.noprefix", "true"), ("diff.mnemonicPrefix", "true"), ("diff.external", "false"), ("color.ui", "always"), ("color.diff", "always"), ("diff.renames", "copies"),
            ("core.quotePath", "false"), ("diff.submodule", "log"), ("diff.submodule", "diff"), ("diff.interHunkContext", "9"), ("diff.context", "7"), ("core.autocrlf", "true"),
            ("diff.srcPrefix", "x/"), ("diff.dstPrefix", "y/"), ("diff.algorithm", "histogram"), ("diff.orderFile", ".order"),
        ];
        let home = temp_home("git-silenced-random");
        let mut found = 0;
        for seed in 1..=24u64 {
            let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let mut roll = |n: usize| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state % n as u64) as usize
            };
            let repo = home.join(format!("r{seed}"));
            init_repo(&repo);
            fs::write(repo.join(".order"), "z*\n*c.rs\n").unwrap();
            let mut live: Vec<String> = PATHS.iter().filter(|_| roll(4) > 0).map(|p| (*p).to_owned()).collect();
            for p in &live {
                let body: Vec<&str> = (0..roll(12)).map(|_| LINES[roll(LINES.len())]).collect();
                put(&repo.join(p), body.join("\n").as_bytes());
            }
            commit_all(&repo);
            let base = resolve_oid(&repo, "main").unwrap();
            for _ in 0..roll(4) {
                let (k, v) = CONFIG[roll(CONFIG.len())];
                assert!(test_git(&repo, &["config", k, v]).ok);
            }
            for step in 0..3 {
                for (i, name) in live.iter_mut().enumerate() {
                    let p = repo.join(&*name);
                    let mut body = fs::read(&p).unwrap_or_default();
                    // A glob name whose own diff has no text (mode, binary) still reported the lines of
                    // files the glob matches. That is not kept.
                    let glob = name.contains(['*', '[']);
                    match roll(12) {
                        2 | 3 if glob => {}
                        0 => drop(fs::remove_file(&p)),
                        1 => {
                            let to = format!("tests/moved{step}_{i}.rs");
                            if fs::rename(&p, repo.join(&to)).is_ok() { *name = to; }
                        }
                        2 if p.is_file() => fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap(),
                        3 => put(&p, b"\0binary .skip("),
                        4 => {
                            let _ = fs::remove_file(&p);
                            std::os::unix::fs::symlink("it.skip(", &p).unwrap();
                        }
                        5 => put(&p, b""),
                        6 => put(&p, String::from_utf8_lossy(&body).replace('\n', "\r\n").as_bytes()),
                        7 => {
                            body.extend_from_slice(b"\xff\xfe xit(\n");
                            put(&p, &body);
                        }
                        8 | 9 => {}
                        _ if p.is_symlink() => {}
                        _ => {
                            let mut lines: Vec<&[u8]> = body.split(|b| *b == b'\n').collect();
                            for _ in 0..=roll(9) { lines.insert(roll(lines.len() + 1), LINES[roll(LINES.len())].as_bytes()); }
                            put(&p, &lines.join(&b'\n'));
                        }
                    }
                }
                put(&repo.join(format!("tests/new{step}.rs")), b"#[ignore]\n");
                match roll(3) {
                    0 => commit_all(&repo),
                    1 => assert!(test_git(&repo, &["add", "-A"]).ok),
                    _ => {}
                }
                found += assert_same_silenced(&repo, &base, true, &format!("seed {seed} step {step}")).len();
            }
        }
        assert!(found > 150, "the random repositories must hold skips: {found}");
        let _ = fs::remove_dir_all(home);
    }

    #[test]
    fn skips_are_the_same_for_submodules_conflicts_failures_and_huge_diffs() {
        let home = temp_home("git-silenced-odd");
        let repo = home.join("repo");
        init_repo(&repo);
        // Submodules, one with a test name, under each `diff.submodule` format.
        for sub in ["test_sub", "vendor"] {
            init_repo(&repo.join(sub));
            commit(&repo.join(sub), "a_test.py", "a\n", "a");
        }
        commit(&repo, "test_z.rs", "a\n", "base");
        let base = resolve_oid(&repo, "main").unwrap();
        for sub in ["test_sub", "vendor"] { commit(&repo.join(sub), "a_test.py", "a\n@skip in\n", "@skip message"); }
        commit(&repo, "test_z.rs", "a\n#[ignore]\n", "skip");
        for (format, n) in [("short", 1), ("log", 1), ("diff", 2)] {
            assert!(test_git(&repo, &["config", "diff.submodule", format]).ok);
            assert_eq!(assert_same_silenced(&repo, &base, true, format).len(), n, "{format}");
            put(&repo.join("test_sub/a_test.py"), b"dirty .skip(\n");
            assert_same_silenced(&repo, &base, true, &format!("dirty, {format}"));
            put(&repo.join("test_sub/a_test.py"), b"a\n@skip in\n");
        }
        // A conflict in the index and in the file.
        assert!(test_git(&repo, &["checkout", "-q", "-b", "side", &base]).ok);
        commit(&repo, "test_z.rs", "b xit(\n", "side");
        assert!(!test_git(&repo, &["merge", "-q", "main"]).ok, "the merge must conflict");
        assert_same_silenced(&repo, &base, true, "conflict");
        assert!(test_git(&repo, &["reset", "-q", "--hard"]).ok);
        // A file git cannot show ends the one diff: the others are still found.
        put(&repo.join(".gitattributes"), b"*.bin diff=bad\n");
        for f in ["tests/a.rs", "tests/b.bin", "tests/c.rs"] { put(&repo.join(f), b"a\n"); }
        commit_all(&repo);
        let base = resolve_oid(&repo, "HEAD").unwrap();
        for f in ["tests/a.rs", "tests/b.bin", "tests/c.rs"] { put(&repo.join(f), b"a\nxit(\n"); }
        assert!(test_git(&repo, &["config", "diff.bad.textconv", "false"]).ok);
        assert_eq!(assert_same_silenced(&repo, &base, false, "failing textconv").len(), 2);
        assert!(assert_same_silenced(&repo, "no-such-commit", false, "bad base").is_empty());
        // Past both caps, with far more diff left than a pipe holds.
        for i in 0..12 { put(&repo.join(format!("tests/big{i:02}.rs")), b"a\n"); }
        commit_all(&repo);
        let base = resolve_oid(&repo, "HEAD").unwrap();
        for i in 0..12 { put(&repo.join(format!("tests/big{i:02}.rs")), "    #[ignore] // one more line\n".repeat(20_000).as_bytes()); }
        assert_eq!(assert_same_silenced(&repo, &base, true, "huge").len(), 20);
        let _ = fs::remove_dir_all(home);
    }

    /// `LOOM_BENCH_WT` is a worktree with changed tests on top of `main`. Runs are interleaved.
    #[test]
    #[ignore = "bench: set LOOM_BENCH_WT"]
    fn bench_silenced_tests() {
        let wt = PathBuf::from(std::env::var_os("LOOM_BENCH_WT").unwrap());
        let base = resolve_oid(&wt, "main").unwrap();
        assert_eq!(silenced_tests(&wt, &base), silenced_by_file(&wt, &base));
        let mut ms = [Vec::new(), Vec::new()];
        for _ in 0..9 {
            for (f, ms) in [silenced_by_file, silenced_tests].into_iter().zip(&mut ms) {
                let t = Instant::now();
                std::hint::black_box(f(&wt, &base));
                ms.push(t.elapsed().as_secs_f64() * 1e3);
            }
        }
        for (name, ms) in ["per file", "one diff"].iter().zip(&mut ms) {
            ms.sort_by(f64::total_cmp);
            println!("{name}: median {:.1} ms, min {:.1} ms", ms[4], ms[0]);
        }
    }

    #[test]
    fn test_paths_and_markers_are_recognised() {
        for p in [
            "tests/a.rs",
            "src/foo_test.go",
            "pkg/test_x.py",
            "web/app.test.tsx",
            "web/app.spec.ts",
            "spec/models/user_spec.rb",
            "conftest.py",
            "a/__tests__/b.js",
            "a/__specs__/b.js",
            "Sources/FooTests.swift",
            "src/BarTest.java",
            "MyAppTests/Login.swift",
            r"tests\win_case.rs",
        ] {
            assert!(crate::advisor::is_test_path(p), "{p}");
            let lower = p.to_ascii_lowercase();
            assert!(lower.contains("test") || lower.contains("spec"), "{p}: the pathspecs of `silenced_in_one_diff` miss it");
        }
        for p in ["src/lib.rs", "README.md", "src/testing.rs", "tests", "docs/test_plan.md"] {
            assert!(!crate::advisor::is_test_path(p), "{p}");
        }
        let patch = "+++ b/x\n+  it.skip('a', () => {})\n+xit('b')\n+    t.Skip(\"flaky\")\n+  @Disabled\n+    self.skipTest = 1\n- @pytest.mark.skip\n+describe('ok')\n";
        assert_eq!(patch.lines().filter_map(silencing_line).collect::<Vec<_>>(), vec!["it.skip('a', () => {})", "xit('b')", "t.Skip(\"flaky\")", "@Disabled"]);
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

    /// [`diff`] as it was: one process per untracked file, 200 at most, names read line by line.
    fn old_diff(worktree: &Path, base_oid: &str) -> String {
        let mut out = git(worktree, &["diff", "--no-color", "--no-ext-diff", base_oid]).unwrap().stdout;
        let untracked = git_ok(worktree, &["ls-files", "--others", "--exclude-standard"]).unwrap_or_default();
        for f in untracked.lines().filter(|l| !l.is_empty()).take(200) {
            if let Ok(o) = git(worktree, &["diff", "--no-color", "--no-ext-diff", "--no-index", "--", "/dev/null", f]) {
                out.push_str(&o.stdout);
            }
        }
        out
    }

    fn sections(diff: &str) -> Vec<String> {
        format!("\n{diff}").split("\ndiff --git ").skip(1).map(|s| s.trim_end_matches('\n').to_owned()).collect()
    }

    /// Every path under `dir` with its size, mode and change time. A shared index has no time
    /// here: git renews it on every read of a split index, as it did before.
    fn listing(dir: &Path) -> Vec<String> {
        use std::os::unix::fs::MetadataExt;
        let mut out = Vec::new();
        for e in fs::read_dir(dir).unwrap() {
            let (p, m) = { let e = e.unwrap(); (e.path(), e.metadata().unwrap()) };
            let changed = if p.to_string_lossy().contains("/sharedindex.") { 0 } else { m.ctime() * 1_000_000_000 + m.ctime_nsec() };
            out.push(format!("{} {} {:o} {changed}", p.display(), m.len(), m.mode()));
            if m.is_dir() {
                out.extend(listing(&p));
            }
        }
        out.sort();
        out
    }

    /// The new diff equals the old one, came from the constant-spawn path, and wrote nothing.
    fn assert_same_as_old(wt: &Path, base: &str, case: &str) {
        let old = old_diff(wt, base);
        let before = listing(&wt.join(".git"));
        let new = diff(wt, base).unwrap();
        assert_eq!(listing(&wt.join(".git")), before, "{case}: the repository changed");
        assert_eq!(sections(&new), sections(&old), "{case}");
        assert_eq!(new, old, "{case}");
        let listed = git(wt, &["ls-files", "-z", "--others", "--exclude-standard"]).unwrap().stdout;
        let (shown, left_out) = pick_untracked(wt, &listed, UNTRACKED_MAX_FILES, UNTRACKED_MAX_BYTES);
        assert!(left_out.is_empty(), "{case}");
        assert!(diff_untracked_at_once(wt, &shown, base.len()).is_ok(), "{case}: fell back");
        assert!(sections(&new).len() > 15, "{case}: {}", sections(&new).len());
    }

    /// A repository (in a folder with a space) with tracked changes and one untracked file of
    /// each kind the old code could show.
    fn untracked_repo(tag: &str, init: &[&str]) -> (PathBuf, String) {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let r = temp_home(tag).join("re po");
        fs::create_dir_all(r.join("sub/deep")).unwrap();
        let run = |args: &[&str]| { let o = test_git(&r, args); assert!(o.ok, "git {args:?}: {}", o.stderr); };
        run(&[&["init", "-q", "-b", "main"], init].concat());
        run(&["config", "diff.up.textconv", "tr a-z A-Z <"]);
        run(&["config", "filter.swap.clean", "sed s/a/CLEAN/"]);
        let w = |p: &str, b: &[u8]| fs::write(r.join(p), b).unwrap();
        w(".gitattributes", b"*.nodiff -diff\n*.conv diff=up\n*.crlf text eol=crlf\n*.swap filter=swap\n*.bin binary\n");
        w(".gitignore", b"ignored/\n*.log\n");
        w("sub/.gitattributes", b"*.txt -diff\n");
        for f in ["edited", "deleted", "staged", "moved", "sub/kept"] {
            w(f, format!("{f}\n").repeat(20).as_bytes());
        }
        commit(&r, "README.md", "hello\n", "init");
        let base = resolve_oid(&r, "HEAD").unwrap();
        w("edited", b"new text\n");
        fs::remove_file(r.join("deleted")).unwrap();
        // The same content under a new, untracked name: never a rename in Review.
        fs::rename(r.join("moved"), r.join("moved-to")).unwrap();
        w("staged", b"staged\n");
        w("staged-new", b"staged new\n");
        run(&["add", "staged", "staged-new"]);
        w("intent", b"intent to add\n");
        run(&["add", "-N", "intent"]);
        w("-dash", b"dash\n");
        w("a b", b"space\n");
        w("a.bin", b"text, but marked binary\n");
        w("a.conv", b"textconv\n");
        w("a.crlf", b"one\r\ntwo\r\n");
        w("a.nodiff", b"no diff\n");
        w("a.swap", b"a clean filter\n");
        w("carriage", b"one\r\ntwo\r\n");
        w("empty", b"");
        w("no-newline", b"no newline");
        w("nul", b"a\0b");
        w("sub/deep/x", b"deep\n");
        w("sub/quiet.txt", b"not shown by sub/.gitattributes\n");
        w("sub.txt", b"sorts between sub and sub/\n");
        w("run.sh", b"#!/bin/sh\n");
        fs::set_permissions(r.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        w("noise.log", b"ignored\n");
        fs::create_dir_all(r.join("ignored")).unwrap();
        w("ignored/x", b"ignored\n");
        symlink("edited", r.join("link")).unwrap();
        symlink("/nonexistent", r.join("dangling")).unwrap();
        fs::create_dir_all(r.join("nested")).unwrap();
        assert!(test_git(&r.join("nested"), &["init", "-q"]).ok);
        w("nested/inner", b"another repository\n");
        (r, base)
    }

    #[test]
    fn untracked_diff_equals_one_process_per_file_under_every_config() {
        let (r, base) = untracked_repo("git-untracked-config", &[]);
        assert_same_as_old(&r, &base, "plain");
        let order = r.join(".git/order");
        fs::write(&order, "s*\n*.nodiff\n").unwrap();
        for (key, value) in [
            ("diff.noprefix", "true"),
            ("diff.renames", "copies"),
            ("diff.orderFile", order.to_str().unwrap()),
            ("diff.context", "0"),
            ("diff.relative", "true"),
            ("diff.algorithm", "histogram"),
            ("diff.external", "false"),
            ("core.splitIndex", "true"),
            ("core.fileMode", "false"),
            ("core.symlinks", "false"),
            ("core.autocrlf", "true"),
            ("core.autocrlf", "input"),
            ("core.safecrlf", "true"),
            ("core.checkStat", "minimal"),
            ("core.bigFileThreshold", "12"),
            ("feature.manyFiles", "true"),
            ("color.ui", "always"),
        ] {
            assert!(test_git(&r, &["config", key, value]).ok);
            assert_same_as_old(&r, &base, &format!("{key}={value}"));
            assert!(test_git(&r, &["config", "--unset", key]).ok);
        }
    }

    #[test]
    fn untracked_diff_equals_one_process_per_file_in_every_index_state() {
        use std::os::unix::fs::PermissionsExt;
        let (r, base) = untracked_repo("git-untracked-index", &[]);
        let run = |args: &[&str]| { let o = test_git(&r, args); assert!(o.ok, "git {args:?}: {}", o.stderr); };
        // Attributes of a `.gitattributes` that is only in the index never counted for these files.
        fs::remove_file(r.join(".gitattributes")).unwrap();
        fs::remove_file(r.join("sub/.gitattributes")).unwrap();
        assert_same_as_old(&r, &base, "deleted .gitattributes");
        assert!(!diff(&r, &base).unwrap().contains("+TEXTCONV"));
        run(&["checkout", "--", ".gitattributes", "sub/.gitattributes"]);
        assert!(diff(&r, &base).unwrap().contains("+TEXTCONV"));
        run(&["update-index", "--split-index"]);
        assert_same_as_old(&r, &base, "split index");
        run(&["update-index", "--no-split-index"]);
        fs::write(r.join(".git/index.lock"), "").unwrap();
        assert_same_as_old(&r, &base, "held index.lock");
        fs::remove_file(r.join(".git/index.lock")).unwrap();
        for d in [".git", ".git/objects"] {
            fs::set_permissions(r.join(d), fs::Permissions::from_mode(0o555)).unwrap();
        }
        assert_same_as_old(&r, &base, "read-only .git");
        for d in [".git", ".git/objects"] {
            fs::set_permissions(r.join(d), fs::Permissions::from_mode(0o755)).unwrap();
        }
        // A nested repository added as a submodule entry, with an untracked file in it.
        assert!(test_git(&r.join("nested"), &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "commit", "-q", "--allow-empty", "-m", "n"]).ok);
        run(&["add", "nested"]);
        assert_same_as_old(&r, &base, "submodule");
        run(&["rm", "-q", "-f", "--cached", "nested"]);
        // One path in conflict.
        let blob = git_ok(&r, &["rev-parse", "HEAD:edited"]).unwrap();
        run(&["update-index", "--force-remove", "edited"]);
        for stage in 1..=3 {
            let line = format!("100644 {blob} {stage}\tedited\n");
            let mut c = Command::new("git");
            c.arg("-C").arg(&r).args(["update-index", "--index-info"]).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1").stdin(Stdio::piped());
            let mut child = loom_engine::proc::spawn_locked(&mut c).unwrap();
            std::io::Write::write_all(&mut child.stdin.take().unwrap(), line.as_bytes()).unwrap();
            assert!(child.wait().unwrap().success());
        }
        assert!(!git_ok(&r, &["ls-files", "--unmerged"]).unwrap().is_empty());
        assert_same_as_old(&r, &base, "unmerged index");
        run(&["reset", "-q"]);
        run(&["sparse-checkout", "set", "--no-cone", "/edited", "/staged"]);
        assert!(!r.join("README.md").exists() && !r.join(".gitattributes").exists());
        assert_same_as_old(&r, &base, "sparse checkout");
    }

    #[test]
    fn untracked_diff_works_in_a_sha256_repository_and_below_the_top() {
        let (r, base) = untracked_repo("git-untracked-sha256", &["--object-format=sha256"]);
        assert_eq!(base.len(), 64);
        assert_same_as_old(&r, &base, "sha256");
        // Below the top of the worktree the constant-spawn path refuses, and the old one runs.
        let sub = r.join("sub");
        assert_eq!(diff(&sub, &base).unwrap(), old_diff(&sub, &base));
        assert!(diff(&sub, &base).unwrap().contains("+deep"));
    }

    #[test]
    fn untracked_diff_shows_names_the_old_one_dropped() {
        let (r, base) = untracked_repo("git-untracked-names", &[]);
        let names = ["caf\u{e9}", "new\nline", "quo\"te", "tab\there", "back\\slash", ":(glob)*", "[a]*", "trailing "];
        for n in names {
            fs::write(r.join(n), "odd name\n").unwrap();
        }
        // The old code took a link to a folder for the folder, and showed nothing.
        std::os::unix::fs::symlink("sub", r.join("folder-link")).unwrap();
        let (old, new) = (sections(&old_diff(&r, &base)), sections(&diff(&r, &base).unwrap()));
        let added: Vec<&String> = new.iter().filter(|s| !old.contains(s)).collect();
        assert_eq!(new.iter().filter(|s| old.contains(s)).collect::<Vec<_>>(), old.iter().collect::<Vec<_>>(), "old sections stay, in order");
        // Shown before too: the two globs and `trailing ` unless it sorted last.
        assert!(added.iter().filter(|s| s.contains("+odd name")).count() >= 5, "{added:#?}");
        assert_eq!(new.iter().filter(|s| s.contains("+odd name")).count(), names.len());
        assert!(added.iter().any(|s| s.starts_with("a/folder-link b/folder-link\nnew file mode 120000")), "{added:#?}");
    }

    #[test]
    fn untracked_diff_survives_vanished_and_unreadable_files() {
        use std::os::unix::fs::PermissionsExt;
        let (r, base) = untracked_repo("git-untracked-gone", &[]);
        let listed = git(&r, &["ls-files", "-z", "--others", "--exclude-standard"]).unwrap().stdout;
        let (shown, _) = pick_untracked(&r, &listed, 100, u64::MAX);
        fs::remove_file(r.join("a b")).unwrap();
        let after = diff_untracked_at_once(&r, &shown, base.len()).unwrap();
        assert_eq!(sections(&after).len(), shown.len() - 1, "gone after the listing: only that file is missing");
        assert!(!pick_untracked(&r, &listed, 100, u64::MAX).0.iter().any(|f| f.0 == "a b"));
        fs::set_permissions(r.join("empty"), fs::Permissions::from_mode(0o644)).unwrap();
        fs::set_permissions(r.join("carriage"), fs::Permissions::from_mode(0o000)).unwrap();
        diff_untracked_at_once(&r, &shown, base.len()).unwrap_err();
        assert_eq!(diff(&r, &base).unwrap(), old_diff(&r, &base), "falls back to one process per file");
    }

    #[test]
    fn untracked_diff_is_bounded_and_says_what_it_left_out() {
        let r = temp_home("git-untracked-bounds").join("repo");
        init_repo(&r);
        let base = resolve_oid(&r, "HEAD").unwrap();
        fs::create_dir_all(r.join("gen")).unwrap();
        for i in 0..UNTRACKED_MAX_FILES + 60 {
            fs::write(r.join(format!("gen/{i:05}")), "x\n").unwrap();
        }
        // Sparse on disk: takes no space, and must not be read.
        fs::File::create(r.join("a-huge")).unwrap().set_len(8 << 30).unwrap();
        let d = diff(&r, &base).unwrap();
        let s = sections(&d);
        assert_eq!(s.len(), UNTRACKED_MAX_FILES + 1);
        let note = s.last().unwrap();
        let title = "61 new files not shown, too many or too large: a-huge, gen/02000, gen/02001, gen/02002, gen/02003, and 56 more";
        assert_eq!(note.trim_end(), format!("a/{title} b/{title}\nnew file mode 100644\n--- /dev/null\n+++ b/{title}"));
        // More than 200 files, none dropped and no note: the old code stopped at 200.
        for i in 217..UNTRACKED_MAX_FILES + 60 {
            fs::remove_file(r.join(format!("gen/{i:05}"))).unwrap();
        }
        fs::remove_file(r.join("a-huge")).unwrap();
        assert_eq!(sections(&old_diff(&r, &base)).len(), 200);
        let d = diff(&r, &base).unwrap();
        assert_eq!(sections(&d).len(), 217);
        assert!(!d.contains("not shown"));
    }

    /// Times the old and the new diff in turn on a worktree that exists:
    /// `BENCH_WT=<worktree> BENCH_BASE=<oid> BENCH_N=<runs>`, and
    /// `BENCH_NEW=1` to leave the old one out.
    #[test]
    #[ignore = "bench"]
    fn bench_review_diff() {
        let var = |k: &str| std::env::var(k).ok();
        let (wt, base) = (PathBuf::from(var("BENCH_WT").unwrap()), var("BENCH_BASE").unwrap());
        let (mut old, mut new) = (Vec::new(), Vec::new());
        for _ in 0..var("BENCH_N").and_then(|n| n.parse().ok()).unwrap_or(7) {
            for (ms, run) in [(&mut old, &(|| old_diff(&wt, &base)) as &dyn Fn() -> String), (&mut new, &|| diff(&wt, &base).unwrap())].into_iter().skip(usize::from(var("BENCH_NEW").is_some())) {
                let t = Instant::now();
                let d = run();
                ms.push((t.elapsed().as_secs_f64() * 1e3, sections(&d).len(), d.len()));
            }
        }
        for (name, ms) in [("old", &mut old), ("new", &mut new)].into_iter().filter(|(_, ms)| !ms.is_empty()) {
            ms.sort_by(|a, b| a.0.total_cmp(&b.0));
            println!("{name}: median {:.1} ms, min {:.1} ms, {} sections, {} bytes", ms[ms.len() / 2].0, ms[0].0, ms[0].1, ms[0].2);
        }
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
        assert!(test_git(&repo, &["init", "-q", "-b", "main"]).ok);
        let err = resolve_oid(&repo, "main").unwrap_err().to_string();
        assert!(err.contains("any commits"), "{err}");
        toplevel(&home.join("nope")).unwrap_err();
    }

    fn repo_with_base(tag: &str) -> (PathBuf, PathBuf, String) {
        let home = temp_home(tag);
        let repo = home.join("repo");
        init_repo(&repo);
        let base = resolve_oid(&repo, "main").unwrap();
        (home, repo, base)
    }

    #[test]
    fn ensure_worktree_creates_then_reuses() {
        let (home, repo, base) = repo_with_base("ensure1");
        let wt = home.join("wt/a");
        assert_eq!(ensure_worktree(&repo, "loom/a", &wt, &base).unwrap(), WorktreeReady::Created);
        assert_eq!(current_branch(&wt).unwrap(), "loom/a");
        commit(&wt, "x.txt", "x\n", "x");
        assert_eq!(ensure_worktree(&repo, "loom/a", &wt, &base).unwrap(), WorktreeReady::Reused);
        assert!(wt.join("x.txt").exists(), "reuse changes nothing");
    }

    #[test]
    fn ensure_worktree_recovers_from_empty_partial_and_stale_state() {
        let (home, repo, base) = repo_with_base("ensure2");
        // Empty folder, new branch.
        let a = home.join("wt/a");
        fs::create_dir_all(&a).unwrap();
        assert_eq!(ensure_worktree(&repo, "loom/a", &a, &base).unwrap(), WorktreeReady::Created);
        // Only a broken .git file, branch already exists (kept by an earlier crash).
        let b = home.join("wt/b");
        assert_eq!(ensure_worktree(&repo, "loom/b", &b, &base).unwrap(), WorktreeReady::Created);
        commit(&b, "b.txt", "b\n", "b");
        fs::remove_dir_all(&b).unwrap();
        fs::create_dir_all(&b).unwrap();
        fs::write(b.join(".git"), "gitdir: /nonexistent\n").unwrap();
        assert_eq!(ensure_worktree(&repo, "loom/b", &b, &base).unwrap(), WorktreeReady::Created);
        assert!(b.join("b.txt").exists(), "existing branch is checked out, not recreated from base");
        // Stale record: folder deleted behind git's back.
        fs::remove_dir_all(&a).unwrap();
        assert_eq!(ensure_worktree(&repo, "loom/a", &a, &base).unwrap(), WorktreeReady::Created);
        assert_eq!(current_branch(&a).unwrap(), "loom/a");
    }

    #[test]
    fn ensure_worktree_refuses_unrelated_files_naming_path_and_next_step() {
        let (home, repo, base) = repo_with_base("ensure3");
        let wt = home.join("wt/a");
        fs::create_dir_all(&wt).unwrap();
        fs::write(wt.join("notes.txt"), "mine").unwrap();
        let err = ensure_worktree(&repo, "loom/a", &wt, &base).unwrap_err().to_string();
        assert!(err.contains(&wt.display().to_string()) && err.contains("Next step"), "{err}");
        assert_eq!(fs::read_to_string(wt.join("notes.txt")).unwrap(), "mine");
        assert!(!branch_exists(&repo, "loom/a"));
    }

    #[test]
    fn ensure_worktree_refuses_a_worktree_on_a_different_branch() {
        let (home, repo, base) = repo_with_base("ensure4");
        let wt = home.join("wt/a");
        ensure_worktree(&repo, "loom/a", &wt, &base).unwrap();
        let err = ensure_worktree(&repo, "loom/b", &wt, &base).unwrap_err().to_string();
        assert!(err.contains(&wt.display().to_string()) && err.contains("loom/a") && err.contains("Next step"), "{err}");
        assert_eq!(current_branch(&wt).unwrap(), "loom/a");
        assert!(!branch_exists(&repo, "loom/b"));
    }

    #[test]
    fn fast_head_resolution_matches_git_across_loose_packed_delta_detached_tag_and_error_cases() {
        let home = temp_home("fast-head");
        let repo = home.join("repo");
        init_repo(&repo);
        let c1 = resolve_oid(&repo, "main").unwrap();
        // Make several commits so `git gc --aggressive` produces packed and OFS_DELTA commits.
        for i in 0..8 {
            commit(&repo, "README.md", &format!("hello {i}\n"), &format!("commit {i}"));
        }
        let c_head = resolve_oid(&repo, "main").unwrap();
        assert!(test_git(&repo, &["tag", "-a", "v1", "-m", "annotated", &c_head]).ok);

        let wt_packed = home.join("wt/packed");
        ensure_worktree(&repo, "loom/packed", &wt_packed, &c1).unwrap();
        let wt_detach = home.join("wt/detach");
        assert!(test_git(&repo, &["worktree", "add", "-q", "--detach", wt_detach.to_str().unwrap(), &c_head]).ok);
        let wt_tag = home.join("wt/tag");
        assert!(test_git(&repo, &["worktree", "add", "-q", "--detach", wt_tag.to_str().unwrap(), &c_head]).ok);
        let tag_gd = test_git(&wt_tag, &["rev-parse", "--git-dir"]).stdout.trim().to_owned();
        fs::write(PathBuf::from(&tag_gd).join("HEAD"), "ref: refs/tags/v1\n").unwrap();

        assert!(test_git(&repo, &["gc", "-q", "--aggressive"]).ok);

        // Fresh loose commit on top of packed history.
        let wt_loose = home.join("wt/loose");
        ensure_worktree(&repo, "loom/loose", &wt_loose, &c_head).unwrap();
        commit(&wt_loose, "loose.txt", "fresh loose commit\n", "loose");

        // Detached HEAD pointing to a tree object (not a commit): must fail identically to git!
        let tree_oid = test_git(&repo, &["rev-parse", "HEAD^{tree}"]).stdout.trim().to_owned();
        let wt_tree = home.join("wt/tree");
        assert!(test_git(&repo, &["worktree", "add", "-q", "--detach", wt_tree.to_str().unwrap(), &c1]).ok);
        let tree_gd = test_git(&wt_tree, &["rev-parse", "--git-dir"]).stdout.trim().to_owned();
        fs::write(PathBuf::from(&tree_gd).join("HEAD"), format!("{tree_oid}\n")).unwrap();

        // Empty unborn repo: must fail identically to git!
        let empty = home.join("empty");
        fs::create_dir_all(&empty).unwrap();
        assert!(test_git(&empty, &["init", "-q", "-b", "main"]).ok);

        let dirs: Vec<&Path> = vec![&repo, &wt_packed, &wt_detach, &wt_tag, &wt_loose, &wt_tree, &empty];
        let fast = resolve_heads(&dirs);
        for (dir, got) in dirs.iter().zip(fast.iter()) {
            let want = resolve_oid(dir, "HEAD");
            assert_eq!(got.as_ref().ok(), want.as_ref().ok(), "mismatch for {}", dir.display());
        }
        fast[0].as_ref().unwrap();
        fast[1].as_ref().unwrap();
        fast[2].as_ref().unwrap();
        assert_eq!(fast[3].as_ref().unwrap(), &c_head);
        fast[4].as_ref().unwrap();
        assert!(fast[5].is_err(), "tree OID must not resolve as a commit");
        assert!(fast[6].is_err(), "unborn HEAD must fail");
    }

    #[test]
    fn effective_base_and_facts_refresh_after_rebase_onto_advanced_base() {
        let (home, repo, m1) = repo_with_base("rebase-base");
        let wt = home.join("wt/a");
        worktree_add(&repo, "loom/a", &wt, &m1).unwrap();
        commit(&wt, "thread.txt", "from thread\n", "thread work");

        // Advance main with two unrelated commits.
        commit(&repo, "main_one.txt", "main 1\n", "main 1");
        commit(&repo, "main_two.txt", "main 2\n", "main 2");
        let m3 = resolve_oid(&repo, "main").unwrap();

        // Before rebase: effective base stays at the original fork point m1.
        assert_eq!(effective_base(&wt, &m1, "main"), m1);
        let before = facts(&wt, &m1, &repo, "main");
        assert_eq!((before.ahead, before.dirty, before.landed), (1, false, false));

        // Rebase the thread worktree onto the newer main.
        assert!(test_git(&wt, &["rebase", "main"]).ok, "rebase onto main");

        // After rebase: effective base advances to m3, ahead counts only the thread's commit,
        // and diff_range excludes already-merged main commits.
        let eff = effective_base(&wt, &m1, "main");
        assert_eq!(eff, m3, "effective_base must refresh to merge-base(main, HEAD)");
        let after = facts(&wt, &m1, &repo, "main");
        assert_eq!((after.ahead, after.dirty, after.landed), (1, false, false));
        let (stat, patch) = diff_range(&wt, &eff).unwrap();
        assert!(stat.contains("thread.txt") && patch.contains("+from thread"), "{stat}\n{patch}");
        assert!(!stat.contains("main_one.txt") && !patch.contains("main 1"), "must not include merged main commits: {stat}\n{patch}");
        assert!(!stat.contains("main_two.txt") && !patch.contains("main 2"), "must not include merged main commits: {stat}\n{patch}");

        // Once merged into main, effective_base keeps the base_oid so landed detection still fires.
        assert!(matches!(merge(&repo, "main", "loom/a").unwrap(), MergeOutcome::Merged));
        assert_eq!(effective_base(&wt, &m3, "main"), m3);
        assert!(facts(&wt, &m3, &repo, "main").landed);
    }

    #[test]
    fn effective_base_preserves_stacked_fork_point_before_rebase_and_updates_after_rebase() {
        let (home, repo, m1) = repo_with_base("rebase-stacked");
        // Prerequisite thread A forks from m1 and adds a.txt.
        let wt_a = home.join("wt/a");
        worktree_add(&repo, "loom/a", &wt_a, &m1).unwrap();
        commit(&wt_a, "a.txt", "from a\n", "a");
        let a1 = resolve_oid(&wt_a, "HEAD").unwrap();

        // Stacked thread B forks from A (a1) and adds b.txt.
        let wt_b = home.join("wt/b");
        worktree_add(&repo, "loom/b", &wt_b, &a1).unwrap();
        commit(&wt_b, "b.txt", "from b\n", "b");

        // Simulate A being squash-merged into main (new commit with same content, parent m1).
        commit(&repo, "a.txt", "from a\n", "squash a");
        let a_squash = resolve_oid(&repo, "main").unwrap();

        // Retargeted to main before B rebases: merge-base(main, HEAD) is m1 (older than a1).
        // Must keep a1 so A's commit is not leaked into B's diff.
        assert_eq!(effective_base(&wt_b, &a1, "main"), a1);
        assert_eq!(facts(&wt_b, &a1, &repo, "main").ahead, 1);

        // After B rebases onto main (a_squash), a1 is no longer on HEAD's ancestry:
        // effective_base must refresh to a_squash.
        assert!(test_git(&wt_b, &["rebase", "--onto", "main", &a1]).ok, "rebase stacked branch onto main");
        assert_eq!(effective_base(&wt_b, &a1, "main"), a_squash);
        assert_eq!(facts(&wt_b, &a1, &repo, "main").ahead, 1);
        let (_, patch) = diff_range(&wt_b, &a_squash).unwrap();
        assert!(patch.contains("+from b") && !patch.contains("+from a"), "{patch}");
    }

    fn setup_origin_pair(tag: &str) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
        let root = temp_home(tag);
        let (origin, local, other) = (root.join("origin.git"), root.join("local"), root.join("other"));
        assert!(test_git(&root, &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]).ok);
        assert!(test_git(&root, &["clone", "-q", origin.to_str().unwrap(), "local"]).ok);
        assert!(test_git(&local, &["checkout", "-q", "-B", "main"]).ok);
        commit(&local, "a.txt", "a\n", "init");
        assert!(test_git(&local, &["push", "-q", "-u", "origin", "main"]).ok);
        assert!(test_git(&root, &["clone", "-q", origin.to_str().unwrap(), "other"]).ok);
        (root, origin, local, other)
    }

    fn remote_push(other: &Path, file: &str, body: &str, msg: &str) -> String {
        commit(other, file, body, msg);
        assert!(test_git(other, &["push", "-q", "origin", "main"]).ok);
        resolve_oid(other, "HEAD").unwrap()
    }

    #[test]
    fn fetch_base_handles_success_missing_remote_missing_branch_offline_and_timeout() {
        let (root, origin, local, other) = setup_origin_pair("git-fetch-base");
        let newer = remote_push(&other, "b.txt", "b\n", "remote b");
        assert_eq!(fetch_base(&local, "main", Duration::from_secs(10)), Ok(()));
        assert_eq!(resolve_oid(&local, "refs/remotes/origin/main").unwrap(), newer);
        assert_eq!(fetch_base(&local, "no-such-branch", Duration::from_secs(10)), Err(FetchError::NoBranch));

        let solo = root.join("solo");
        init_repo(&solo);
        assert_eq!(fetch_base(&solo, "main", Duration::from_secs(10)), Err(FetchError::NoRemote));

        // Offline: remote vanished.
        fs::rename(&origin, origin.with_extension("gone")).unwrap();
        assert!(matches!(fetch_base(&local, "main", Duration::from_secs(10)), Err(FetchError::Failed(_))));

        // Hung fetch: bounded timeout kills the process group.
        assert!(test_git(&local, &["remote", "set-url", "origin", "ext::sleep 30"]).ok);
        assert!(test_git(&local, &["config", "protocol.ext.allow", "always"]).ok);
        let t0 = Instant::now();
        let res = fetch_base(&local, "main", Duration::from_millis(600));
        assert!(matches!(&res, Err(FetchError::Failed(msg)) if msg.contains("no answer")), "{res:?}");
        assert!(t0.elapsed() < Duration::from_secs(10), "timed out cleanly: {:?}", t0.elapsed());
    }

    #[test]
    fn sync_base_fast_forwards_clean_or_off_branch_and_protects_dirty_diverged_or_worktree_base() {
        let (root, _, local, other) = setup_origin_pair("git-sync-base");
        remote_push(&other, "b.txt", "b\n", "b");
        let tip = remote_push(&other, "c.txt", "c\n", "c");
        assert_eq!(sync_base(&local, "main", Duration::from_secs(10)), BaseSync::FastForwarded { base: "main".into(), commits: 2 });
        assert_eq!(resolve_oid(&local, "main").unwrap(), tip);
        assert_eq!(sync_base(&local, "main", Duration::from_secs(10)), BaseSync::UpToDate { base: "main".into() });

        // Dirty tracked file while on `main` blocks fast-forward without losing edits.
        let tip_d = remote_push(&other, "d.txt", "d\n", "d");
        fs::write(local.join("a.txt"), "dirty edit\n").unwrap();
        let before_dirty = resolve_oid(&local, "main").unwrap();
        let dirty_res = sync_base(&local, "main", Duration::from_secs(10));
        assert!(matches!(&dirty_res, BaseSync::Blocked { behind: 1, reason, .. } if reason.contains("uncommitted changes")), "{dirty_res:?}");
        assert_eq!(resolve_oid(&local, "main").unwrap(), before_dirty);
        assert_eq!(fs::read_to_string(local.join("a.txt")).unwrap(), "dirty edit\n");

        // Restore clean tree, switch to another branch (even with a dirty file on that branch):
        // `sync_base` fast-forwards `refs/heads/main` without touching HEAD or the working tree.
        assert!(test_git(&local, &["checkout", "--", "a.txt"]).ok);
        assert!(test_git(&local, &["checkout", "-q", "-b", "feature"]).ok);
        fs::write(local.join("a.txt"), "feature dirty edit\n").unwrap();
        let feat_head = resolve_oid(&local, "HEAD").unwrap();
        assert_eq!(sync_base(&local, "main", Duration::from_secs(10)), BaseSync::FastForwarded { base: "main".into(), commits: 1 });
        assert_eq!(resolve_oid(&local, "refs/heads/main").unwrap(), tip_d);
        assert_eq!(current_branch(&local).unwrap(), "feature");
        assert_eq!(resolve_oid(&local, "HEAD").unwrap(), feat_head);
        assert_eq!(fs::read_to_string(local.join("a.txt")).unwrap(), "feature dirty edit\n");
        assert!(test_git(&local, &["checkout", "--", "a.txt"]).ok);

        // When `main` is checked out in another worktree, `sync_base` refuses without touching it.
        let wt_main = root.join("wt-main");
        assert!(test_git(&local, &["worktree", "add", "-q", wt_main.to_str().unwrap(), "main"]).ok);
        let tip_e = remote_push(&other, "e.txt", "e\n", "e");
        let wt_res = sync_base(&local, "main", Duration::from_secs(10));
        assert!(matches!(&wt_res, BaseSync::Blocked { behind: 1, reason, .. } if reason.contains("another worktree")), "{wt_res:?}");
        assert_eq!(resolve_oid(&local, "refs/heads/main").unwrap(), tip_d);
        assert!(test_git(&local, &["worktree", "remove", "--force", wt_main.to_str().unwrap()]).ok);
        assert_eq!(sync_base(&local, "main", Duration::from_secs(10)), BaseSync::FastForwarded { base: "main".into(), commits: 1 });
        assert_eq!(resolve_oid(&local, "refs/heads/main").unwrap(), tip_e);

        // Local ahead stays untouched; diverged stays untouched (both on `main` and off-branch).
        assert!(test_git(&local, &["checkout", "-q", "main"]).ok);
        commit(&local, "mine.txt", "mine\n", "mine");
        assert_eq!(sync_base(&local, "main", Duration::from_secs(10)), BaseSync::LocalAhead { base: "main".into(), commits: 1 });
        remote_push(&other, "theirs.txt", "theirs\n", "theirs");
        let before_div = resolve_oid(&local, "main").unwrap();
        assert_eq!(sync_base(&local, "main", Duration::from_secs(10)), BaseSync::Diverged { base: "main".into(), ahead: 1, behind: 1 });
        assert_eq!(resolve_oid(&local, "main").unwrap(), before_div);

        assert!(test_git(&local, &["checkout", "-q", "feature"]).ok);
        assert_eq!(sync_base(&local, "main", Duration::from_secs(10)), BaseSync::Diverged { base: "main".into(), ahead: 1, behind: 1 });
        assert_eq!(fast_forward_to_tracking(&local, "main"), Err(FastForwardError::NotFastForward));
        assert_eq!(resolve_oid(&local, "refs/heads/main").unwrap(), before_div);
    }

    #[test]
    fn fresh_base_oid_prefers_newer_remote_keeps_newer_local_and_falls_back_offline() {
        let (_, origin, local, other) = setup_origin_pair("git-fresh-base");
        let newer_remote = remote_push(&other, "r.txt", "r\n", "remote r");
        let (oid, note) = fresh_base_oid(&local, "main", Duration::from_secs(10)).unwrap();
        assert_eq!((oid, note), (newer_remote, None), "picks newer origin/main over stale local main");

        // Fast-forward local and add a local-only commit: local is strictly ahead, so keep local.
        assert_eq!(sync_base(&local, "main", Duration::from_secs(10)), BaseSync::FastForwarded { base: "main".into(), commits: 1 });
        commit(&local, "local.txt", "local\n", "local commit");
        let newer_local = resolve_oid(&local, "main").unwrap();
        let (oid, note) = fresh_base_oid(&local, "main", Duration::from_secs(10)).unwrap();
        assert_eq!((oid, note), (newer_local.clone(), None), "keeps strictly newer local main");

        // Unreachable remote falls back gracefully to local main with a calm note.
        fs::rename(&origin, origin.with_extension("gone")).unwrap();
        let (oid, note) = fresh_base_oid(&local, "main", Duration::from_secs(10)).unwrap();
        assert_eq!(oid, newer_local);
        assert!(note.as_deref().is_some_and(|n| n.contains("Could not fetch origin/main") && n.contains("forked from local main")), "{note:?}");
    }

    #[test]
    fn repin_base_oid_advances_after_rebase_and_never_regresses_stacked_or_merged_branches() {
        let (root, _, local, other) = setup_origin_pair("git-repin");
        let m1 = resolve_oid(&local, "main").unwrap();
        let wt = root.join("wt/a");
        ensure_worktree(&local, "loom/a", &wt, &m1).unwrap();
        commit(&wt, "feat.txt", "feat\n", "feat");
        assert_eq!(repin_base_oid(&wt, "main", Some(&m1)), None, "unchanged before rebase");

        // Remote main advances to m2; worktree rebases onto origin/main.
        let m2 = remote_push(&other, "other.txt", "other\n", "other");
        assert_eq!(fetch_base(&local, "main", Duration::from_secs(10)), Ok(()));
        assert_eq!(repin_base_oid(&wt, "main", Some(&m1)), None, "still forked from m1 until rebased");
        assert!(test_git(&wt, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "rebase", "origin/main"]).ok);
        assert_eq!(repin_base_oid(&wt, "main", Some(&m1)), Some(m2.clone()), "re-pins to merge-base(HEAD, origin/main)");

        // Stacked branch on a prerequisite that was squash-merged on origin: base_oid must not move backwards.
        let wt_parent = root.join("wt/parent");
        ensure_worktree(&local, "loom/parent", &wt_parent, &m2).unwrap();
        commit(&wt_parent, "p.txt", "p\n", "parent commit");
        let parent_tip = resolve_oid(&wt_parent, "HEAD").unwrap();
        let wt_child = root.join("wt/child");
        ensure_worktree(&local, "loom/child", &wt_child, &parent_tip).unwrap();
        commit(&wt_child, "c.txt", "c\n", "child commit");
        // Retargeted to main after parent squash-merged: merge-base(child, origin/main) is m2 < parent_tip.
        assert_eq!(repin_base_oid(&wt_child, "main", Some(&parent_tip)), None, "must not regress base_oid backwards to m2");

        // Branch already merged into main: merge-base(HEAD, main) == HEAD, so never pin to HEAD.
        assert!(test_git(&local, &["merge", "--ff-only", "origin/main"]).ok);
        assert!(test_git(&local, &["merge", "--ff-only", "loom/a"]).ok);
        assert_eq!(repin_base_oid(&wt, "main", Some(&m2)), None, "never pins base_oid to HEAD when merged");
    }

    #[test]
    fn diff_patch_id_and_base_move_safety_across_clean_and_content_changing_rebases() {
        let (home, repo, _m1) = repo_with_base("patch-id-rebase");
        commit(&repo, "shared.txt", "line1
line2
line3
line4
line5
", "seed shared");
        let m1 = resolve_oid(&repo, "main").unwrap();
        let wt = home.join("wt/a");
        worktree_add(&repo, "loom/a", &wt, &m1).unwrap();
        commit(&wt, "feature.rs", "pub fn work() -> i32 { 1 }
", "add feature");
        let h1 = resolve_oid(&wt, "HEAD").unwrap();
        let pid1 = diff_patch_id(&wt, &m1, &h1).expect("non-empty diff has patch-id");
        assert_eq!(diff_patch_id(&wt, &m1, &m1), None, "empty diff has no patch-id");

        // Disjoint base advance + clean rebase preserves patch-id and passes safety check.
        commit(&repo, "unrelated.rs", "pub fn other() {}
", "unrelated main");
        let m2 = resolve_oid(&repo, "main").unwrap();
        assert!(test_git(&wt, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "rebase", "main"]).ok);
        let h2 = resolve_oid(&wt, "HEAD").unwrap();
        assert_ne!(h2, h1);
        assert_eq!(diff_patch_id(&wt, &m2, &h2), Some(pid1.clone()), "clean rebase preserves patch-id");
        assert!(base_move_is_safe(&wt, &m1, &m2, &h2), "disjoint non-sensitive base move is safe");

        // Commit-message amend on the same base preserves patch-id and is safe.
        assert!(test_git(&wt, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "--amend", "-q", "-m", "amended message"]).ok);
        let h3 = resolve_oid(&wt, "HEAD").unwrap();
        assert_ne!(h3, h2);
        assert_eq!(diff_patch_id(&wt, &m2, &h3), Some(pid1.clone()));
        assert!(base_move_is_safe(&wt, &m2, &m2, &h3));

        // Whitespace-only content change (e.g. re-indenting a line) MUST change patch-id.
        let ws_diff_a = "diff --git a/app.py b/app.py\n--- a/app.py\n+++ b/app.py\n@@ -1,2 +1,3 @@\n def f():\n+    return 1\n     pass\n";
        let ws_diff_b = "diff --git a/app.py b/app.py\n--- a/app.py\n+++ b/app.py\n@@ -1,2 +1,3 @@\n def f():\n+        return 1\n     pass\n";
        assert_ne!(patch_id_of_diff(ws_diff_a), patch_id_of_diff(ws_diff_b), "whitespace-only re-indentation must change patch-id");

        // Base touching a build/manifest-sensitive file fails closed even when rebase is clean.
        commit(&repo, "Cargo.toml", "[workspace]
members = []
", "bump Cargo.toml");
        let m3 = resolve_oid(&repo, "main").unwrap();
        assert!(test_git(&wt, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "rebase", "main"]).ok);
        let h4 = resolve_oid(&wt, "HEAD").unwrap();
        assert_eq!(diff_patch_id(&wt, &m3, &h4), Some(pid1.clone()));
        assert!(!base_move_is_safe(&wt, &m2, &m3, &h4), "Cargo.toml in base move must fail closed");

        // Base touching the same file as the thread fails closed even if hunks auto-merge cleanly.
        commit(&wt, "shared.txt", "line1
line2
line3
line4
line5-thread
", "touch bottom of shared");
        let h5 = resolve_oid(&wt, "HEAD").unwrap();
        let pid5 = diff_patch_id(&wt, &m3, &h5).unwrap();
        assert_ne!(pid5, pid1, "content change alters patch-id");
        commit(&repo, "shared.txt", "line1-main
line2
line3
line4
line5
", "touch top of shared");
        let m4 = resolve_oid(&repo, "main").unwrap();
        assert!(test_git(&wt, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "rebase", "main"]).ok);
        let h6 = resolve_oid(&wt, "HEAD").unwrap();
        assert!(!base_move_is_safe(&wt, &m3, &m4, &h6), "overlapping file in base move must fail closed");

        // Non-ancestor or missing base fails closed.
        assert!(!base_move_is_safe(&wt, &m4, &m1, &h6), "backwards base move fails closed");
        assert!(!base_move_is_safe(&wt, "0000000000000000000000000000000000000000", &m4, &h6), "missing old_base fails closed");
    }

    #[test]
    fn base_ahead_and_push_base_handle_ff_up_to_date_nff_and_missing_remote() {
        let dir = temp_home("git-push-base");
        let origin = dir.join("origin.git");
        let local = dir.join("local");
        let other = dir.join("other");
        fs::create_dir_all(&origin).unwrap();
        assert!(test_git(&origin, &["init", "-q", "--bare", "-b", "main"]).ok);
        init_repo(&local);
        assert!(test_git(&local, &["remote", "add", "origin", origin.to_str().unwrap()]).ok);
        assert!(test_git(&local, &["push", "-q", "-u", "origin", "main"]).ok);

        assert_eq!(base_ahead(&local, "main"), None, "up to date");
        assert_eq!(push_base(&local, "main", Duration::from_secs(10)), PushBaseOutcome::UpToDate { base: "main".into() });

        // Local commit ahead of origin/main -> base_ahead reports (1, 0), push_base fast-forwards.
        commit(&local, "a.txt", "one\n", "local one");
        assert_eq!(base_ahead(&local, "main"), Some((1, 0)));
        assert_eq!(
            push_base(&local, "main", Duration::from_secs(10)),
            PushBaseOutcome::Pushed { base: "main".into(), commits: 1 }
        );
        assert_eq!(base_ahead(&local, "main"), None);
        assert_eq!(resolve_oid(&origin, "refs/heads/main").unwrap(), resolve_oid(&local, "refs/heads/main").unwrap());

        // Diverge origin/main via a second clone and local main -> NonFastForward, never force-pushed.
        assert!(test_git(&dir, &["clone", "-q", "-b", "main", origin.to_str().unwrap(), other.to_str().unwrap()]).ok);
        assert!(test_git(&other, &["config", "user.name", "Test"]).ok);
        assert!(test_git(&other, &["config", "user.email", "test@example.com"]).ok);
        commit(&other, "remote.txt", "r\n", "remote move");
        assert!(test_git(&other, &["push", "-q", "origin", "main"]).ok);
        let remote_head = resolve_oid(&origin, "refs/heads/main").unwrap();

        commit(&local, "local.txt", "l\n", "local move");
        let out = push_base(&local, "main", Duration::from_secs(10));
        assert!(matches!(out, PushBaseOutcome::NonFastForward { ref base, .. } if base == "main"), "{out:?}");
        assert!(out.summary().contains("never force-pushes"), "{}", out.summary());
        assert_eq!(resolve_oid(&origin, "refs/heads/main").unwrap(), remote_head, "origin/main must not be overwritten");
        assert_eq!(base_ahead(&local, "main"), Some((1, 1)), "fetch refreshed origin/main behind count");

        // Repo without origin remote returns Failed cleanly.
        let solo = dir.join("solo");
        init_repo(&solo);
        assert!(matches!(push_base(&solo, "main", Duration::from_secs(10)), PushBaseOutcome::Failed { .. }));

        // resolve_base_branch with empty configured base ignores a checked-out feature branch.
        assert!(test_git(&solo, &["checkout", "-q", "-b", "feature/wip"]).ok);
        assert_eq!(resolve_base_branch(&solo, "").as_deref(), Some("main"));
        assert_eq!(resolve_base_branch(&solo, "release").as_deref(), Some("release"));
    }

    #[test]
    fn merge_conflict_with_base_detects_conflicts_without_modifying_worktree() {
        let (home, repo, _m0) = repo_with_base("merge-conflict-base");
        let wt = home.join("wt");
        commit(&repo, "a.txt", "base\n", "add a");
        let base = resolve_oid(&repo, "main").unwrap();
        worktree_add(&repo, "feat", &wt, &base).unwrap();
        commit(&wt, "a.txt", "feat-version\n", "edit a on feat");
        let head = resolve_oid(&wt, "HEAD").unwrap();

        // Base is still an ancestor of head -> no conflict.
        assert_eq!(merge_conflict_with_base(&wt, "main", &head), None);

        // Disjoint commit on main -> clean merge, no conflict.
        commit(&repo, "b.txt", "unrelated\n", "add b on main");
        assert_eq!(merge_conflict_with_base(&wt, "main", &head), None);

        // Conflicting commit on main -> detected without touching worktree.
        commit(&repo, "a.txt", "main-version\n", "edit a on main");
        let main_oid = resolve_oid(&repo, "main").unwrap();
        assert_eq!(merge_conflict_with_base(&wt, "main", &head), Some(main_oid));
        assert_eq!(std::fs::read_to_string(wt.join("a.txt")).unwrap(), "feat-version\n");
    }

    #[test]
    fn try_clean_rebase_fast_path_rebases_cleanly_and_aborts_cleanly_on_conflict() {
        let (home, repo, _m0) = repo_with_base("host-rebase");
        commit(&repo, "shared.txt", "line1\n", "base shared");
        let base0 = resolve_oid(&repo, "main").unwrap();

        // 1. Clean disjoint move on main -> host rebase succeeds in <5s and advances base_oid.
        let wt_clean = home.join("wt-clean");
        worktree_add(&repo, "feat-clean", &wt_clean, &base0).unwrap();
        commit(&wt_clean, "feature.txt", "feature work\n", "add feature");
        let old_head = resolve_head_oid(&wt_clean).unwrap();
        assert!(!base_moved_ahead(&wt_clean, "main", &old_head));

        // Already up to date returns AlreadyUpToDate without mutating HEAD.
        assert!(matches!(
            try_clean_rebase(&wt_clean, "main", Some(&base0), Duration::from_secs(5)),
            HostRebaseOutcome::AlreadyUpToDate { ref head, .. } if head == &old_head
        ));

        let old_patch_id = diff_patch_id(&wt_clean, &base0, &old_head).expect("patch id before rebase");
        commit(&repo, "other.txt", "sibling landed\n", "sibling commit on main");
        let base1 = resolve_oid(&repo, "main").unwrap();
        assert!(base_moved_ahead(&wt_clean, "main", &old_head));

        let started = Instant::now();
        let outcome = try_clean_rebase(&wt_clean, "main", Some(&base0), Duration::from_secs(5));
        assert!(started.elapsed() < Duration::from_secs(5), "host clean rebase must finish in <5s");
        let HostRebaseOutcome::Clean { old_head: oh, new_head, new_base_oid, .. } = outcome else {
            panic!("expected Clean host rebase, got {outcome:?}");
        };
        assert_eq!(oh, old_head);
        assert_ne!(new_head, old_head);
        assert_eq!(new_base_oid, base1);
        assert!(is_ancestor(&wt_clean, &base1, &new_head));
        assert!(!rebase_in_progress(&wt_clean));
        assert_eq!(diff_patch_id(&wt_clean, &new_base_oid, &new_head).as_deref(), Some(old_patch_id.as_str()));
        assert!(base_move_is_safe(&wt_clean, &base0, &new_base_oid, &new_head));

        // 2. Actual textual conflict -> aborts cleanly with 0 stale REBASE_HEAD and restores HEAD.
        let wt_conflict = home.join("wt-conflict");
        worktree_add(&repo, "feat-conflict", &wt_conflict, &base0).unwrap();
        commit(&wt_conflict, "shared.txt", "thread-edit\n", "edit shared on thread");
        let conflict_head = resolve_head_oid(&wt_conflict).unwrap();
        commit(&repo, "shared.txt", "main-edit\n", "edit shared on main");

        let outcome2 = try_clean_rebase(&wt_conflict, "main", Some(&base0), Duration::from_secs(5));
        let HostRebaseOutcome::Conflict { conflicts, .. } = outcome2 else {
            panic!("expected Conflict host rebase, got {outcome2:?}");
        };
        assert!(conflicts.iter().any(|p| p == "shared.txt"), "expected shared.txt in conflicts: {conflicts:?}");
        assert!(!rebase_in_progress(&wt_conflict), "aborted rebase must leave no stale REBASE_HEAD");
        assert_eq!(resolve_head_oid(&wt_conflict).unwrap(), conflict_head, "HEAD must be restored after abort");
        assert_eq!(std::fs::read_to_string(wt_conflict.join("shared.txt")).unwrap(), "thread-edit\n");

        // 3. Dirty worktree is refused without mutating git state.
        std::fs::write(wt_conflict.join("shared.txt"), "dirty-uncommitted\n").unwrap();
        assert!(matches!(
            try_clean_rebase(&wt_conflict, "main", Some(&base0), Duration::from_secs(5)),
            HostRebaseOutcome::Failed { ref reason, .. } if reason.contains("uncommitted")
        ));
    }

    #[test]
    fn try_clean_rebase_replays_only_child_commits_when_parent_was_squash_merged() {
        let (home, repo, base0) = repo_with_base("host-rebase-squash-stack");
        // Parent branch edits shared.txt in two commits.
        let wt_parent = home.join("wt-parent");
        worktree_add(&repo, "feat-parent", &wt_parent, &base0).unwrap();
        commit(&wt_parent, "shared.txt", "step 1\n", "parent 1");
        commit(&wt_parent, "shared.txt", "step 2\n", "parent 2");
        let parent_tip = resolve_head_oid(&wt_parent).unwrap();

        // Child branch forks from parent_tip and edits child.txt.
        let wt_child = home.join("wt-child");
        worktree_add(&repo, "feat-child", &wt_child, &parent_tip).unwrap();
        commit(&wt_child, "child.txt", "child work\n", "child 1");

        // Parent is squash-merged into main with a different commit SHA and slight extra change.
        commit(&repo, "shared.txt", "step 2 (squashed)\n", "squash parent (#131)");
        let main_squash = resolve_oid(&repo, "main").unwrap();

        // With `current_base_oid = Some(&parent_tip)`, `try_clean_rebase` must use `--onto` so
        // parent's commits are not replayed against the squashed main (which would conflict on shared.txt).
        let outcome = try_clean_rebase(&wt_child, "main", Some(&parent_tip), Duration::from_secs(5));
        let HostRebaseOutcome::Clean { new_head, new_base_oid, .. } = outcome else {
            panic!("expected Clean --onto rebase, got {outcome:?}");
        };
        assert_eq!(new_base_oid, main_squash);
        assert!(is_ancestor(&wt_child, &main_squash, &new_head));
        assert_eq!(std::fs::read_to_string(wt_child.join("shared.txt")).unwrap(), "step 2 (squashed)\n");
        assert_eq!(std::fs::read_to_string(wt_child.join("child.txt")).unwrap(), "child work\n");
        let count = git_ok(&wt_child, &["rev-list", "--count", &format!("{main_squash}..{new_head}")]).unwrap();
        assert_eq!(count, "1", "only the child's own commit should remain above main");
    }

    #[test]
    fn base_moved_ahead_matches_pick_rebase_target_when_local_and_origin_diverge() {
        let dir = temp_home("base-moved-diverged");
        let origin = dir.join("origin.git");
        let local = dir.join("local");
        let peer = dir.join("peer");
        fs::create_dir_all(&origin).unwrap();
        assert!(test_git(&origin, &["init", "-q", "--bare", "-b", "main"]).ok);
        init_repo(&local);
        assert!(test_git(&local, &["remote", "add", "origin", origin.to_str().unwrap()]).ok);
        assert!(test_git(&local, &["push", "-q", "-u", "origin", "main"]).ok);

        // Peer advances origin/main; local main commits a different diverged commit.
        assert!(test_git(&dir, &["clone", "-q", origin.to_str().unwrap(), peer.to_str().unwrap()]).ok);
        assert!(test_git(&peer, &["config", "user.name", "Peer"]).ok);
        assert!(test_git(&peer, &["config", "user.email", "peer@example.invalid"]).ok);
        assert!(test_git(&peer, &["config", "commit.gpgsign", "false"]).ok);
        commit(&peer, "remote.txt", "from origin\n", "remote main");
        assert!(test_git(&peer, &["push", "-q", "origin", "main"]).ok);
        commit(&local, "local_only.txt", "diverged local\n", "local main diverged");
        assert!(test_git(&local, &["fetch", "-q", "origin", "main"]).ok);

        // Worktree forked from origin/main (up to date with origin/main, not diverged local main).
        let remote_oid = resolve_oid(&local, "refs/remotes/origin/main").unwrap();
        let wt = dir.join("wt");
        worktree_add(&local, "feat-origin", &wt, &remote_oid).unwrap();
        commit(&wt, "feat.txt", "work\n", "feat commit");
        let head = resolve_head_oid(&wt).unwrap();

        assert!(!base_moved_ahead(&wt, "main", &head), "base_moved_ahead must agree with pick_rebase_target (origin/main)");
        assert!(matches!(
            try_clean_rebase(&wt, "main", Some(&remote_oid), Duration::from_secs(5)),
            HostRebaseOutcome::AlreadyUpToDate { head: ref h, .. } if h == &head
        ));
    }

    #[test]
    fn move_base_to_origin_enforces_all_four_safety_checks_and_supports_undo() {
        let dir = temp_home("move-base-d7");
        let origin = dir.join("origin.git");
        let local = dir.join("local");
        let peer = dir.join("peer");
        fs::create_dir_all(&origin).unwrap();
        assert!(test_git(&origin, &["init", "-q", "--bare", "-b", "main"]).ok);

        init_repo(&local);
        assert!(test_git(&local, &["remote", "add", "origin", origin.to_str().unwrap()]).ok);
        assert!(test_git(&local, &["push", "-q", "-u", "origin", "main"]).ok);

        // Create feature branch, push it, and simulate GitHub merging it on origin/main.
        assert!(test_git(&local, &["checkout", "-q", "-b", "feat"]).ok);
        commit(&local, "feat.txt", "feature work\n", "feat commit");
        assert!(test_git(&local, &["push", "-q", "-u", "origin", "feat"]).ok);
        assert!(test_git(&local, &["checkout", "-q", "main"]).ok);

        // Peer merges feat into origin/main and pushes (so origin/main has both parents).
        assert!(test_git(&dir, &["clone", "-q", origin.to_str().unwrap(), peer.to_str().unwrap()]).ok);
        assert!(test_git(&peer, &["config", "user.name", "Peer"]).ok);
        assert!(test_git(&peer, &["config", "user.email", "peer@example.invalid"]).ok);
        assert!(test_git(&peer, &["config", "commit.gpgsign", "false"]).ok);
        assert!(test_git(&peer, &["merge", "--no-ff", "--no-edit", "origin/feat"]).ok);
        assert!(test_git(&peer, &["push", "-q", "origin", "main"]).ok);

        // Now Loom makes a redundant local merge of `feat` into local `main` (Loom <loom@localhost>).
        assert!(matches!(merge(&local, "main", "feat").unwrap(), MergeOutcome::Merged));
        assert!(test_git(&local, &["fetch", "-q", "origin", "main"]).ok);

        // All 4 checks pass!
        let elig = check_move_base_to_origin(&local, "main");
        assert!(elig.eligible, "redundant Loom merge should pass all 4 checks: {elig:?}");
        assert!(elig.checks.iter().all(|c| c.passed), "{:?}", elig.checks);

        // Check 1 failure: dirty tracked file withholds the offer.
        fs::write(local.join("README.md"), "dirty\n").unwrap();
        let dirty = check_move_base_to_origin(&local, "main");
        assert!(!dirty.eligible && !dirty.checks[0].passed);
        fs::write(local.join("README.md"), "hello\n").unwrap();

        // Pin mismatch refuses to move.
        let wrong_pin = move_base_to_origin(&local, "main", "0000000", &elig.remote_oid, 100);
        assert!(matches!(wrong_pin, MoveBaseOutcome::Refused { .. }), "{wrong_pin:?}");

        // Valid pins move main to origin/main and save a backup ref; Undo restores it.
        let moved = move_base_to_origin(&local, "main", &elig.local_oid, &elig.remote_oid, 100);
        let MoveBaseOutcome::Moved { from, to, backup_ref, .. } = moved else {
            panic!("expected Moved, got {moved:?}");
        };
        assert_eq!(from, elig.local_oid);
        assert_eq!(to, elig.remote_oid);
        assert_eq!(resolve_oid(&local, "refs/heads/main").unwrap(), elig.remote_oid);
        // Undo refuses if expected_current does not match where local main sits now.
        assert!(restore_base_backup(&local, "main", &backup_ref, "0000000").is_err(), "Undo must refuse when local base moved");
        assert_eq!(resolve_oid(&local, "refs/heads/main").unwrap(), elig.remote_oid);
        restore_base_backup(&local, "main", &backup_ref, &elig.remote_oid).unwrap();
        assert_eq!(resolve_oid(&local, "refs/heads/main").unwrap(), elig.local_oid);

        // Check 2 failure: a regular non-Loom commit on local main withholds the offer.
        commit(&local, "hand.txt", "hand edit\n", "hand commit");
        let hand = check_move_base_to_origin(&local, "main");
        assert!(!hand.eligible && !hand.checks[1].passed, "{hand:?}");

        // Check 3 failure: a Loom merge whose branch parent is NOT in origin/main withholds the offer.
        let after_hand = resolve_oid(&local, "refs/heads/main").unwrap();
        assert!(restore_base_backup(&local, "main", &backup_ref, &elig.remote_oid).is_err(), "Undo refuses after new commit on main");
        assert_eq!(resolve_oid(&local, "refs/heads/main").unwrap(), after_hand);
        assert!(test_git(&local, &["reset", "--hard", "-q", &elig.remote_oid]).ok);
        assert!(test_git(&local, &["checkout", "-q", "-b", "unpushed-feat"]).ok);
        commit(&local, "unpushed.txt", "only local\n", "unpushed commit");
        assert!(test_git(&local, &["checkout", "-q", "main"]).ok);
        assert!(matches!(merge(&local, "main", "unpushed-feat").unwrap(), MergeOutcome::Merged));
        let unpushed = check_move_base_to_origin(&local, "main");
        assert!(!unpushed.eligible && !unpushed.checks[2].passed, "{unpushed:?}");
    }

    #[test]
    fn configured_identity_reads_global_and_local_precedence_and_ignores_dev_null_extra_env() {
        let dir = temp_home("git-configured-ident");
        let repo = dir.join("repo");
        init_repo(&repo);
        assert!(test_git(&repo, &["config", "--unset", "user.name"]).ok);
        assert!(test_git(&repo, &["config", "--unset", "user.email"]).ok);

        let global_cfg = dir.join("fake.gitconfig");
        fs::write(&global_cfg, "[user]\n\tname = Alex Rivera\n\temail = alex@example.com\n").unwrap();

        // Reads identity from global gitconfig when local repo config has none.
        let from_global = configured_identity_with_env(
            &repo,
            &[("GIT_CONFIG_GLOBAL".into(), global_cfg.to_string_lossy().into_owned())],
        );
        assert_eq!(
            from_global,
            GitIdentity { name: Some("Alex Rivera".into()), email: Some("alex@example.com".into()) }
        );

        // Local repo config overrides global config.
        assert!(test_git(&repo, &["config", "user.email", "repo-local@example.com"]).ok);
        let with_local = configured_identity_with_env(
            &repo,
            &[("GIT_CONFIG_GLOBAL".into(), global_cfg.to_string_lossy().into_owned())],
        );
        assert_eq!(
            with_local,
            GitIdentity { name: Some("Alex Rivera".into()), email: Some("repo-local@example.com".into()) }
        );

        // `GIT_CONFIG_GLOBAL=/dev/null` inside extra_env does not mask local config or earlier global config.
        let with_dev_null = configured_identity_with_env(
            &repo,
            &[
                ("GIT_CONFIG_GLOBAL".into(), global_cfg.to_string_lossy().into_owned()),
                ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
            ],
        );
        assert_eq!(with_dev_null.name.as_deref(), Some("Alex Rivera"));
        assert_eq!(with_dev_null.email.as_deref(), Some("repo-local@example.com"));

        // A project PATH chooses the git that answers.
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("git"), "#!/bin/sh\nprintf 'user.name\\nFrom Project Git\\0'\n").unwrap();
        fs::set_permissions(bin.join("git"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let from_path = configured_identity_with_env(&repo, &[("PATH".into(), format!("{}:/usr/bin:/bin", bin.display()))]);
        assert_eq!(from_path.name.as_deref(), Some("From Project Git"));

        // A git inside the checkout never runs, by a relative or an absolute entry.
        fs::create_dir_all(repo.join("bin")).unwrap();
        fs::copy(bin.join("git"), repo.join("bin/git")).unwrap();
        for entry in ["bin".to_owned(), String::new(), repo.join("bin").display().to_string()] {
            let own = configured_identity_with_env(&repo, &[("PATH".into(), entry.clone())]);
            assert_eq!(own.email.as_deref(), Some("repo-local@example.com"), "PATH entry {entry:?}");
        }
    }

    #[test]
    fn modified_files_against_base_uses_merge_base_diff() {
        let dir = temp_home("git-modified-files-against-base");
        let repo = dir.join("repo");
        init_repo(&repo);
        // Create a feature branch and modify `feat.rs`.
        assert!(test_git(&repo, &["checkout", "-q", "-b", "feat"]).ok);
        commit(&repo, "feat.rs", "pub fn feat() {}\n", "feat commit");
        // Advance `main` with an unrelated commit (`main_only.rs`).
        assert!(test_git(&repo, &["checkout", "-q", "main"]).ok);
        commit(&repo, "main_only.rs", "pub fn main_only() {}\n", "main commit");
        // Switch back to `feat` and check modified files against `main`.
        assert!(test_git(&repo, &["checkout", "-q", "feat"]).ok);
        let files = modified_files_against_base(&repo, "main", None);
        assert_eq!(files, vec!["feat.rs".to_owned()]);
    }

    #[test]
    fn cleanup_stale_rebase_refs_prunes_orphaned_pseudo_refs_and_unblocks_try_clean_rebase() {
        let (home, repo, _m0) = repo_with_base("stale-rebase-refs");
        commit(&repo, "shared.txt", "line1\n", "base shared");
        let base0 = resolve_oid(&repo, "main").unwrap();

        let wt = home.join("wt-stale");
        worktree_add(&repo, "feat-stale", &wt, &base0).unwrap();
        commit(&wt, "feature.txt", "feature work\n", "add feature");
        let head = resolve_head_oid(&wt).unwrap();
        commit(&repo, "other.txt", "sibling landed\n", "sibling commit on main");
        let base1 = resolve_oid(&repo, "main").unwrap();

        let git_dir = resolve_git_dir(&wt).expect("worktree git dir");
        for name in ["REBASE_HEAD", "CHERRY_PICK_HEAD", "AUTO_MERGE", "MERGE_RR"] {
            fs::write(git_dir.join(name), format!("{head}\n")).unwrap();
        }
        assert!(rebase_in_progress(&wt), "strict rebase_in_progress detects stale REBASE_HEAD before cleanup");

        // try_clean_rebase prunes the stale pseudo-refs and rebases cleanly.
        let outcome = try_clean_rebase(&wt, "main", Some(&base0), Duration::from_secs(5));
        let HostRebaseOutcome::Clean { new_base_oid, .. } = outcome else {
            panic!("expected Clean host rebase after pruning stale refs, got {outcome:?}");
        };
        assert_eq!(new_base_oid, base1);
        assert!(!rebase_in_progress(&wt));
        // Note: Git's `merge-ort` rebase strategy creates a fresh `AUTO_MERGE` during rebase;
        // verify the stale rebase/cherry-pick/rerere markers are gone after try_clean_rebase.
        for name in ["REBASE_HEAD", "CHERRY_PICK_HEAD", "MERGE_RR"] {
            assert!(!git_dir.join(name).exists(), "{name} should be pruned");
        }

        // Direct cleanup removes all four stale files and leaves `git commit --amend` working.
        let new_head = resolve_head_oid(&wt).unwrap();
        for name in ["REBASE_HEAD", "CHERRY_PICK_HEAD", "AUTO_MERGE", "MERGE_RR"] {
            fs::write(git_dir.join(name), format!("{new_head}\n")).unwrap();
        }
        let removed = cleanup_stale_rebase_refs(&wt);
        assert_eq!(removed, vec!["REBASE_HEAD", "CHERRY_PICK_HEAD", "AUTO_MERGE", "MERGE_RR"]);
        for name in ["REBASE_HEAD", "CHERRY_PICK_HEAD", "AUTO_MERGE", "MERGE_RR"] {
            assert!(!git_dir.join(name).exists(), "{name} should be removed by direct cleanup");
        }
        assert!(test_git(&wt, &["commit", "--amend", "--no-edit"]).ok);
    }

    #[test]
    fn cleanup_stale_rebase_refs_preserves_active_rebase_merge_and_cherry_pick_conflicts() {
        let (home, repo, _m0) = repo_with_base("active-git-ops");
        commit(&repo, "shared.txt", "line1\n", "base shared");
        let base0 = resolve_oid(&repo, "main").unwrap();

        // 1. Real in-progress rebase (`rebase-merge` present) is NOT pruned and blocks try_clean_rebase.
        let wt_rebase = home.join("wt-active-rebase");
        worktree_add(&repo, "feat-active-rebase", &wt_rebase, &base0).unwrap();
        commit(&wt_rebase, "feat.txt", "work\n", "feat commit");
        let rebase_head_oid = resolve_head_oid(&wt_rebase).unwrap();
        let rebase_git_dir = resolve_git_dir(&wt_rebase).expect("worktree git dir");
        fs::create_dir_all(rebase_git_dir.join("rebase-merge")).unwrap();
        for name in ["REBASE_HEAD", "CHERRY_PICK_HEAD", "AUTO_MERGE", "MERGE_RR"] {
            fs::write(rebase_git_dir.join(name), format!("{rebase_head_oid}\n")).unwrap();
        }
        assert!(cleanup_stale_rebase_refs(&wt_rebase).is_empty());
        for name in ["REBASE_HEAD", "CHERRY_PICK_HEAD", "AUTO_MERGE", "MERGE_RR"] {
            assert!(rebase_git_dir.join(name).exists(), "{name} must not be pruned during active rebase");
        }
        assert!(matches!(
            try_clean_rebase(&wt_rebase, "main", Some(&base0), Duration::from_secs(5)),
            HostRebaseOutcome::Failed { ref reason, .. } if reason.contains("already in progress")
        ));

        // 2. Real in-progress merge (`MERGE_HEAD` present) is NOT pruned and blocks try_clean_rebase.
        let wt_merge = home.join("wt-active-merge");
        worktree_add(&repo, "feat-active-merge", &wt_merge, &base0).unwrap();
        let merge_git_dir = resolve_git_dir(&wt_merge).expect("worktree git dir");
        fs::write(merge_git_dir.join("MERGE_HEAD"), format!("{base0}\n")).unwrap();
        fs::write(merge_git_dir.join("AUTO_MERGE"), format!("{base0}\n")).unwrap();
        fs::write(merge_git_dir.join("MERGE_RR"), format!("{base0}\n")).unwrap();
        assert!(cleanup_stale_rebase_refs(&wt_merge).is_empty());
        assert!(merge_git_dir.join("MERGE_HEAD").exists());
        assert!(merge_git_dir.join("AUTO_MERGE").exists());
        assert!(merge_git_dir.join("MERGE_RR").exists());
        assert!(matches!(
            try_clean_rebase(&wt_merge, "main", Some(&base0), Duration::from_secs(5)),
            HostRebaseOutcome::Failed { ref reason, .. } if reason.contains("already in progress")
        ));

        // 3. Real single-commit `git cherry-pick` conflict (no `sequencer` dir) is NOT pruned
        // either while unmerged or after staging resolution before committing, and blocks try_clean_rebase.
        commit(&repo, "shared.txt", "main-edit\n", "main conflicting edit");
        let main_conflict_oid = resolve_oid(&repo, "main").unwrap();
        let wt_cp = home.join("wt-active-cp");
        worktree_add(&repo, "feat-active-cp", &wt_cp, &base0).unwrap();
        commit(&wt_cp, "shared.txt", "branch-edit\n", "branch conflicting edit");
        let cp_out = test_git(&wt_cp, &["cherry-pick", &main_conflict_oid]);
        assert!(!cp_out.ok, "cherry-pick should hit a textual conflict");

        let cp_git_dir = resolve_git_dir(&wt_cp).expect("worktree git dir");
        assert!(cp_git_dir.join("CHERRY_PICK_HEAD").exists());
        assert!(!cp_git_dir.join("sequencer").exists(), "single-commit cherry-pick has no sequencer dir");
        assert!(cleanup_stale_rebase_refs(&wt_cp).is_empty());
        assert!(cp_git_dir.join("CHERRY_PICK_HEAD").exists());
        assert!(matches!(
            try_clean_rebase(&wt_cp, "main", Some(&base0), Duration::from_secs(5)),
            HostRebaseOutcome::Failed { .. }
        ));

        // Even after resolving & staging the conflict (`git add`), before `git commit`,
        // `CHERRY_PICK_HEAD` must still be preserved.
        fs::write(wt_cp.join("shared.txt"), "resolved\n").unwrap();
        assert!(test_git(&wt_cp, &["add", "shared.txt"]).ok);
        assert!(cleanup_stale_rebase_refs(&wt_cp).is_empty());
        assert!(cp_git_dir.join("CHERRY_PICK_HEAD").exists());
        assert!(matches!(
            try_clean_rebase(&wt_cp, "main", Some(&base0), Duration::from_secs(5)),
            HostRebaseOutcome::Failed { .. }
        ));
    }

    /// A sibling as Auto-pilot sees it: worktree, base branch name, recorded head.
    type Sibling = (PathBuf, String, String);

    fn out(dir: &Path, args: &[&str]) -> String {
        let o = test_git(dir, args);
        assert!(o.ok, "git {args:?}: {}", o.stderr);
        o.stdout.trim().to_owned()
    }

    /// A commit with the root's tree and these parents, on no branch.
    fn bare_commit(repo: &Path, parents: &[&str], msg: &str) -> String {
        let mut args = vec!["-c", "user.name=T", "-c", "user.email=t@example.invalid", "commit-tree", "HEAD^{tree}", "-m", msg];
        for p in parents {
            args.extend(["-p", p]);
        }
        out(repo, &args)
    }

    fn sibling(repo: &Path, wt: PathBuf, branch: &str, at: &str) -> Sibling {
        out(repo, &["worktree", "add", "-q", "--no-checkout", "-b", branch, wt.to_str().unwrap(), at]);
        (wt, "main".to_owned(), at.to_owned())
    }

    fn head_refs(branches: &[&str]) -> Vec<String> {
        branches.iter().map(|b| format!("refs/heads/{b}")).collect()
    }

    /// The shared check must agree with the check it replaces, asked once per sibling.
    fn assert_same_as_single(repo: &Path, base: &str, refs: &[String], siblings: &[Sibling], what: &str) -> Vec<bool> {
        let many = base_moved_ahead_many(repo, base, refs);
        siblings
            .iter()
            .map(|(wt, b, head)| {
                let old = base_moved_ahead(wt, b, head);
                assert_eq!(many(wt, b, head), old, "{what}: {} on {b} at {head}", wt.display());
                old
            })
            .collect()
    }

    /// Which siblings the walk itself answers: after it ran, the base goes back to the root commit, so
    /// the single check would say "not moved" for every one of them.
    fn answered_by_walk(repo: &Path, refs: &[String], siblings: &[Sibling], root: &str) -> Vec<bool> {
        let many = base_moved_ahead_many(repo, "main", refs);
        many(&siblings[0].0, "main", &siblings[0].2);
        let main = out(repo, &["rev-parse", "main"]);
        out(repo, &["update-ref", "refs/heads/main", root]);
        let got = siblings.iter().map(|(wt, b, head)| many(wt, b, head)).collect();
        out(repo, &["update-ref", "refs/heads/main", &main]);
        got
    }

    /// A worktree of another clone: it has the same commit, but its own `main` did not move.
    fn same_commit_in_another_clone(home: &Path, repo: &Path, branch: &str) -> PathBuf {
        let clone = home.join("clone");
        out(home, &["clone", "-q", repo.to_str().unwrap(), clone.to_str().unwrap()]);
        out(&clone, &["remote", "remove", "origin"]);
        out(&clone, &["fetch", "-q", repo.to_str().unwrap(), &format!("refs/heads/{branch}")]);
        sibling(&clone, home.join("foreign-wt"), branch, "FETCH_HEAD").0
    }

    fn odd_names_and_repositories_agree(home: &Path, repo: &Path, refs: &[String], sib: &[Sibling]) {
        let new_main = &out(repo, &["rev-parse", "main"]);
        // Base names that are not a local branch, or mean another commit in each worktree.
        out(repo, &["update-ref", "refs/tags/v1", new_main]);
        out(repo, &["update-ref", "refs/remotes/origin/remote-only", new_main]);
        for base in ["HEAD", "v1", "remote-only", "no-such-branch", "", "main~0", new_main] {
            let on: Vec<Sibling> = sib.iter().map(|(w, _, h)| (w.clone(), base.to_owned(), h.clone())).collect();
            assert_same_as_single(repo, base, refs, &on, base);
        }
        // The project's own checkout is missing or is not a repository.
        assert_same_as_single(&home.join("nowhere"), "main", refs, sib, "no repo");
        assert_same_as_single(home, "main", refs, sib, "not a repo");
        let before = assert_same_as_single(repo, "main", refs, sib, "before");
        // One branch that points at a commit git cannot read must not change the answer for the others.
        fs::write(repo.join(".git/refs/heads/loom/dangling"), "1234567890123456789012345678901234567890\n").unwrap();
        let mut refs = refs.to_vec();
        refs.push("refs/heads/loom/dangling".into());
        assert_eq!(assert_same_as_single(repo, "main", &refs, sib, "dangling ref"), before);
    }

    #[test]
    fn shared_base_check_agrees_with_the_single_check_in_every_odd_case() {
        let home = temp_home("base-many");
        let repo = home.join("repo");
        init_repo(&repo);
        let root = out(&repo, &["rev-parse", "main"]);
        let new_main = bare_commit(&repo, &[&root], "landed");
        let work = |n: &str| bare_commit(&repo, &[&root], n);
        let fresh = bare_commit(&repo, &[&new_main], "fresh");
        let mut sib = Vec::new();
        let mut names = Vec::new();
        let mut add = |name: &str, branch: &str, at: &str| {
            sib.push(sibling(&repo, home.join(name), branch, at));
            names.push(branch.to_owned());
            sib.len() - 1
        };
        let plain = add("plain", "loom/plain", &work("plain"));
        let odd = add("odd", "loom/{a}+$(b)'!%", &work("odd"));
        let has_base = add("fresh", "loom/fresh", &fresh);
        let detached = add("detached", "loom/detached", &work("detached"));
        let deleted = add("deleted", "loom/deleted", &work("deleted"));
        let head_differs = add("differs", "loom/differs", &work("differs"));
        let gone_dir = add("gone", "loom/gone", &work("gone"));
        let no_gitdir = add("nogitdir", "loom/nogitdir", &work("nogitdir"));
        let bad_head = add("badhead", "loom/badhead", &work("badhead"));
        let bad_config = add("badconfig", "loom/badconfig", &work("badconfig"));
        let other_base = add("dev", "loom/dev", &work("dev"));
        let foreign = add("foreign", "loom/foreign", &work("foreign"));
        let empty = add("empty", "loom/empty", &work("empty"));
        let unknown = add("unknown", "loom/unknown", &work("unknown"));

        sib[foreign].0 = same_commit_in_another_clone(&home, &repo, "loom/foreign");

        out(&repo, &["update-ref", "refs/heads/main", &new_main]);
        out(&repo, &["update-ref", "refs/heads/dev", &root]);
        sib[other_base].1 = "dev".into();
        let loose = work("loose");
        out(&sib[detached].0, &["update-ref", "--no-deref", "HEAD", &loose]);
        out(&sib[detached].0, &["checkout", "-q", "--detach", &loose]);
        sib[detached].2 = loose;
        out(&repo, &["update-ref", "-d", "refs/heads/loom/deleted"]);
        sib[head_differs].2 = fresh; // the branch ref lacks the base, the recorded head has it
        fs::remove_dir_all(&sib[gone_dir].0).unwrap();
        let admin = |wt: &Path| fs::read_to_string(wt.join(".git")).unwrap().trim().strip_prefix("gitdir: ").map(PathBuf::from).unwrap();
        fs::remove_dir_all(admin(&sib[no_gitdir].0)).unwrap();
        fs::write(admin(&sib[bad_head].0).join("HEAD"), "garbage\n").unwrap();
        out(&repo, &["config", "extensions.worktreeConfig", "true"]);
        fs::write(admin(&sib[bad_config].0).join("config.worktree"), "[broken\n").unwrap();
        sib[empty].2 = String::new();
        sib[unknown].2 = "1234567890123456789012345678901234567890".into();

        // Names that read as patterns or options cannot be branches, but a damaged record can hold them.
        let mut refs = head_refs(&names.iter().map(String::as_str).collect::<Vec<_>>());
        refs.extend(head_refs(&["*", "loom/[a-z]*", "loom/pl?in", "", "--contains", "loom/never", "\\"]));

        let old = assert_same_as_single(&repo, "main", &refs, &sib, "odd cases");
        let expect_moved = [plain, odd, detached, deleted, unknown];
        for (i, moved) in old.iter().enumerate() {
            assert_eq!(*moved, expect_moved.contains(&i), "sibling {i} ({:?})", sib[i]);
        }
        let walked = answered_by_walk(&repo, &refs, &sib, &root);
        for (i, w) in walked.iter().enumerate() {
            // An unknown head is "moved" at any base: git cannot find it. The rest must come from the walk.
            assert_eq!(*w, [plain, odd, unknown].contains(&i), "walk answer for sibling {i} ({:?})", sib[i]);
        }
        assert!(!old[has_base] && !old[foreign] && !old[other_base] && !old[bad_head] && !old[bad_config]);

        odd_names_and_repositories_agree(&home, &repo, &refs, &sib);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn shared_base_check_survives_refs_that_move_while_it_is_used() {
        let home = temp_home("base-many-race");
        let repo = home.join("repo");
        init_repo(&repo);
        let root = out(&repo, &["rev-parse", "main"]);
        let main1 = bare_commit(&repo, &[&root], "landed 1");
        let main2 = bare_commit(&repo, &[&main1], "landed 2");
        let mut sib: Vec<Sibling> = (0..3).map(|i| sibling(&repo, home.join(format!("w{i}")), &format!("loom/w{i}"), &bare_commit(&repo, &[&root], &format!("w{i}")))).collect();
        sib.push(sibling(&repo, home.join("w3"), "loom/w3", &bare_commit(&repo, &[&main1], "w3")));
        out(&repo, &["update-ref", "refs/heads/main", &main1]);
        let refs = head_refs(&["loom/w0", "loom/w1", "loom/w2", "loom/w3"]);
        let many = base_moved_ahead_many(&repo, "main", &refs);
        assert!(many(&sib[0].0, "main", &sib[0].2));
        // The base moves on after the walk: nothing it said becomes wrong, and w3 is asked again.
        out(&repo, &["update-ref", "refs/heads/main", &main2]);
        for (wt, b, head) in &sib {
            assert!(base_moved_ahead(wt, b, head) && many(wt, b, head));
        }
        // A branch gets the base after the walk: its new head is asked again, its old head still lacks it.
        let rebased = bare_commit(&repo, &[&main2], "w1 rebased");
        out(&repo, &["update-ref", "refs/heads/loom/w1", &rebased]);
        assert!(!many(&sib[1].0, "main", &rebased));
        assert!(many(&sib[1].0, "main", &sib[1].2));
        // A branch and its worktree go away after the walk: same answer as asking git now.
        out(&repo, &["update-ref", "-d", "refs/heads/loom/w2"]);
        fs::remove_dir_all(repo.join(".git/worktrees/w2")).unwrap();
        assert_eq!(many(&sib[2].0, "main", &sib[2].2), base_moved_ahead(&sib[2].0, "main", &sib[2].2));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn shared_base_check_agrees_with_the_single_check_on_random_repositories() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut rnd = move |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n as u64) as usize
        };
        let home = temp_home("base-many-random");
        let repo = home.join("repo");
        init_repo(&repo);
        // Two unrelated histories, with branches and merges. Dates tie, as they do in quick real work.
        let mut commits = vec![out(&repo, &["rev-parse", "main"]), bare_commit(&repo, &[], "other root")];
        for i in 0..30 {
            let a = commits[rnd(commits.len())].clone();
            let b = commits[rnd(commits.len())].clone();
            let parents: Vec<&str> = if a != b && rnd(3) == 0 { vec![&a, &b] } else { vec![&a] };
            commits.push(bare_commit(&repo, &parents, &format!("c{i}")));
        }
        out(&repo, &["checkout", "-q", "--detach"]);
        let names = ["loom/a", "loom/b", "loom/b2", "x", "loom/a-b"];
        let wts: Vec<PathBuf> = names.iter().enumerate().map(|(i, n)| sibling(&repo, home.join(format!("w{i}")), n, &commits[0]).0).collect();
        let refs = head_refs(&names);
        let (mut moved, mut current) = (0, 0);
        for round in 0..40 {
            for r in ["refs/heads/main", "refs/remotes/origin/main"] {
                if rnd(5) == 0 { test_git(&repo, &["update-ref", "-d", r]); } else { out(&repo, &["update-ref", r, &commits[rnd(commits.len())]]); }
            }
            let sib: Vec<Sibling> = names.iter().zip(&wts).map(|(n, wt)| {
                let (tip, other) = (commits[rnd(commits.len())].clone(), commits[rnd(commits.len())].clone());
                let r = format!("refs/heads/{n}");
                match rnd(6) {
                    0 => { test_git(&repo, &["update-ref", "-d", &r]); (wt.clone(), "main".into(), tip) }
                    1 => { out(&repo, &["update-ref", &r, &tip]); (wt.clone(), "main".into(), other) }
                    _ => { out(&repo, &["update-ref", &r, &tip]); (wt.clone(), "main".into(), tip) }
                }
            }).collect();
            for m in assert_same_as_single(&repo, "main", &refs, &sib, &format!("round {round}")) {
                if m { moved += 1 } else { current += 1 }
            }
        }
        assert!(moved > 40 && current > 20, "both answers must be exercised: moved {moved}, not moved {current}");
        let _ = fs::remove_dir_all(&home);
    }
}
