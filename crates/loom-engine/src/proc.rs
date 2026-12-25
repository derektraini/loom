//! Child process plumbing shared by every adapter.
//!
//! * Every child leads its own session and process group (`setsid` in `pre_exec`), so
//!   `pgid == pid` and one signal reaches the CLI plus everything it started.
//! * stdin/stdout/stderr are piped; one reader thread per pipe ([`pump`]).
//! * [`Proc::terminate`]: SIGTERM the group, wait up to 2 s, SIGKILL.
//! * Dropping the last handle to a live [`Proc`] terminates its group, so nothing outlives the
//!   engine on a normal exit.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::event::AgentEvent;
use crate::jsonl::{self, Record};

/// Grace between SIGTERM and SIGKILL.
pub const TERM_GRACE: Duration = Duration::from_secs(2);
/// Lines of stderr kept for failure banners.
pub const STDERR_TAIL_LINES: usize = 40;

/// Sleep between two polls of a child. Short at first, so a child that ends in a few
/// milliseconds is seen quickly; longer later, so a long wait costs little CPU.
fn poll_sleep(started: Instant) {
    let ms = match started.elapsed().as_millis() {
        0..=19 => 1,
        20..=99 => 2,
        100..=299 => 5,
        _ => 10,
    };
    std::thread::sleep(Duration::from_millis(ms));
}

#[derive(Clone, Debug, Default)]
pub struct SpawnSpec {
    pub bin: PathBuf,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    /// Added on top of the inherited environment (which is passed through untouched).
    pub env: Vec<(String, String)>,
    /// `PATH` for the child; `None` uses [`crate::resolve::child_path_env`].
    pub path_env: Option<String>,
    /// Inherited variables the child must not see (removed before `env` is applied).
    pub env_remove: Vec<String>,
}

pub struct Spawned {
    pub proc: Arc<Proc>,
    pub stdin: ChildStdin,
    pub stdout: ChildStdout,
    pub stderr: ChildStderr,
}

/// How a leader process ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Code(i32),
    Signal,
}

impl Exit {
    /// The exit code, or `None` when a signal killed the process.
    pub fn code(self) -> Option<i32> {
        match self {
            Self::Code(code) => Some(code),
            Self::Signal => None,
        }
    }
}

/// A spawned child that leads its own process group.
pub struct Proc {
    pgid: i32,
    child: Mutex<Child>,
    exit: Mutex<Option<Exit>>,
    /// Set once the leader is reaped and its group was seen empty (or cleared out). After that the
    /// pgid may be recycled by the OS, so it is never signalled again.
    cleared: AtomicBool,
}

/// One child process is started at a time, app-wide.
///
/// On macOS a pipe is created and only then marked close-on-exec (there is no `pipe2`), so a
/// child forked by another thread in between inherits the pipe's write end. If that child is
/// long-lived (a worker session, `caffeinate`), whoever is reading the pipe never sees end of
/// file: a `git` that finished in milliseconds looks hung until the other process exits. Seen
/// for real: a thread's worktree preparation stuck in `git rev-parse` because `caffeinate` was
/// spawned from the hub thread at the same instant, leaving the thread "queued" forever.
///
/// Every spawn in Loom goes through [`spawn_locked`] or [`output_locked`], which hold this lock
/// across pipe creation and fork. Waiting for the child happens outside it.
static SPAWN_LOCK: Mutex<()> = Mutex::new(());

/// `Command::spawn`, serialized with every other spawn in the process.
pub fn spawn_locked(cmd: &mut Command) -> std::io::Result<Child> {
    let _one_at_a_time = SPAWN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    cmd.spawn()
}

/// `Command::output` (stdin closed, stdout and stderr captured), with the spawn serialized.
pub fn output_locked(cmd: &mut Command) -> std::io::Result<std::process::Output> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    spawn_locked(cmd)?.wait_with_output()
}

