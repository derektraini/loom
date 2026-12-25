//! Finding the user's CLIs (amendment A3).
//!
//! A Finder-launched `.app` gets a minimal `PATH` (`/usr/bin:/bin:/usr/sbin:/sbin`), so a plain
//! PATH lookup misses `~/.local/bin/pi`. Resolution order:
//!
//! 1. the override env var (such as `LOOM_PI_BIN`): source `env`
//! 2. an explicit path from the app's config: source `config`
//! 3. the current `PATH`: source `path`
//! 4. the login shell's `PATH` (`$SHELL -lc 'printf %s "$PATH"'`, 3 s timeout, cached): `login-shell`
//! 5. common install prefixes: source `prefix:<dir>`
//!
//! An override (1, 2) is authoritative: it is returned even when the file is missing so the probe
//! can say so instead of silently running some other binary.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

/// Set to any non-empty value to skip running the login shell (tests, sandboxes).
pub const NO_LOGIN_SHELL_ENV: &str = "LOOM_NO_LOGIN_SHELL";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    pub path: PathBuf,
    /// `env`, `config`, `path`, `login-shell` or `prefix:<dir>`.
    pub source: String,
}

/// Everything resolution looks at, injectable for tests.
#[derive(Clone, Debug, Default)]
pub struct Lookup {
    /// Value of the override env var, if set.
    pub env_override: Option<String>,
    /// Explicit path from the app's config.
    pub config: Option<PathBuf>,
    /// The current `PATH`.
    pub path: Option<String>,
    /// The login shell's `PATH`.
    pub login_path: Option<String>,
    pub prefixes: Vec<PathBuf>,
}

/// Resolve `name` (`pi`, `gh`) for this process. See the module docs for the order.
pub fn resolve_bin(name: &str, env_override_var: &str, config: Option<&Path>) -> Option<Resolved> {
    // Cheap sources first so the login shell is only started when they miss.
    let mut lookup = Lookup {
        env_override: std::env::var(env_override_var).ok().filter(|s| !s.trim().is_empty()),
        config: config.map(Path::to_path_buf),
        path: std::env::var("PATH").ok(),
        login_path: None,
        prefixes: Vec::new(),
    };
    if let Some(found) = resolve_bin_with(name, &lookup) {
        return Some(found);
    }
    lookup.login_path = login_shell_path().map(str::to_string);
    lookup.prefixes = common_prefixes();
    resolve_bin_with(name, &lookup)
}

pub fn resolve_bin_with(name: &str, lookup: &Lookup) -> Option<Resolved> {
    if let Some(p) = lookup.env_override.as_deref().filter(|s| !s.trim().is_empty()) {
        return Some(Resolved { path: absolute(Path::new(p)), source: "env".into() });
    }
    if let Some(p) = lookup.config.as_deref().filter(|p| !p.as_os_str().is_empty()) {
        return Some(Resolved { path: absolute(p), source: "config".into() });
    }
    if let Some(path) = find_in_path(name, lookup.path.as_deref()) {
        return Some(Resolved { path, source: "path".into() });
    }
    if let Some(path) = find_in_path(name, lookup.login_path.as_deref()) {
        return Some(Resolved { path, source: "login-shell".into() });
    }
    for dir in &lookup.prefixes {
        let candidate = dir.join(name);
        if is_executable(&candidate) {
            return Some(Resolved { path: absolute(&candidate), source: format!("prefix:{}", dir.display()) });
        }
    }
    None
}

pub fn is_executable(p: &Path) -> bool {
    std::fs::metadata(p).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

fn find_in_path(name: &str, path: Option<&str>) -> Option<PathBuf> {
    for dir in path?.split(':').filter(|d| !d.is_empty()) {
        let candidate = Path::new(dir).join(name);
        if is_executable(&candidate) {
            return Some(absolute(&candidate));
        }
    }
    None
}

fn absolute(p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().map(|d| d.join(p)).unwrap_or_else(|_| p.to_path_buf())
    }
}

