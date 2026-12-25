//! One shell on a PTY, parsed into an `alacritty_terminal::Term` on its own IO thread.

use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alacritty_terminal::event::WindowSize;
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{self, Term, TermMode};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{ClearMode, Handler};

use crate::proxy::{Palette, Proxy};
use crate::snapshot::{self, Frame};

/// Same switch `loom_engine::resolve` honours: tests and CI never start the user's login shell.
pub const NO_LOGIN_SHELL_ENV: &str = "LOOM_NO_LOGIN_SHELL";

/// Scrollback kept per session (brief §3.7).
pub const SCROLLBACK: usize = 10_000;

/// What to run on the PTY.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shell {
    /// `$SHELL -l` (fallback `/bin/zsh`), or `/bin/sh` when `LOOM_NO_LOGIN_SHELL=1`.
    Login,
    /// An explicit program, for tests and "Open in …" escape hatches.
    Program { program: String, args: Vec<String> },
}

impl Shell {
    pub fn sh() -> Self {
        Shell::Program {
            program: "/bin/sh".into(),
            args: vec![],
        }
    }

    /// `/bin/sh -c <script>`.
    pub fn sh_c(script: &str) -> Self {
        Shell::Program {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
        }
    }

    /// The program and arguments this resolves to right now.
    pub fn resolve(&self) -> (String, Vec<String>) {
        match self {
            Shell::Program { program, args } => (program.clone(), args.clone()),
            Shell::Login if std::env::var(NO_LOGIN_SHELL_ENV).as_deref() == Ok("1") => {
                ("/bin/sh".into(), vec![])
            }
            Shell::Login => {
                let shell = std::env::var("SHELL")
                    .ok()
                    .filter(|s| s.starts_with('/') && Path::new(s).exists())
                    .unwrap_or_else(|| "/bin/zsh".into());
                (shell, vec!["-l".into()])
            }
        }
    }
}

/// How to start a session.
#[derive(Clone, Debug)]
pub struct Spec {
    pub cwd: PathBuf,
    pub shell: Shell,
    pub cols: u16,
    pub rows: u16,
    /// Cell size in pixels, reported through `TIOCSWINSZ` (some TUIs use it for images).
    pub cell_w: u16,
    pub cell_h: u16,
    pub scrollback: usize,
    /// Extra environment variables injected into the shell after scrubbing inherited Loom vars.
    pub env: Vec<(String, String)>,
    /// The colours answered to OSC 4/10/11 queries from the first byte (set again on a theme change).
    pub palette: Option<Palette>,
}

impl Spec {
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            shell: Shell::Login,
            cols: 80,
            rows: 24,
            cell_w: 8,
            cell_h: 16,
            scrollback: SCROLLBACK,
            env: Vec::new(),
            palette: None,
        }
    }

    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    pub fn shell(mut self, shell: Shell) -> Self {
        self.shell = shell;
        self
    }

    pub fn size(mut self, cols: u16, rows: u16) -> Self {
        self.cols = cols;
        self.rows = rows;
        self
    }

    fn window(&self) -> WindowSize {
        WindowSize {
            num_lines: self.rows,
            num_cols: self.cols,
            cell_width: self.cell_w,
            cell_height: self.cell_h,
        }
    }
}

/// Grid dimensions for `Term::new` / `Term::resize`.
#[derive(Clone, Copy, Debug)]
struct Size {
    cols: usize,
    lines: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// Who owns the terminal right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Foreground {
    /// The shell itself is at its prompt (or reading input).
    Idle,
    /// Another process group holds the terminal: `cargo test`, `vim`, `sleep`…
    Busy { pid: i32, name: String },
    /// The shell has exited.
    Exited,
}

/// How the shell ended. `code` is `None` when a signal killed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exit {
    pub code: Option<i32>,
}

pub struct Session {
    term: Arc<FairMutex<Term<Proxy>>>,
    proxy: Proxy,
    tx: EventLoopSender,
    /// A dup of the PTY master, for `tcgetpgrp`.
    master: File,
    pid: i32,
    start_time: Option<(u64, u64)>,
    reaping: AtomicBool,
    cwd: PathBuf,
    size: Mutex<WindowSize>,
}

