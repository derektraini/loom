//! Real-PTY tests. They spawn `/bin/sh` only (never the user's login shell):
//! `LOOM_NO_LOGIN_SHELL=1` is set before any spawn, so even `Shell::Login` resolves to `/bin/sh`.

use std::sync::Arc;
use std::sync::Once;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use alacritty_terminal::grid::Dimensions;
use loom_term::session::SCROLLBACK;
use loom_term::{Exit, Foreground, Session, Shell, Spec};

fn setup() {
    static ONCE: Once = Once::new();
    // SAFETY: Once runs this before any test spawns a session, and no other thread reads the environment yet.
    ONCE.call_once(|| unsafe {
        std::env::set_var("LOOM_NO_LOGIN_SHELL", "1");
        // Stand-ins for what a thread injects; the shell must not see them.
        std::env::set_var("LOOM_TERM_TEST_LEAK", "leaked");
        std::env::set_var("RUSTC_WRAPPER", "sccache");
        std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
    });
}

#[cfg(test)]
fn spawn(shell: Shell) -> Session {
    setup();
    Session::spawn(Spec::new(std::env::temp_dir()).shell(shell), || {}).expect("spawn a PTY")
}

/// An interactive shell that has printed its prompt.
#[cfg(test)]
fn spawn_ready(shell: Shell) -> Session {
    let s = spawn(shell);
    wait_prompt(&s);
    s
}

/// Wait for a bare prompt on the last line. Keys sent before it are echoed by the tty first, and the
/// prompt then lands in front of the command's output, on the same line.
fn wait_prompt(s: &Session) {
    wait(s, 10, "the shell's prompt", |s| {
        s.screen_text().trim_end().lines().last().is_some_and(|l| l.ends_with(['$', '#', '%']) && !l.contains(' '))
    });
}

#[cfg(test)]
/// Poll `f` every 20 ms until it returns true or `secs` pass. Prints the screen on failure.
fn wait(s: &Session, secs: u64, what: &str, mut f: impl FnMut(&Session) -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if f(s) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!(
        "timed out waiting for {what}; foreground={:?}\nscreen:\n{}",
        s.foreground(),
        s.screen_text()
    );
}

fn has_line(s: &Session, line: &str) -> bool {
    s.screen_text().lines().any(|l| l.trim_end() == line)
}

#[test]
fn printf_output_reaches_the_snapshot() {
    let n = Arc::new(AtomicUsize::new(0));
    let m = n.clone();
    setup();
    let s = Session::spawn(
        Spec::new(std::env::temp_dir()).shell(Shell::sh()),
        move || {
            m.fetch_add(1, Ordering::SeqCst);
        },
    )
    .unwrap();
    wait_prompt(&s);
    s.write("printf 'h''i\\n'\n");
    wait(&s, 10, "a line reading hi", |s| has_line(s, "hi"));
    let f = s.snapshot(true);
    assert!(
        f.rows.iter().any(|(_, r)| r.text.trim_end() == "hi"),
        "snapshot:\n{}",
        f.text()
    );
    assert!(n.load(Ordering::SeqCst) >= 1, "output woke the UI");
}

#[test]
fn resize_updates_stty_size() {
    let s = spawn_ready(Shell::sh());
    s.write("stty size\n");
    wait(&s, 10, "24 80", |s| has_line(s, "24 80"));
    assert!(s.resize(100, 30));
    assert!(!s.resize(100, 30), "same size is a no-op");
    wait_prompt(&s);
    s.write("stty size\n");
    wait(&s, 10, "30 100", |s| has_line(s, "30 100"));
    assert_eq!(s.size(), (100, 30));
    let f = s.snapshot(true);
    assert_eq!((f.cols, f.lines), (100, 30));
}

#[test]
fn foreground_flips_during_sleep() {
    let s = spawn_ready(Shell::sh());
    s.write("echo ready\n");
    wait(&s, 10, "the prompt", |s| has_line(s, "ready"));
    assert_eq!(s.foreground(), Foreground::Idle);
    wait_prompt(&s);
    s.write("sleep 1\n");
    wait(
        &s,
        5,
        "sleep in the foreground",
        |s| matches!(s.foreground(), Foreground::Busy { ref name, .. } if name == "sleep"),
    );
    assert!(s.is_busy());
    wait(&s, 5, "the shell back in the foreground", |s| {
        s.foreground() == Foreground::Idle
    });
}

