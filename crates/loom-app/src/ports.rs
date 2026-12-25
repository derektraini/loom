//! Off-thread listening-port monitor and PID-verified process stopper.
//!
//! Runs strictly outside `view/` and off the UI thread. Polls lazily on a bounded 3 s cadence
//! only while a thread, Review, or the bottom terminal pane is visible, and never polls in
//! fixture scenes.

use crate::state::{Screen, UiState};
use loom_core::procs::{ListeningPort, ProcessTable, StopPidError, load_port_labels, stop_verified_pid};
use rune::Tx;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc;

/// Bounded polling cadence while a thread, Review, or terminal pane is visible.
pub const PORTS_POLL_SECS: f64 = 3.0;

struct StopOutcome {
    message: String,
}

/// Embedded on [`UiState`]: cached listening ports per scope key (`thread:<slug>:<tid>` or
/// `coord:<slug>:<repo>`) and background probe/stop channels.
pub struct PortMonitor {
    pub ports_by_scope: HashMap<String, Vec<ListeningPort>>,
    probe_rx: Option<mpsc::Receiver<(String, Vec<ListeningPort>)>>,
    probe_at: f64,
    stop_rx: Option<mpsc::Receiver<StopOutcome>>,
    pub stop_inflight: bool,
}

impl Default for PortMonitor {
    fn default() -> Self {
        Self {
            ports_by_scope: HashMap::new(),
            probe_rx: None,
            probe_at: f64::NEG_INFINITY,
            stop_rx: None,
            stop_inflight: false,
        }
    }
}

impl PortMonitor {
    pub fn for_scope(&self, scope_key: &str) -> &[ListeningPort] {
        self.ports_by_scope.get(scope_key).map(Vec::as_slice).unwrap_or(&[])
    }
}

/// Canonical scope key for one thread, matching `loom_term::ScopeKey::thread`.
pub fn thread_scope_key(slug: &str, tid: &str) -> String {
    format!("thread:{slug}:{tid}")
}

/// Trigger an immediate off-thread refresh on the next `bridge::poll`.
pub fn refresh_now(s: &mut UiState) {
    s.ports.probe_at = f64::NEG_INFINITY;
    let w = s.waker.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(w) = w {
        w();
    }
}

/// Stop a listening process off-thread after re-verifying `(pid, start_time)` against
/// `PROC_PIDTBSDINFO` right before `SIGTERM`.
pub fn stop_process(s: &mut UiState, pid: i32, start: (u64, u64), port: u16, process: String) {
    if s.ports.stop_inflight {
        return;
    }
    if s.harness.fixture {
        // In fixture scenes, remove the synthetic entry directly without signaling any OS process.
        for ports in s.ports.ports_by_scope.values_mut() {
            ports.retain(|p| !(p.pid == pid && p.port == port));
        }
        s.toast(format!("Stopped {process} (pid {pid}) on :{port}"));
        return;
    }
    s.ports.stop_inflight = true;
    let (tx, rx) = mpsc::channel();
    let waker = s.waker.clone();
    if std::thread::Builder::new()
        .name("loom-port-stop".into())
        .spawn(move || {
            let message = match stop_verified_pid(pid, start) {
                Ok(()) => format!("Stopped {process} (pid {pid}) on :{port}"),
                Err(StopPidError::StaleIdentity) => "Process already exited or changed".to_owned(),
                Err(StopPidError::InvalidPid) => format!("Refused to stop pid {pid}"),
                Err(StopPidError::SignalFailed(errno)) => format!("Could not stop {process} (pid {pid}): OS error {errno}"),
                Err(StopPidError::Unsupported) => "Stopping processes is not supported on this platform".to_owned(),
            };
            let _ = tx.send(StopOutcome { message });
            let w = waker.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(w) = w {
                w();
            }
        })
        .is_ok()
    {
        s.ports.stop_rx = Some(rx);
    } else {
        s.ports.stop_inflight = false;
        s.toast("Could not start stop request");
    }
}