/// Names removed from Loom's environment before the shell starts.
///
/// The pane is the user's own shell: it must not inherit a thread's role, build folder, compile
/// wrapper or the throwaway git config Loom gives its children (signing must work here).
pub fn scrubbed(vars: impl IntoIterator<Item = String>) -> Vec<String> {
    const PREFIXES: &[&str] = &["LOOM_", "PI_", "FAKEAGENT_", "GIT_CONFIG_KEY_", "GIT_CONFIG_VALUE_"];
    const EXACT: &[&str] = &[
        "CARGO_TARGET_DIR",
        "RUSTC_WRAPPER",
        "CARGO_TERM_COLOR",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_NOSYSTEM",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
        "GIT_TERMINAL_PROMPT",
        "GIT_OPTIONAL_LOCKS",
        "GIT_INDEX_FILE",
        "GH_PROMPT_DISABLED",
        "GH_NO_UPDATE_NOTIFIER",
        "OLDPWD",
    ];
    let vars: Vec<String> = vars.into_iter().collect();
    let mut out: Vec<String> = vars
        .into_iter()
        .filter(|v| {
            PREFIXES.iter().any(|p| v.starts_with(p))
                || EXACT.contains(&v.as_str())
        })
        .collect();
    // Set by alacritty's spawner; meaningless outside an alacritty window.
    for v in ["ALACRITTY_WINDOW_ID", "WINDOWID"] {
        if !out.iter().any(|o| o == v) {
            out.push(v.into());
        }
    }
    out.sort();
    out
}

/// Variables the shell gets on top of what survives the scrub.
pub fn injected(cwd: &Path, lang_set: bool) -> HashMap<String, String> {
    let mut env = HashMap::from([
        ("TERM".to_string(), "xterm-256color".to_string()),
        ("COLORTERM".into(), "truecolor".into()),
        ("TERM_PROGRAM".into(), "Loom".into()),
        (
            "TERM_PROGRAM_VERSION".into(),
            env!("CARGO_PKG_VERSION").into(),
        ),
        ("PWD".into(), cwd.to_string_lossy().into_owned()),
    ]);
    if !lang_set {
        env.insert("LANG".into(), "en_US.UTF-8".into());
    }
    env
}

fn tty_options(spec: &Spec) -> tty::Options {
    let (program, args) = spec.shell.resolve();
    let names = scrubbed(std::env::vars_os().filter_map(|(k, _)| k.into_string().ok()));
    // `tty::Options` can only add variables, so exec through `env -u NAME…` to remove them.
    // Only names reach argv, never values. Do not unset variables explicitly passed in `spec.env`.
    let mut argv: Vec<String> = Vec::with_capacity(names.len() * 2 + args.len() + 1);
    for n in &names {
        if spec.env.iter().any(|(k, _)| k == n) {
            continue;
        }
        argv.push("-u".into());
        argv.push(n.clone());
    }
    argv.push(program);
    argv.extend(args);
    let mut env = injected(&spec.cwd, std::env::var_os("LANG").is_some_and(|l| !l.is_empty()));
    for (k, v) in &spec.env {
        env.insert(k.clone(), v.clone());
    }
    tty::Options { shell: Some(tty::Shell::new("/usr/bin/env".into(), argv)), working_directory: Some(spec.cwd.clone()), drain_on_exit: true, env }
}

/// XNU's `EREDRIVEOPEN`. It is meant to stay inside the kernel, but macOS `openpty` returns it
/// when PTYs open at the same moment. The next attempt normally succeeds.
const EREDRIVEOPEN: i32 = -6;
const OPEN_ATTEMPTS: u32 = 10;

/// Run `open` again while it fails with `EREDRIVEOPEN`, at most `OPEN_ATTEMPTS` times.
fn retry_redrive<T>(mut open: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for _ in 1..OPEN_ATTEMPTS {
        match open() {
            Err(e) if e.raw_os_error() == Some(EREDRIVEOPEN) => std::thread::yield_now(),
            result => return result,
        }
    }
    open()
}