#[test]
fn ctrl_c_ends_sleep_10() {
    let s = spawn_ready(Shell::sh());
    s.write("sleep 10\n");
    // Wait for the exec: a Ctrl+C that lands between fork and exec can be lost.
    wait(&s, 5, "sleep in the foreground", |s| {
        matches!(s.foreground(), Foreground::Busy { name, .. } if name == "sleep")
    });
    let t = Instant::now();
    s.interrupt();
    wait(&s, 5, "sleep interrupted", |s| {
        s.foreground() == Foreground::Idle
    });
    assert!(
        t.elapsed() < Duration::from_secs(5),
        "took {:?}",
        t.elapsed()
    );
    assert!(s.exit().is_none(), "Ctrl+C ends the job, not the shell");
}

#[test]
fn exit_status_is_reported() {
    let s = spawn(Shell::sh_c("exit 3"));
    wait(&s, 10, "exit", |s| s.exit().is_some());
    assert_eq!(s.exit(), Some(Exit { code: Some(3) }));
    assert_eq!(s.foreground(), Foreground::Exited);
}

#[test]
fn kill_hangs_up_the_shell() {
    let s = spawn_ready(Shell::sh());
    s.write("echo up\n");
    wait(&s, 10, "the prompt", |s| has_line(s, "up"));
    s.kill();
    wait(&s, 5, "the shell to exit", |s| s.exit().is_some());
    assert_eq!(s.exit().unwrap().code, None, "SIGHUP leaves no exit code");
}

#[test]
fn the_shell_env_is_scrubbed_and_names_loom() {
    let s = spawn(Shell::sh_c(
        "echo \"T=$TERM C=$COLORTERM P=$TERM_PROGRAM L=${LOOM_TERM_TEST_LEAK:-none} R=${RUSTC_WRAPPER:-none} G=${GIT_CONFIG_GLOBAL:-none} N=${LOOM_NO_LOGIN_SHELL:-none}\"; pwd",
    ));
    wait(&s, 10, "exit", |s| s.exit().is_some());
    let text = s.screen_text();
    assert!(
        text.contains("T=xterm-256color C=truecolor P=Loom L=none R=none G=none N=none"),
        "screen:\n{text}"
    );
    let tmp = std::env::temp_dir().canonicalize().unwrap();
    assert!(
        text.lines()
            .any(|l| std::path::Path::new(l.trim()).canonicalize().ok() == Some(tmp.clone())),
        "cwd:\n{text}"
    );
}

#[test]
fn the_login_shell_falls_back_to_sh_in_tests() {
    let s = spawn_ready(Shell::Login);
    s.write("echo $0\n");
    wait(&s, 10, "the shell name", |s| has_line(s, "/bin/sh"));
    // macOS /bin/sh is bash; what matters is that `env` exec'd the shell in place (same pid).
    let name = loom_term::session::proc_name(s.pid()).unwrap_or_default();
    assert!(
        name == "sh" || name == "bash",
        "the shell owns the spawned pid, got {name:?}"
    );
}

#[test]
fn a_missing_folder_is_an_error_not_a_shell_in_the_wrong_place() {
    setup();
    let r = Session::spawn(
        Spec::new("/nonexistent/loom-term").shell(Shell::sh()),
        || {},
    );
    assert_eq!(
        r.err().map(|e| e.kind()),
        Some(std::io::ErrorKind::NotFound)
    );
}

fn max_rss_bytes() -> i64 {
    // SAFETY: rusage is plain integers, so all-zero is a valid value.
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: `ru` is a valid, writable rusage.
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) };
    // Bytes on macOS, KiB on Linux.
    if cfg!(target_os = "macos") {
        ru.ru_maxrss
    } else {
        ru.ru_maxrss * 1024
    }
}

#[test]
fn a_5_mb_burst_finishes_with_bounded_memory() {
    let before = max_rss_bytes();
    let t = Instant::now();
    let s = spawn(Shell::sh_c(
        "head -c 5242880 /dev/zero | tr '\\0' x | fold -w 100; echo; echo DONE",
    ));
    // Sample like the UI would while the burst streams.
    let mut frames = 0;
    wait(&s, 60, "the burst to finish", |s| {
        if s.proxy().take_wake() {
            let _ = s.snapshot(false);
            frames += 1;
        }
        s.exit().is_some()
    });
    let elapsed = t.elapsed();
    // The exit can be reported before the last of the output is parsed.
    wait(&s, 10, "the end of the output", |s| has_line(s, "DONE"));
    let grid_lines = s.term().lock().grid().total_lines();
    assert!(
        grid_lines <= 24 + SCROLLBACK,
        "scrollback is capped: {grid_lines} lines"
    );
    let grew = max_rss_bytes() - before;
    eprintln!(
        "5 MB burst: {elapsed:?}, {frames} sampled frames, grid {grid_lines} lines, max RSS +{} MB",
        grew >> 20
    );
    assert!(grew < 128 << 20, "max RSS grew {} MB", grew >> 20);
}