pub fn spawn(spec: &SpawnSpec) -> anyhow::Result<Spawned> {
    let mut cmd = Command::new(&spec.bin);
    cmd.args(&spec.args);
    if let Some(cwd) = &spec.cwd
        && !cwd.as_os_str().is_empty() {
            cmd.current_dir(cwd);
        }
    let path = match &spec.path_env {
        Some(p) => p.clone(),
        None => crate::resolve::child_path_env(),
    };
    if !path.is_empty() {
        cmd.env("PATH", path);
    }
    for k in &spec.env_remove {
        cmd.env_remove(k);
    }
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // SAFETY: setsid is async-signal-safe and touches no memory shared with the parent.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                // Already a group leader (cannot happen right after fork); fall back to a new group.
                libc::setpgid(0, 0);
            }
            Ok(())
        });
    }
    let mut child = spawn_locked(&mut cmd).map_err(|e| anyhow::anyhow!("cannot start {}: {e}", spec.bin.display()))?;
    let stdin = child.stdin.take().ok_or_else(|| anyhow::anyhow!("piped stdin missing"))?;
    let stdout = child.stdout.take().ok_or_else(|| anyhow::anyhow!("piped stdout missing"))?;
    let stderr = child.stderr.take().ok_or_else(|| anyhow::anyhow!("piped stderr missing"))?;
    let pgid = child.id() as i32;
    Ok(Spawned { proc: Arc::new(Proc { pgid, child: Mutex::new(child), exit: Mutex::new(None), cleared: AtomicBool::new(false) }), stdin, stdout, stderr })
}

impl Proc {
    /// Process-group id (== pid of the group leader).
    pub fn pgid(&self) -> i32 {
        self.pgid
    }

    /// `Some` once the leader has exited.
    pub fn try_exit(&self) -> Option<Exit> {
        let mut exit = self.exit.lock().unwrap_or_else(|e| e.into_inner());
        if exit.is_none() {
            let mut child = self.child.lock().unwrap_or_else(|e| e.into_inner());
            match child.try_wait() {
                Ok(Some(status)) => *exit = Some(status.code().map_or(Exit::Signal, Exit::Code)),
                Ok(None) => {}
                Err(_) => *exit = Some(Exit::Signal),
            }
        }
        *exit
    }

    pub fn is_alive(&self) -> bool {
        self.try_exit().is_none()
    }

    pub fn wait_timeout(&self, timeout: Duration) -> Option<Exit> {
        let started = Instant::now();
        let deadline = started + timeout;
        loop {
            if let Some(code) = self.try_exit() {
                return Some(code);
            }
            if Instant::now() >= deadline {
                return None;
            }
            poll_sleep(started);
        }
    }

    pub fn wait(&self) -> Option<i32> {
        let started = Instant::now();
        loop {
            if let Some(exit) = self.try_exit() {
                return exit.code();
            }
            poll_sleep(started);
        }
    }

    pub fn signal(&self, sig: i32) {
        if !self.cleared.load(Ordering::SeqCst) {
            signal_group(self.pgid, sig);
        }
    }

    /// After the leader is gone: stragglers in its group (background jobs holding our pipes open)
    /// get SIGTERM, then SIGKILL after the grace period. Idempotent; a no-op while the leader lives.
    pub fn clear_group(&self) {
        if self.is_alive() || self.cleared.load(Ordering::SeqCst) {
            return;
        }
        terminate(self.pgid);
        self.cleared.store(true, Ordering::SeqCst);
    }

    /// SIGTERM the group, wait up to [`TERM_GRACE`], then SIGKILL. Blocks until the leader is reaped.
    pub fn terminate(&self) {
        if self.is_alive() {
            self.signal(libc::SIGTERM);
            if self.wait_timeout(TERM_GRACE).is_none() {
                self.signal(libc::SIGKILL);
                self.wait_timeout(Duration::from_secs(5));
            }
        }
        self.clear_group();
    }

    /// Like [`Proc::terminate`], but returns immediately; escalation runs on a helper thread.
    pub fn terminate_async(self: &Arc<Self>) {
        self.signal(libc::SIGTERM);
        let me = self.clone();
        std::thread::spawn(move || me.terminate());
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        self.terminate();
    }
}

/// Send `sig` to every process in the group. Errors (group already gone) are ignored.
pub fn signal_group(pgid: i32, sig: i32) {
    if pgid > 1 {
        // SAFETY: plain syscall; a negative pid addresses the process group.
        unsafe {
            libc::kill(-pgid, sig);
        }
    }
}