/// Called from `bridge::poll`. Returns `true` only when visible port state or toasts changed.
pub fn poll(s: &mut UiState, clock: f64, tx: &mut Tx) -> bool {
    if s.harness.fixture {
        return false;
    }
    let mut changed = drain_stop_outcome(s);
    changed |= drain_probe_result(s);

    let gate_open = s.open_thread.is_some() || s.screen == Screen::Review || s.terminal.open;
    if !gate_open {
        return changed;
    }
    let Some(target) = active_probe_target(s) else {
        return changed;
    };
    if s.ports.probe_rx.is_none() && clock - s.ports.probe_at >= PORTS_POLL_SECS {
        s.ports.probe_at = clock;
        spawn_probe(s, target);
    }
    if s.ports.probe_at.is_finite() {
        tx.wake_at(s.ports.probe_at + PORTS_POLL_SECS);
    } else {
        tx.wake_at(clock + PORTS_POLL_SECS);
    }
    changed
}

fn drain_stop_outcome(s: &mut UiState) -> bool {
    let Some(rx) = &s.ports.stop_rx else { return false };
    match rx.try_recv() {
        Ok(outcome) => {
            s.ports.stop_rx = None;
            s.ports.stop_inflight = false;
            s.ports.probe_at = f64::NEG_INFINITY;
            s.toast(outcome.message);
            true
        }
        Err(mpsc::TryRecvError::Disconnected) => {
            s.ports.stop_rx = None;
            s.ports.stop_inflight = false;
            false
        }
        Err(mpsc::TryRecvError::Empty) => false,
    }
}

fn drain_probe_result(s: &mut UiState) -> bool {
    let Some(rx) = &s.ports.probe_rx else { return false };
    match rx.try_recv() {
        Ok((scope_key, fresh)) => {
            s.ports.probe_rx = None;
            let prev = s.ports.ports_by_scope.get(&scope_key).map(Vec::as_slice).unwrap_or(&[]);
            if prev == fresh.as_slice() {
                return false;
            }
            if fresh.is_empty() {
                s.ports.ports_by_scope.remove(&scope_key);
            } else {
                s.ports.ports_by_scope.insert(scope_key, fresh);
            }
            true
        }
        Err(mpsc::TryRecvError::Disconnected) => {
            s.ports.probe_rx = None;
            false
        }
        Err(mpsc::TryRecvError::Empty) => false,
    }
}

fn spawn_probe(s: &mut UiState, target: ProbeTarget) {
    let (tx_probe, rx_probe) = mpsc::channel();
    let waker = s.waker.clone();
    if std::thread::Builder::new()
        .name("loom-port-probe".into())
        .spawn(move || {
            let ports = run_probe(&target);
            let _ = tx_probe.send((target.scope_key, ports));
            let w = waker.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(w) = w {
                w();
            }
        })
        .is_ok()
    {
        s.ports.probe_rx = Some(rx_probe);
    }
}

struct ProbeTarget {
    scope_key: String,
    worktree: Option<PathBuf>,
    port_offset: Option<u32>,
    shell_pids: Vec<i32>,
}

fn active_probe_target(s: &UiState) -> Option<ProbeTarget> {
    let sc = crate::terminal::scope(s)?;
    let scope_key = sc.key.base().as_str().to_owned();
    let active_tid = if s.screen == Screen::Review {
        s.review.as_ref().map(|r| r.tid.as_str()).or(s.open_thread.as_deref())
    } else {
        s.open_thread.as_deref()
    };
    let port_offset = active_tid.and_then(|tid| s.thread(tid)).and_then(|t| t.port_offset());
    let shell_pids: Vec<i32> = s
        .terminal
        .manager
        .iter()
        .filter(|(k, src)| k.base().as_str() == scope_key && src.exit_code().is_none())
        .filter_map(|(_, src)| src.pid())
        .collect();
    let worktree = (!sc.cwd.as_os_str().is_empty()).then_some(sc.cwd);
    Some(ProbeTarget { scope_key, worktree, port_offset, shell_pids })
}

fn run_probe(target: &ProbeTarget) -> Vec<ListeningPort> {
    let Some(table) = ProcessTable::capture() else {
        return Vec::new();
    };
    let labels = target.worktree.as_deref().map(|w| load_port_labels(w, target.port_offset)).unwrap_or_default();
    table.listening_ports_for_excluding(target.worktree.as_deref(), &target.shell_pids, &[std::process::id() as i32], &labels)
}