impl Session {
    /// Start the shell. `wake` runs (coalesced) when there is new output to sample.
    pub fn spawn(spec: Spec, wake: impl Fn() + Send + Sync + 'static) -> io::Result<Session> {
        if !spec.cwd.is_dir() {
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("folder not found: {}", spec.cwd.display())));
        }
        let options = tty_options(&spec);
        let window = spec.window();
        let pty = retry_redrive(|| tty::new(&options, window, 0))?;
        let pid = pty.child().id() as i32;
        let start_time = proc_bsd_identity(pid).map(|(s, _)| s);
        let master = pty.file().try_clone()?;

        let proxy = Proxy::new(wake);
        if let Some(palette) = spec.palette {
            proxy.set_palette(palette);
        }
        let config = term::Config { scrolling_history: spec.scrollback, ..Default::default() };
        let size = Size { cols: spec.cols.max(2) as usize, lines: spec.rows.max(1) as usize };
        let term = Arc::new(FairMutex::new(Term::new(config, &size, proxy.clone())));
        let event_loop = EventLoop::new(term.clone(), proxy.clone(), pty, true, false)?;
        let tx = event_loop.channel();
        proxy.attach(tx.clone(), window);
        // The IO thread is detached: it drops the loop's return value (which owns the Pty and
        // waits on the child) itself when it ends, never on the caller.
        drop(event_loop.spawn());

        Ok(Session {
            term,
            proxy,
            tx,
            master,
            pid,
            start_time,
            reaping: AtomicBool::new(false),
            cwd: spec.cwd,
            size: Mutex::new(window),
        })
    }

    pub fn pid(&self) -> i32 {
        self.pid
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    pub fn proxy(&self) -> &Proxy {
        &self.proxy
    }

    /// The shared screen model. Hold the lock briefly: the IO thread parses under it.
    pub fn term(&self) -> &Arc<FairMutex<Term<Proxy>>> {
        &self.term
    }

    pub fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    /// Bytes to the shell (keys, paste, commands).
    pub fn write(&self, bytes: impl Into<Vec<u8>>) {
        let bytes: Vec<u8> = bytes.into();
        if !bytes.is_empty() {
            let _ = self.tx.send(Msg::Input(bytes.into()));
        }
    }

    /// Resize the grid and the PTY (`TIOCSWINSZ` → SIGWINCH). No-op when the size is unchanged.
    pub fn resize(&self, cols: u16, rows: u16) -> bool {
        let (cols, rows) = (cols.max(2), rows.max(1));
        let mut size = self.size.lock().unwrap_or_else(|e| e.into_inner());
        if size.num_cols == cols && size.num_lines == rows {
            return false;
        }
        size.num_cols = cols;
        size.num_lines = rows;
        self.term.lock().resize(Size {
            cols: cols as usize,
            lines: rows as usize,
        });
        self.proxy.set_size(*size);
        let _ = self.tx.send(Msg::Resize(*size));
        true
    }

    pub fn size(&self) -> (u16, u16) {
        let s = self.size.lock().unwrap_or_else(|e| e.into_inner());
        (s.num_cols, s.num_lines)
    }

    /// Ctrl+C through the line discipline: SIGINT to the foreground process group.
    pub fn interrupt(&self) {
        self.write(vec![0x03]);
    }

    /// Clear the screen and the scrollback, then ask the shell to redraw its prompt (Ctrl+L).
    pub fn clear(&self) {
        {
            let mut t = self.term.lock();
            t.clear_screen(ClearMode::Saved);
            t.clear_screen(ClearMode::All);
        }
        self.write(vec![0x0c]);
    }

    /// End the session: SIGHUP to the foreground job and the shell process group, then spawn a
    /// bounded reaper thread that escalates to SIGTERM (~150 ms) and SIGKILL (~150 ms) if a child
    /// ignores SIGHUP, so `alacritty_terminal`'s `Pty` drop reaper never hangs.
    pub fn kill(&self) {
        if self.proxy.exited() {
            return;
        }
        // SAFETY: tcgetpgrp only reads from a file descriptor that `self.master` keeps open.
        let fg = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        let target = ReapTarget {
            pid: self.pid,
            start: self.start_time,
            fg,
            fg_start: (fg > 1 && fg != self.pid)
                .then(|| proc_bsd_identity(fg).map(|(s, _)| s))
                .flatten(),
        };
        signal_group(self.pid, fg, libc::SIGHUP);
        if !self.reaping.swap(true, Ordering::AcqRel) {
            spawn_reaper(target, self.proxy.clone());
        }
    }

    /// Who holds the terminal: the shell (idle), another process group (busy), or nobody.
    pub fn foreground(&self) -> Foreground {
        if self.proxy.exited() {
            return Foreground::Exited;
        }
        // SAFETY: tcgetpgrp only reads from a file descriptor that `self.master` keeps open.
        let pgrp = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        if pgrp <= 0 {
            return Foreground::Idle;
        }
        if pgrp == self.pid {
            return Foreground::Idle;
        }
        Foreground::Busy {
            pid: pgrp,
            name: proc_name(pgrp).unwrap_or_default(),
        }
    }

    pub fn is_busy(&self) -> bool {
        matches!(self.foreground(), Foreground::Busy { .. })
    }

    pub fn exit(&self) -> Option<Exit> {
        self.proxy.exited().then(|| Exit {
            code: self.proxy.exit_code(),
        })
    }

    /// Rows damaged since the last call (all rows when `full`), with cursor and selection.
    /// Clears the pending wake so the next output wakes the UI again.
    pub fn snapshot(&self, full: bool) -> Frame {
        self.proxy.take_wake();
        snapshot::take(&mut self.term.lock(), full)
    }

    /// The visible screen as plain text, one line per row, trailing blanks trimmed.
    pub fn screen_text(&self) -> String {
        snapshot::screen_text(&self.term.lock())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.kill();
        let _ = self.tx.send(Msg::Shutdown);
    }
}