/// Places the CLIs are commonly installed, in priority order.
pub fn common_prefixes() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut v = Vec::new();
    let home_rel = |rel: &str, v: &mut Vec<PathBuf>| {
        if let Some(h) = &home {
            v.push(h.join(rel));
        }
    };
    home_rel(".local/bin", &mut v);
    v.push(PathBuf::from("/opt/homebrew/bin"));
    v.push(PathBuf::from("/usr/local/bin"));
    home_rel(".npm-global/bin", &mut v);
    home_rel(".local/node/bin", &mut v);
    home_rel(".bun/bin", &mut v);
    v
}

static LOGIN_PATH_CACHE: OnceLock<Option<String>> = OnceLock::new();

/// `PATH` as the user's login shell sees it. Runs the shell once (3 s timeout) and caches the
/// answer for the life of the process; `None` when it cannot be determined.
pub fn login_shell_path() -> Option<&'static str> {
    LOGIN_PATH_CACHE
        .get_or_init(|| {
            if std::env::var_os(NO_LOGIN_SHELL_ENV).is_some_and(|v| !v.is_empty()) {
                return None;
            }
            let shell = std::env::var("SHELL").ok().filter(|s| s.starts_with('/')).unwrap_or_else(|| "/bin/zsh".to_string());
            query_login_shell(Path::new(&shell), Duration::from_secs(3))
        })
        .as_deref()
}

/// Non-blocking read of [`login_shell_path`]: returns `Some(path_opt)` once populated, or `None`
/// if the login shell probe has not finished yet. Never blocks the caller (safe on the UI thread).
pub fn try_login_shell_path() -> Option<Option<&'static str>> {
    LOGIN_PATH_CACHE.get().map(Option::as_deref)
}

/// Warm [`login_shell_path`] once on a detached background thread so UI-thread callers never block.
pub fn warm_login_shell_path() {
    static WARMED: OnceLock<()> = OnceLock::new();
    if LOGIN_PATH_CACHE.get().is_some() {
        return;
    }
    WARMED.get_or_init(|| {
        let _ = std::thread::Builder::new().name("loom-login-path".into()).spawn(|| {
            let _ = login_shell_path();
        });
    });
}

const MARK_START: &str = "__LOOM_PATH_START__";
const MARK_END: &str = "__LOOM_PATH_END__";

/// Ask `shell` for its login `PATH`. Markers fence the value off from anything rc files print.
pub fn query_login_shell(shell: &Path, timeout: Duration) -> Option<String> {
    let script = format!("printf '{MARK_START}%s{MARK_END}' \"$PATH\"");
    let current = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into());
    let spec = crate::proc::SpawnSpec {
        bin: shell.to_path_buf(),
        args: vec!["-lc".into(), script],
        path_env: Some(current),
        ..Default::default()
    };
    let crate::proc::Spawned { proc, stdin, mut stdout, mut stderr } = crate::proc::spawn(&spec).ok()?;
    drop(stdin);
    let reader = std::thread::spawn(move || {
        use std::io::Read;
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        bytes
    });
    std::thread::spawn(move || {
        use std::io::Read;
        let mut sink = Vec::new();
        let _ = stderr.read_to_end(&mut sink);
    });
    if proc.wait_timeout(timeout).is_none() {
        proc.terminate();
        return None;
    }
    proc.clear_group();
    let out = String::from_utf8_lossy(&reader.join().ok()?).into_owned();
    let start = out.rfind(MARK_START)? + MARK_START.len();
    let end = out[start..].find(MARK_END)? + start;
    let path = out[start..end].trim();
    if path.is_empty() { None } else { Some(path.to_string()) }
}

/// Merge PATH-style lists, first occurrence wins, empty entries dropped.
pub fn merge_paths(lists: &[&str]) -> String {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<&str> = Vec::new();
    for list in lists {
        for dir in list.split(':').filter(|d| !d.is_empty()) {
            if seen.insert(dir) {
                out.push(dir);
            }
        }
    }
    out.join(":")
}

/// `PATH` handed to every spawned child: the current `PATH` followed by whatever the login shell
/// adds, so workers find `git`, `node` and friends even when the app was launched from Finder.
/// Everything else in the environment (HOME, auth) is inherited untouched.
pub fn child_path_env() -> String {
    static CACHE: OnceLock<String> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let current = std::env::var("PATH").unwrap_or_default();
            merge_paths(&[&current, login_shell_path().unwrap_or(""), "/usr/bin:/bin:/usr/sbin:/sbin"])
        })
        .clone()
}