/// Does any process in the group still exist? (A not-yet-reaped zombie leader counts.)
pub fn is_alive(pgid: i32) -> bool {
    if pgid <= 1 {
        return false;
    }
    // SAFETY: signal 0 only checks for existence/permission.
    let r = unsafe { libc::kill(-pgid, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Free-standing terminate for a group whose [`Proc`] handle is not at hand (e.g. a pgid recorded
/// on disk by a previous run): SIGTERM, wait up to 2 s for the group to vanish, SIGKILL.
/// The caller must be sure the pgid still belongs to its child: pids are recycled.
pub fn terminate(pgid: i32) {
    if !is_alive(pgid) {
        return;
    }
    signal_group(pgid, libc::SIGTERM);
    let started = Instant::now();
    let deadline = started + TERM_GRACE;
    while Instant::now() < deadline {
        if !is_alive(pgid) {
            return;
        }
        poll_sleep(started);
    }
    signal_group(pgid, libc::SIGKILL);
}

/// Bounded tail of a child's stderr.
#[derive(Clone, Default)]
pub struct StderrTail(Arc<Mutex<VecDeque<String>>>);

impl StderrTail {
    pub fn push(&self, line: &str) {
        let mut q = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if q.len() >= STDERR_TAIL_LINES {
            q.pop_front();
        }
        let mut line = line.to_string();
        if line.len() > 2000 {
            let mut cut = 2000;
            while !line.is_char_boundary(cut) {
                cut -= 1;
            }
            line.truncate(cut);
        }
        q.push_back(line);
    }

    pub fn lines(&self) -> Vec<String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect()
    }
}

/// Protocol half of an adapter: turns stdout records into events. Runs on the stdout reader thread.
pub trait LineHandler: Send + 'static {
    fn line(&mut self, line: &str) -> Vec<AgentEvent>;
    /// A record was dropped for exceeding [`jsonl::MAX_RECORD_BYTES`].
    fn oversized(&mut self, bytes: usize) -> Vec<AgentEvent> {
        vec![AgentEvent::Raw { line: format!("[loom] dropped an oversized record ({bytes} bytes)") }]
    }
    /// stdout hit EOF and the process is gone. Return anything to emit before the final `Exited`.
    fn eof(&mut self, code: Option<i32>, stderr_tail: &[String]) -> Vec<AgentEvent>;
}

/// Start the reader threads for one child. Every event goes to `sink`; the last one is always
/// exactly one `Exited { code }`. The returned handle finishes after `Exited` was delivered.
pub fn pump(
    proc: Arc<Proc>,
    stdout: ChildStdout,
    stderr: ChildStderr,
    mut handler: Box<dyn LineHandler>,
    sink: Box<dyn FnMut(AgentEvent) + Send + 'static>,
) -> JoinHandle<()> {
    let sink = Arc::new(Mutex::new(sink));
    let closed = Arc::new(AtomicBool::new(false));
    let tail = StderrTail::default();

    let (err_done_tx, err_done_rx) = mpsc::channel::<()>();
    {
        let sink = sink.clone();
        let closed = closed.clone();
        let tail = tail.clone();
        std::thread::spawn(move || {
            let _ = jsonl::read_records(stderr, &mut |rec| {
                if let Record::Line(line) = rec {
                    tail.push(&line);
                    let mut sink = sink.lock().unwrap_or_else(|e| e.into_inner());
                    if !closed.load(Ordering::SeqCst) {
                        sink(AgentEvent::Stderr { line });
                    }
                }
            });
            let _ = err_done_tx.send(());
        });
    }

    // When the leader exits but something it started keeps our pipes open, stdout never reaches
    // EOF. Once the leader is gone, give the pipes a moment and then clear out the group.
    {
        let proc = proc.clone();
        std::thread::spawn(move || {
            proc.wait();
            // The group is already empty (the usual case): nothing holds the pipes, so there is
            // nothing to wait for or clear.
            if !is_alive(proc.pgid()) {
                proc.cleared.store(true, Ordering::SeqCst);
                return;
            }
            std::thread::sleep(Duration::from_millis(300));
            proc.clear_group();
        });
    }

    std::thread::spawn(move || {
        let emit = |events: Vec<AgentEvent>| {
            if events.is_empty() {
                return;
            }
            let mut sink = sink.lock().unwrap_or_else(|e| e.into_inner());
            for ev in events {
                sink(ev);
            }
        };
        let _ = jsonl::read_records(stdout, &mut |rec| match rec {
            Record::Line(line) => emit(handler.line(&line)),
            Record::Oversized { bytes } => emit(handler.oversized(bytes)),
        });
        let code = proc.wait();
        // Let stderr drain so its lines precede `Exited`; never wait on it forever.
        let _ = err_done_rx.recv_timeout(Duration::from_secs(3));
        let mut last = handler.eof(code, &tail.lines());
        last.push(AgentEvent::Exited { code });
        let mut sink = sink.lock().unwrap_or_else(|e| e.into_inner());
        for ev in last {
            sink(ev);
        }
        closed.store(true, Ordering::SeqCst);
    })
}

/// Run a short helper command (`--version`, `auth check`) and capture its stdout.
/// Returns `(exit_code, stdout)`; the child is killed when `timeout` passes.
pub fn run_capture(bin: &std::path::Path, args: &[&str], timeout: Duration) -> anyhow::Result<(Option<i32>, String)> {
    let (code, stdout, _) = run_capture_output(bin, args, timeout)?;
    Ok((code, stdout))
}

/// Run a short helper command and capture both stdout and stderr.
/// Returns `(exit_code, stdout, stderr)`; the child is killed when `timeout` passes.
pub fn run_capture_output(bin: &std::path::Path, args: &[&str], timeout: Duration) -> anyhow::Result<(Option<i32>, String, String)> {
    run_spec_capture(&SpawnSpec { bin: bin.to_path_buf(), args: args.iter().map(|s| s.to_string()).collect(), ..Default::default() }, b"", timeout)
}

/// [`run_capture_output`] for a whole [`SpawnSpec`], with its folder and environment. Writes `input`
/// to the child's stdin and closes it; `input` must fit in a pipe's buffer.
pub fn run_spec_capture(spec: &SpawnSpec, input: &[u8], timeout: Duration) -> anyhow::Result<(Option<i32>, String, String)> {
    let Spawned { proc, mut stdin, mut stdout, mut stderr } = spawn(spec)?;
    let _ = stdin.write_all(input);
    drop(stdin);
    let out = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = stdout.read_to_end(&mut s);
        s
    });
    let (err_tx, err_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = stderr.read_to_end(&mut s);
        let _ = err_tx.send(s);
    });
    let code = match proc.wait_timeout(timeout) {
        Some(exit) => exit.code(),
        None => {
            proc.terminate();
            anyhow::bail!("{} {} timed out after {:?}", spec.bin.display(), spec.args.join(" "), timeout);
        }
    };
    proc.clear_group();
    let stdout_bytes = out.join().unwrap_or_default();
    // A helper the command left running in its own group can hold stderr open: never wait on it forever.
    let stderr_bytes = err_rx.recv_timeout(Duration::from_secs(1)).unwrap_or_default();
    Ok((
        code,
        String::from_utf8_lossy(&stdout_bytes).into_owned(),
        String::from_utf8_lossy(&stderr_bytes).into_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Echo {
        seen: Vec<String>,
    }
    impl LineHandler for Echo {
        fn line(&mut self, line: &str) -> Vec<AgentEvent> {
            self.seen.push(line.to_string());
            vec![AgentEvent::Raw { line: line.to_string() }]
        }
        fn eof(&mut self, code: Option<i32>, tail: &[String]) -> Vec<AgentEvent> {
            vec![AgentEvent::Raw { line: format!("eof code={code:?} seen={} tail={}", self.seen.len(), tail.len()) }]
        }
    }

    fn sh(script: &str) -> SpawnSpec {
        SpawnSpec {
            bin: PathBuf::from("/bin/sh"),
            args: vec!["-c".into(), script.into()],
            path_env: Some("/usr/bin:/bin".into()),
            ..Default::default()
        }
    }

    fn start(script: &str) -> (Arc<Proc>, ChildStdin, mpsc::Receiver<AgentEvent>, JoinHandle<()>) {
        let Spawned { proc, stdin, stdout, stderr } = spawn(&sh(script)).unwrap();
        let (tx, rx) = mpsc::channel();
        let h = pump(proc.clone(), stdout, stderr, Box::new(Echo { seen: vec![] }), Box::new(move |e| {
            let _ = tx.send(e);
        }));
        (proc, stdin, rx, h)
    }

    fn collect(script: &str) -> (Vec<AgentEvent>, Arc<Proc>) {
        let (proc, stdin, rx, h) = start(script);
        drop(stdin);
        h.join().unwrap();
        (rx.try_iter().collect(), proc)
    }

    #[test]
    fn child_leads_its_own_group_and_exit_code_is_reported_last() {
        let (events, proc) = collect("echo one; echo oops >&2; echo two; exit 7");
        assert_eq!(events.last(), Some(&AgentEvent::Exited { code: Some(7) }));
        assert_eq!(events.iter().filter(|e| matches!(e, AgentEvent::Exited { .. })).count(), 1);
        assert!(events.contains(&AgentEvent::Raw { line: "one".into() }));
        assert!(events.contains(&AgentEvent::Stderr { line: "oops".into() }));
        assert!(events.contains(&AgentEvent::Raw { line: "eof code=Some(7) seen=2 tail=1".into() }));
        assert!(!proc.is_alive());
        // SAFETY: getpgrp has no preconditions and cannot fail.
        let own_pgid = unsafe { libc::getpgrp() };
        assert_ne!(proc.pgid(), own_pgid);
    }

    #[test]
    fn setsid_makes_pid_equal_pgid() {
        let (proc, stdin, rx, h) = start("echo $$; read _");
        let pid = loop {
            if let AgentEvent::Raw { line } = rx.recv_timeout(Duration::from_secs(5)).unwrap()
                && let Ok(p) = line.trim().parse::<i32>()
            {
                break p;
            }
        };
        // SAFETY: getpgid/getsid accept any pid and return -1 on error without UB.
        let (pgid, sid) = unsafe { (libc::getpgid(pid), libc::getsid(pid)) };
        drop(stdin);
        h.join().unwrap();
        assert_eq!(pid, proc.pgid());
        assert_eq!(pgid, pid);
        assert_eq!(sid, pid);
    }

    #[test]
    fn terminate_kills_a_child_that_ignores_sigterm_and_its_grandchild() {
        let (proc, stdin, rx, h) = start("trap '' TERM; (trap '' TERM; sleep 600) & echo ready; sleep 600");
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), AgentEvent::Raw { line: "ready".into() });
        assert!(proc.is_alive());
        assert!(is_alive(proc.pgid()));
        let t0 = Instant::now();
        proc.terminate();
        let took = t0.elapsed();
        assert!(took >= Duration::from_millis(1900), "SIGTERM grace was honoured ({took:?})");
        assert!(took < Duration::from_secs(8), "{took:?}");
        assert!(!proc.is_alive());
        h.join().unwrap();
        let events: Vec<_> = rx.try_iter().collect();
        assert_eq!(events.last(), Some(&AgentEvent::Exited { code: None }));
        let deadline = Instant::now() + Duration::from_secs(5);
        while is_alive(proc.pgid()) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!is_alive(proc.pgid()), "no process of the group survives");
        drop(stdin);
    }

    #[test]
    fn sigterm_alone_ends_a_cooperative_child_quickly() {
        // `exec`: a forked `sleep` would be orphaned, and how fast init reaps it is not ours to time.
        let (proc, stdin, rx, _h) = start("echo ready; exec sleep 600");
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let t0 = Instant::now();
        proc.terminate();
        assert!(t0.elapsed() < Duration::from_millis(1500));
        drop(stdin);
    }

    #[test]
    fn leader_exit_with_a_background_job_holding_stdout_still_ends_the_run() {
        let t0 = Instant::now();
        let (events, proc) = collect("sleep 600 & echo hi; exit 0");
        assert_eq!(events.last(), Some(&AgentEvent::Exited { code: Some(0) }));
        assert!(t0.elapsed() < Duration::from_secs(6), "{:?}", t0.elapsed());
        // The background job is signalled before stdout closes; a loaded machine can take a moment
        // more to finish tearing it down.
        let gone = Instant::now() + Duration::from_secs(3);
        while is_alive(proc.pgid()) && Instant::now() < gone {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!is_alive(proc.pgid()));
    }

    #[test]
    fn dropping_the_last_handle_terminates_the_group() {
        let Spawned { proc, stdin, stdout, stderr } = spawn(&sh("sleep 600")).unwrap();
        let pgid = proc.pgid();
        assert!(is_alive(pgid));
        drop((stdin, stdout, stderr));
        drop(proc);
        assert!(!is_alive(pgid));
    }

    #[test]
    fn run_capture_returns_stdout_and_times_out() {
        let (code, out) = run_capture(std::path::Path::new("/bin/echo"), &["hello"], Duration::from_secs(5)).unwrap();
        assert_eq!((code, out.trim()), (Some(0), "hello"));
        let t0 = Instant::now();
        run_capture(std::path::Path::new("/bin/sleep"), &["30"], Duration::from_millis(200)).unwrap_err();
        assert!(t0.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn a_detached_helper_holding_stderr_does_not_hold_up_the_capture() {
        // `set -m` gives the job its own process group, so clearing the command's group misses it.
        let spec = SpawnSpec { bin: "/bin/bash".into(), args: vec!["-c".into(), "set -m; sleep 20 >/dev/null & echo found".into()], ..Default::default() };
        let t0 = Instant::now();
        let (code, out, _) = run_spec_capture(&spec, b"", Duration::from_secs(5)).unwrap();
        assert_eq!((code, out.trim()), (Some(0), "found"));
        assert!(t0.elapsed() < Duration::from_secs(10), "waited {:?} for the helper", t0.elapsed());
    }

    #[test]
    fn stderr_tail_is_bounded() {
        let tail = StderrTail::default();
        for i in 0..(STDERR_TAIL_LINES + 10) {
            tail.push(&format!("line {i}"));
        }
        let lines = tail.lines();
        assert_eq!(lines.len(), STDERR_TAIL_LINES);
        assert_eq!(lines[0], "line 10");
        assert_eq!(lines.last().unwrap(), &format!("line {}", STDERR_TAIL_LINES + 9));
    }
}

#[cfg(test)]
mod spawn_lock_tests {
    use super::*;
    use std::time::Instant;

    /// The race this guards against (macOS: a pipe is created, then marked close-on-exec): a
    /// long-lived child forked by another thread in that gap inherits the pipe, and the reader
    /// waits for an end of file that only comes when that child exits. Here short commands are
    /// read on several threads while long-lived children are started on others; every read must
    /// come back promptly, long before any of the long-lived children would exit.
    #[test]
    fn short_commands_return_while_long_lived_children_are_being_spawned() {
        let t0 = Instant::now();
        let sleepers: Vec<_> = (0..3)
            .map(|_| {
                std::thread::spawn(|| {
                    let mut kids = Vec::new();
                    for _ in 0..25 {
                        let mut c = Command::new("/bin/sleep");
                        c.arg("30").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
                        kids.push(spawn_locked(&mut c).unwrap());
                    }
                    kids
                })
            })
            .collect();
        let readers: Vec<_> = (0..6)
            .map(|i| {
                std::thread::spawn(move || {
                    for n in 0..40 {
                        let out = output_locked(Command::new("/bin/echo").arg(format!("{i}-{n}"))).unwrap();
                        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), format!("{i}-{n}"));
                    }
                })
            })
            .collect();
        for r in readers {
            r.join().unwrap();
        }
        let took = t0.elapsed();
        for s in sleepers {
            for mut k in s.join().unwrap() {
                let _ = k.kill();
                let _ = k.wait();
            }
        }
        assert!(took < Duration::from_secs(20), "a read waited on a long-lived child: {took:?}");
    }
}