#[test]
fn explicit_spec_env_injects_loom_thread_identity_without_being_scrubbed() {
    setup();
    let dir = std::env::temp_dir();
    let spec = Spec::new(&dir)
        .shell(Shell::sh_c("printf 'TID=%s OFF=%s ROLE=%s\\n' \"$LOOM_THREAD_ID\" \"$LOOM_PORT_OFFSET\" \"$LOOM_ROLE\""))
        .env("LOOM_THREAD_ID", "t-0042")
        .env("LOOM_PORT_OFFSET", "30");
    let s = Session::spawn(spec, || {}).expect("spawn pty");
    wait(&s, 10, "env output", |s| s.exit().is_some());
    assert!(
        has_line(&s, "TID=t-0042 OFF=30 ROLE="),
        "screen:\n{}",
        s.screen_text()
    );
}


#[test]
fn a_program_asking_for_the_background_colour_gets_the_palettes_answer() {
    setup();
    let mut spec = Spec::new(std::env::temp_dir()).shell(Shell::sh_c("printf '\\033]11;?\\007\\033]10;?\\007'; sleep 5"));
    spec.palette = Some(loom_term::Palette { fg: [0xef, 0xf0, 0xf2], bg: [0x18, 0x1a, 0x1c], cursor: [0x5a, 0x5f, 0xe0], ansi: [[0; 3]; 16] });
    let s = Session::spawn(spec, || {}).expect("spawn pty");
    // The reply is typed into the PTY, so the line discipline echoes it onto the screen.
    wait(&s, 10, "both colour answers", |s| {
        let t = s.screen_text();
        t.contains("]11;rgb:1818/1a1a/1c1c") && t.contains("]10;rgb:efef/f0f0/f2f2")
    });
    s.kill();
}

fn wait_pid_gone(pid: i32, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        // SAFETY: `kill(pid, 0)` probes process existence without sending a signal.
        let rc = unsafe { libc::kill(pid, 0) };
        if rc != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

#[test]
fn dropping_a_session_reaps_a_sighup_ignoring_child_promptly() {
    let s = spawn(Shell::sh_c("trap '' HUP; echo READY; sleep 60"));
    wait(&s, 5, "trap installed", |s| has_line(s, "READY"));
    let pid = s.pid();
    drop(s);
    assert!(
        wait_pid_gone(pid, Duration::from_secs(2)),
        "SIGHUP-ignoring child pid {pid} should exit within 2s after Session::drop"
    );
}

#[test]
fn dropping_a_session_escalates_to_sigkill_when_child_ignores_hup_and_term() {
    let s = spawn(Shell::sh_c("trap '' HUP TERM; echo READY; sleep 60"));
    wait(&s, 5, "traps installed", |s| has_line(s, "READY"));
    let pid = s.pid();
    drop(s);
    assert!(
        wait_pid_gone(pid, Duration::from_secs(2)),
        "SIGHUP+SIGTERM-ignoring child pid {pid} should be SIGKILLed within 2s after Session::drop"
    );
}

#[test]
fn resize_clamps_zero_and_tiny_dimensions_without_panicking() {
    let s = spawn_ready(Shell::sh());
    for &(in_c, in_r, want_c, want_r) in &[(0u16, 0u16, 2u16, 1u16), (1, 0, 2, 1), (0, 5, 2, 5)] {
        let _ = s.resize(in_c, in_r);
        assert_eq!(s.size(), (want_c, want_r));
        let frame = s.snapshot(true);
        assert_eq!((frame.cols, frame.lines), (want_c, want_r));
    }
    assert!(s.resize(80, 24));
    s.write("echo STILL_ALIVE\n");
    wait(&s, 5, "shell responds after tiny resizes", |s| {
        has_line(s, "STILL_ALIVE")
    });
    s.kill();
}