/// Apple's `/usr/bin/git` is a stub that asks `xcrun` for the real git on every call, which costs
/// about three times the CPU of the git command itself.
const GIT_STUB: &str = "/usr/bin/git";

/// The `git` to run for Loom's own commands: the one `PATH` finds, with Apple's stub replaced by
/// the git it would start. Asks `xcrun` once per process, and falls back to plain `git` when there
/// is no answer or that git has since gone (an Xcode update). Use plain `git` where the user's
/// hooks run, because the stub also sets `SDKROOT` and similar variables that a hook may read.
pub fn git_program() -> PathBuf {
    static REAL: OnceLock<Option<PathBuf>> = OnceLock::new();
    REAL.get_or_init(|| {
        let path = std::env::var("PATH").unwrap_or_default();
        git_behind_stub(&path, || {
            let spec = crate::proc::SpawnSpec { bin: "/usr/bin/xcrun".into(), args: vec!["-f".into(), "git".into()], path_env: Some(path.clone()), ..Default::default() };
            let (code, out, _) = crate::proc::run_spec_capture(&spec, Duration::from_secs(5)).ok()?;
            (code == Some(0)).then(|| PathBuf::from(out.trim()))
        })
    })
    .as_ref()
    .filter(|p| is_executable(p))
    .cloned()
    .unwrap_or_else(|| "git".into())
}