#[derive(Clone, Copy)]
struct ReapTarget {
    pid: i32,
    start: Option<(u64, u64)>,
    fg: i32,
    fg_start: Option<(u64, u64)>,
}

impl ReapTarget {
    fn alive(&self, proxy: &Proxy) -> bool {
        if proxy.exited() {
            return false;
        }
        let shell_alive = pid_alive(self.pid, self.start);
        let fg_alive = self.fg > 1 && self.fg != self.pid && pid_alive(self.fg, self.fg_start);
        shell_alive || fg_alive
    }

    fn signal(&self, sig: libc::c_int) {
        let fg = if self.fg > 1 && self.fg != self.pid && pid_alive(self.fg, self.fg_start) {
            self.fg
        } else {
            0
        };
        let pid = if pid_alive(self.pid, self.start) { self.pid } else { 0 };
        signal_group(pid, fg, sig);
    }
}

fn signal_group(pid: i32, fg: i32, sig: libc::c_int) {
    // SAFETY: `kill` takes plain integers; negative pids address process groups, and guarding
    // `> 1` prevents signaling our own group (`0`) or every process (`-1`).
    unsafe {
        if fg > 1 && fg != pid {
            libc::kill(-fg, sig);
        }
        if pid > 1 {
            libc::kill(-pid, sig);
            libc::kill(pid, sig);
        }
    }
}

/// Whether `pid` is still running (not exited, not a zombie, and not a recycled PID).
fn pid_alive(pid: i32, expected_start: Option<(u64, u64)>) -> bool {
    const SZOMB: u32 = 5;
    if pid <= 1 {
        return false;
    }
    // SAFETY: `kill(pid, 0)` probes process existence without delivering a signal.
    let rc = unsafe { libc::kill(pid, 0) };
    if rc != 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
        return false;
    }
    if let Some(want) = expected_start {
        return match proc_bsd_identity(pid) {
            Some((actual, status)) => actual == want && status != SZOMB,
            None => false,
        };
    }
    true
}

fn spawn_reaper(target: ReapTarget, proxy: Proxy) {
    const POLL_STEP: Duration = Duration::from_millis(15);
    const GRACE_STEPS: usize = 10;
    let _ = std::thread::Builder::new()
        .name("loom-term-reap".into())
        .spawn(move || {
            for sig in [libc::SIGTERM, libc::SIGKILL] {
                for _ in 0..GRACE_STEPS {
                    std::thread::sleep(POLL_STEP);
                    if !target.alive(&proxy) {
                        return;
                    }
                }
                target.signal(sig);
            }
        });
}

#[cfg(target_os = "macos")]
fn proc_bsd_identity(pid: i32) -> Option<((u64, u64), u32)> {
    if pid <= 1 {
        return None;
    }
    // SAFETY: all-zero `proc_bsdinfo` is valid before `proc_pidinfo` fills it.
    let mut bsd: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `bsd` is writable for `size` bytes.
    let got = unsafe {
        libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut bsd).cast(), size)
    };
    (got == size).then_some(((bsd.pbi_start_tvsec, bsd.pbi_start_tvusec), bsd.pbi_status))
}