/// The git `find` names, only when `git` on `path` is Apple's stub.
fn git_behind_stub(path: &str, find: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let first = path.split(':').filter(|d| !d.is_empty()).map(|d| Path::new(d).join("git")).find(|p| is_executable(p))?;
    (first == Path::new(GIT_STUB)).then(find).flatten().filter(|p| p.is_absolute() && p != Path::new(GIT_STUB))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A scratch directory that is removed when the test ends.
    struct TempDir(PathBuf);

    impl std::ops::Deref for TempDir {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn temp_dir(tag: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!("loom-resolve-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    fn plant(dir: &Path, name: &str, mode: u32) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let p = dir.join(name);
        fs::write(&p, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(mode)).unwrap();
        p
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn only_apples_git_stub_is_replaced() {
        let dir = temp_dir("git-stub");
        let own = plant(&dir.join("own"), "git", 0o755);
        let real = || Some(PathBuf::from("/real/git"));
        assert_eq!(git_behind_stub("/usr/bin:/bin", real), Some(PathBuf::from("/real/git")));
        // The user's own git comes first on PATH: keep it, and never ask xcrun.
        let path = format!("{}:/usr/bin", own.parent().unwrap().display());
        assert_eq!(git_behind_stub(&path, || panic!("asked xcrun")), None);
        // No developer tools, or an answer that is the stub again.
        assert_eq!(git_behind_stub("/usr/bin", || None), None);
        assert_eq!(git_behind_stub("/usr/bin", || Some(PathBuf::from(GIT_STUB))), None);
        assert_eq!(git_behind_stub("/usr/bin", || Some(PathBuf::new())), None);
    }

    #[test]
    fn git_program_runs() {
        let (code, out) = crate::proc::run_capture(&git_program(), &["--version"], Duration::from_secs(20)).unwrap();
        assert_eq!(code, Some(0));
        assert!(out.starts_with("git version"), "{out}");
    }

    #[test]
    fn minimal_path_still_finds_a_binary_in_a_prefix() {
        let root = temp_dir("prefix");
        let planted = plant(&root.join("fake-home/.local/bin"), "pi", 0o755);
        let lookup = Lookup {
            path: Some("/usr/bin:/bin".into()),
            prefixes: vec![root.join("nope"), root.join("fake-home/.local/bin")],
            ..Default::default()
        };
        let got = resolve_bin_with("pi", &lookup).unwrap();
        assert_eq!(got.path, planted);
        assert_eq!(got.source, format!("prefix:{}", root.join("fake-home/.local/bin").display()));
        assert!(resolve_bin_with("pi", &Lookup { path: Some("/usr/bin:/bin".into()), ..Default::default() }).is_none());
    }

    #[test]
    fn order_is_env_config_path_login_shell_prefix() {
        let root = temp_dir("order");
        let on_path = plant(&root.join("path"), "pi", 0o755);
        let on_login = plant(&root.join("login"), "pi", 0o755);
        let in_prefix = plant(&root.join("prefix"), "pi", 0o755);
        let mut lookup = Lookup {
            env_override: Some(root.join("env/pi").display().to_string()),
            config: Some(root.join("config/pi")),
            path: Some(format!("/usr/bin:{}", root.join("path").display())),
            login_path: Some(root.join("login").display().to_string()),
            prefixes: vec![root.join("prefix")],
        };
        let r = resolve_bin_with("pi", &lookup).unwrap();
        assert_eq!((r.source.as_str(), r.path), ("env", root.join("env/pi")));
        lookup.env_override = None;
        let r = resolve_bin_with("pi", &lookup).unwrap();
        assert_eq!((r.source.as_str(), r.path), ("config", root.join("config/pi")));
        lookup.config = None;
        let r = resolve_bin_with("pi", &lookup).unwrap();
        assert_eq!((r.source.as_str(), r.path), ("path", on_path));
        lookup.path = Some("/usr/bin:/bin".into());
        let r = resolve_bin_with("pi", &lookup).unwrap();
        assert_eq!((r.source.as_str(), r.path), ("login-shell", on_login));
        lookup.login_path = None;
        let r = resolve_bin_with("pi", &lookup).unwrap();
        assert_eq!(r.path, in_prefix);
        assert!(r.source.starts_with("prefix:"));
    }

    #[test]
    fn non_executable_files_and_directories_are_skipped() {
        let root = temp_dir("exec");
        plant(&root.join("a"), "pi", 0o644);
        fs::create_dir_all(root.join("b/pi")).unwrap();
        let good = plant(&root.join("c"), "pi", 0o755);
        let path = format!("{}:{}:{}", root.join("a").display(), root.join("b").display(), root.join("c").display());
        let r = resolve_bin_with("pi", &Lookup { path: Some(path), ..Default::default() }).unwrap();
        assert_eq!(r.path, good);
    }

    #[test]
    fn blank_override_is_ignored() {
        let root = temp_dir("blank");
        let good = plant(&root.join("bin"), "pi", 0o755);
        let lookup = Lookup { env_override: Some("  ".into()), path: Some(root.join("bin").display().to_string()), ..Default::default() };
        assert_eq!(resolve_bin_with("pi", &lookup).unwrap().path, good);
    }

    #[test]
    fn merge_paths_keeps_first_occurrence_order() {
        assert_eq!(merge_paths(&["/a:/b::/a", "/c:/b", ""]), "/a:/b:/c");
    }

    #[test]
    fn login_shell_query_extracts_path_between_markers_despite_noise() {
        let root = temp_dir("shell");
        // A stand-in "shell": prints rc-file noise, then runs the -c script with a known PATH.
        let fake = root.join("fakesh");
        fs::write(&fake, "#!/bin/sh\necho 'welcome banner: with colons'\nPATH=/from/login:/usr/bin:/bin\nexport PATH\nshift\neval \"$1\"\n").unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(query_login_shell(&fake, Duration::from_secs(5)).as_deref(), Some("/from/login:/usr/bin:/bin"));
    }

    #[test]
    fn login_shell_query_times_out() {
        let root = temp_dir("slow");
        let slow = root.join("slowsh");
        fs::write(&slow, "#!/bin/sh\nsleep 30\n").unwrap();
        fs::set_permissions(&slow, fs::Permissions::from_mode(0o755)).unwrap();
        let t0 = std::time::Instant::now();
        assert_eq!(query_login_shell(&slow, Duration::from_millis(200)), None);
        assert!(t0.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn common_prefixes_cover_the_documented_places() {
        let all: Vec<String> = common_prefixes().iter().map(|p| p.display().to_string()).collect();
        for want in [".local/bin", "/opt/homebrew/bin", "/usr/local/bin", ".npm-global/bin", ".local/node/bin", ".bun/bin"] {
            assert!(all.iter().any(|p| p.ends_with(want)), "{want} missing from {all:?}");
        }
    }
}