#[cfg(not(target_os = "macos"))]
fn proc_bsd_identity(_pid: i32) -> Option<((u64, u64), u32)> {
    None
}

/// The short name of a process (`cargo`, `sleep`), as `ps -o comm` shows it.
pub fn proc_name(pid: i32) -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: `buf` is writable for `buf.len()` bytes and proc_name writes no more than that.
    let n = unsafe { libc::proc_name(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    (n > 0).then(|| String::from_utf8_lossy(&buf[..n as usize]).into_owned())
}

const _: () = {
    const fn ok<T: Send + Sync>() {}
    ok::<Session>();
};

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    /// Fail with `code` for the first `failures` calls, then succeed with the call count.
    fn opened(failures: u32, code: i32) -> (Result<u32, Option<i32>>, u32) {
        let mut calls = 0;
        let result = retry_redrive(|| {
            calls += 1;
            if calls <= failures { Err(io::Error::from_raw_os_error(code)) } else { Ok(calls) }
        });
        (result.map_err(|e| e.raw_os_error()), calls)
    }

    #[test]
    fn a_redriven_pty_open_is_retried_a_bounded_number_of_times() {
        assert_eq!(opened(3, EREDRIVEOPEN), (Ok(4), 4));
        assert_eq!(opened(u32::MAX, EREDRIVEOPEN), (Err(Some(EREDRIVEOPEN)), OPEN_ATTEMPTS));
        assert_eq!(opened(1, libc::ENOENT), (Err(Some(libc::ENOENT)), 1), "other errors are not retried");
    }

    #[test]
    fn the_scrub_removes_thread_vars_and_keeps_the_users() {
        let out = scrubbed(s(&[
            "HOME",
            "PATH",
            "LOOM_HOME",
            "LOOM_ROLE",
            "PI_CODING_AGENT_DIR",
            "CARGO_TARGET_DIR",
            "RUSTC_WRAPPER",
            "GIT_CONFIG_GLOBAL",
            "GIT_CONFIG_NOSYSTEM",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_KEY_0",
            "GIT_CONFIG_VALUE_0",
            "GIT_CONFIG_PARAMETERS",
            "GH_HOST",
            "NO_COLOR",
            "HTTPS_PROXY",
            "SSH_AUTH_SOCK",
        ]));
        for gone in [
            "LOOM_HOME",
            "LOOM_ROLE",
            "PI_CODING_AGENT_DIR",
            "CARGO_TARGET_DIR",
            "RUSTC_WRAPPER",
            "GIT_CONFIG_GLOBAL",
            "GIT_CONFIG_NOSYSTEM",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_KEY_0",
            "GIT_CONFIG_VALUE_0",
            "GIT_CONFIG_PARAMETERS",
        ] {
            assert!(
                out.contains(&gone.to_string()),
                "{gone} should be scrubbed: {out:?}"
            );
        }
        // The user's own settings and proxies stay.
        for kept in [
            "HOME",
            "PATH",
            "GH_HOST",
            "NO_COLOR",
            "HTTPS_PROXY",
            "SSH_AUTH_SOCK",
        ] {
            assert!(
                !out.contains(&kept.to_string()),
                "{kept} should be kept: {out:?}"
            );
        }
    }

    #[test]
    fn the_shell_env_names_loom_and_never_overrides_git_config() {
        let env = injected(Path::new("/tmp"), false);
        assert_eq!(env["TERM"], "xterm-256color");
        assert_eq!(env["COLORTERM"], "truecolor");
        assert_eq!(env["TERM_PROGRAM"], "Loom");
        assert_eq!(env["TERM_PROGRAM_VERSION"], env!("CARGO_PKG_VERSION"));
        assert_eq!(env["LANG"], "en_US.UTF-8");
        assert!(!env.contains_key("GIT_CONFIG_GLOBAL"));
        assert!(!injected(Path::new("/tmp"), true).contains_key("LANG"));
    }

    #[test]
    fn an_explicit_program_resolves_verbatim() {
        assert_eq!(
            Shell::sh_c("true").resolve(),
            ("/bin/sh".to_string(), s(&["-c", "true"]))
        );
    }
}
