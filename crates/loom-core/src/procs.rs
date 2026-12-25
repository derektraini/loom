//! Worktree process inspection and active-command attribution (macOS `libproc`).
//!
//! All capture functions perform system-wide `proc_listallpids` / `proc_pidinfo` calls and must
//! run off the hub and UI threads.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;
use std::path::{Path, PathBuf};

/// How a process holds a directory (worktree or build folder).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HoldKind {
    /// Process executable lives inside the directory.
    Executable,
    /// Process current working directory is inside the directory.
    WorkingDir,
    /// Both executable and working directory are inside the directory.
    Both,
}

/// One running process attributed to a worktree or build folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeHolder {
    pub pid: i32,
    pub ppid: i32,
    /// Short process name (e.g. `zsh`, `cargo`, `node`, `loom-dev`).
    pub name: String,
    /// Full executable path, if readable.
    pub exe: Option<PathBuf>,
    /// Owning macOS `.app` bundle name (e.g. `Rex`, `Loom`, `Visual Studio Code`, `Terminal`)
    /// or multiplexer/daemon (`tmux`, `screen`, `sshd`), walked via `ppid`.
    pub parent_app: Option<String>,
    /// True when the process is a known shell with no child processes and no other foreground
    /// process group on its controlling tty.
    pub idle_shell: bool,
    /// Process cwd relative to the inspected directory (`""` for the root itself, `"crates/foo"`
    /// for a subdirectory), or `None` when matched only by executable path.
    pub relative_cwd: Option<PathBuf>,
    /// Sorted, deduplicated local TCP ports in `LISTEN` state held by this process.
    pub listening_ports: Vec<u16>,
    /// Whether this process matched via executable path, working directory, or both.
    pub hold_kind: HoldKind,
}

impl WorktreeHolder {
    /// Plain-English description of this holder, without the trailing verb.
    ///
    /// Examples:
    /// - `"an idle zsh shell in Rex"`
    /// - `"an idle zsh shell in Rex (in crates/loom-core)"`
    /// - `"node in Visual Studio Code (in apps/web, listening on port 3000)"`
    /// - `"Loom Dev"`
    pub fn describe(&self) -> String {
        let own_app = self.exe.as_deref().and_then(app_bundle_name);
        let subject = if self.idle_shell {
            let shell = self.name.strip_prefix('-').unwrap_or(&self.name);
            match &self.parent_app {
                Some(app) => format!("an idle {shell} shell in {app}"),
                None => format!("an idle {shell} shell"),
            }
        } else if let Some(app) = own_app {
            app
        } else {
            match &self.parent_app {
                Some(app) => format!("{} in {app}", self.name),
                None => self.name.clone(),
            }
        };

        let mut details: Vec<String> = Vec::new();
        if let Some(rel) = &self.relative_cwd
            && !rel.as_os_str().is_empty()
        {
            details.push(format!("in {}", rel.display()));
        }
        if !self.listening_ports.is_empty() {
            details.push(format_ports(&self.listening_ports));
        }
        if details.is_empty() {
            subject
        } else {
            format!("{subject} ({})", details.join(", "))
        }
    }
}

/// An active (non-idle) command running inside a terminal shell session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveCommand {
    pub pid: i32,
    pub name: String,
    pub listening_ports: Vec<u16>,
}

impl ActiveCommand {
    /// Short display label, e.g. `"cargo"` or `"node (port 3000)"`.
    pub fn label(&self) -> String {
        let base = if self.name.is_empty() { "a command" } else { self.name.as_str() };
        match self.listening_ports.as_slice() {
            [] => base.to_owned(),
            [p] => format!("{base} (port {p})"),
            ports => {
                let list = ports.iter().map(u16::to_string).collect::<Vec<_>>().join(", ");
                format!("{base} (ports {list})")
            }
        }
    }
}

/// One local TCP port currently listening for a thread worktree or terminal scope.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListeningPort {
    pub port: u16,
    pub pid: i32,
    pub start_time: Option<(u64, u64)>,
    pub process: String,
    pub label: Option<String>,
    pub from_terminal: bool,
}

/// Why [`stop_verified_pid`] refused or failed to signal a process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopPidError {
    InvalidPid,
    StaleIdentity,
    SignalFailed(i32),
    Unsupported,
}

/// Raw per-process record in a [`ProcessTable`] snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcEntry {
    pub pid: i32,
    pub ppid: i32,
    pub pgid: i32,
    pub tpgid: i32,
    pub start_time: Option<(u64, u64)>,
    pub name: String,
    pub exe: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
    /// Pre-populated ports for synthetic test tables; live captures query sockets lazily for
    /// matched processes only.
    pub listening_ports: Option<Vec<u16>>,
}

/// Point-in-time snapshot of running processes.
#[derive(Clone, Debug)]
pub struct ProcessTable {
    entries: HashMap<i32, ProcEntry>,
    children: HashMap<i32, Vec<i32>>,
    live: bool,
}

impl ProcessTable {
    /// Capture all running processes on this machine (including exe and cwd). Call off the hub/UI thread.
    pub fn capture() -> Option<Self> {
        let entries = capture_os_procs(true)?;
        Some(Self::build(entries, true))
    }

    /// Lightweight capture of the process tree (`pid`/`ppid`/`pgid`/`tpgid`/`name` only, without
    /// `proc_pidpath` or `PROC_PIDVNODEPATHINFO`). Used by [`active_commands_for`] off the UI thread.
    pub fn capture_tree() -> Option<Self> {
        let entries = capture_os_procs(false)?;
        Some(Self::build(entries, true))
    }

    /// Build a table from synthetic process records (for deterministic unit tests).
    pub fn from_entries(entries: Vec<ProcEntry>) -> Self {
        Self::build(entries, false)
    }

    fn build(entries: Vec<ProcEntry>, live: bool) -> Self {
        let mut map = HashMap::with_capacity(entries.len());
        let mut children: HashMap<i32, Vec<i32>> = HashMap::new();
        for e in entries {
            if e.ppid > 0 && e.ppid != e.pid {
                children.entry(e.ppid).or_default().push(e.pid);
            }
            map.insert(e.pid, e);
        }
        for kids in children.values_mut() {
            kids.sort_unstable();
        }
        Self { entries: map, children, live }
    }

    /// All executable paths captured in this snapshot.
    pub fn executables(&self) -> Vec<PathBuf> {
        self.entries.values().filter_map(|e| e.exe.clone()).collect()
    }

    /// All processes holding `dir` via their executable path or current working directory.
    ///
    /// Results are sorted with active processes and port-listeners first, idle shells last.
    pub fn holders_of(&self, dir: &Path) -> Vec<WorktreeHolder> {
        let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        let mut holders = Vec::new();
        for p in self.entries.values() {
            let exe_in = p.exe.as_deref().is_some_and(|e| e.starts_with(&dir));
            let rel_cwd = p.cwd.as_deref().and_then(|c| c.strip_prefix(&dir).ok()).map(Path::to_path_buf);
            let hold_kind = match (exe_in, rel_cwd.is_some()) {
                (true, true) => HoldKind::Both,
                (true, false) => HoldKind::Executable,
                (false, true) => HoldKind::WorkingDir,
                (false, false) => continue,
            };
            let idle_shell = self.is_idle_shell(p);
            let parent_app = self.parent_app(p.pid);
            let listening_ports = self.ports_for(p);
            holders.push(WorktreeHolder {
                pid: p.pid,
                ppid: p.ppid,
                name: p.name.clone(),
                exe: p.exe.clone(),
                parent_app,
                idle_shell,
                relative_cwd: rel_cwd,
                listening_ports,
                hold_kind,
            });
        }
        holders.sort_by(|a, b| {
            a.idle_shell
                .cmp(&b.idle_shell)
                .then_with(|| b.listening_ports.is_empty().cmp(&a.listening_ports.is_empty()).reverse())
                .then_with(|| a.pid.cmp(&b.pid))
        });
        holders
    }

    /// Listening TCP ports held by processes inside `worktree` (via `exe` or `cwd`) or by
    /// descendants of live terminal `shell_pids`, sorted by `(port, pid)`. Excludes Loom/thread
    /// agent PID trees and unlabeled macOS ephemeral ports (`>= 49152`).
    pub fn listening_ports_for(&self, worktree: Option<&Path>, shell_pids: &[i32], labels: &HashMap<u16, String>) -> Vec<ListeningPort> {
        self.listening_ports_for_excluding(worktree, shell_pids, &[], labels)
    }

    /// Same as [`Self::listening_ports_for`], additionally excluding processes rooted at
    /// `excluded_roots` while preserving user servers spawned inside embedded `shell_pids`.
    pub fn listening_ports_for_excluding(&self, worktree: Option<&Path>, shell_pids: &[i32], excluded_roots: &[i32], labels: &HashMap<u16, String>) -> Vec<ListeningPort> {
        let mut by_key: HashMap<(u16, i32), ListeningPort> = HashMap::new();
        let mut record = |p: &ProcEntry, from_terminal: bool| {
            if self.is_excluded_agent_tree(p.pid, shell_pids, excluded_roots) { return; }
            for port in self.ports_for(p) {
                if port >= EPHEMERAL_PORT_MIN && !labels.contains_key(&port) { continue; }
                by_key.entry((port, p.pid)).and_modify(|lp| lp.from_terminal |= from_terminal).or_insert_with(|| ListeningPort {
                    port, pid: p.pid, start_time: p.start_time, process: p.name.clone(), label: labels.get(&port).cloned(), from_terminal,
                });
            }
        };
        if let Some(dir) = worktree {
            let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
            for p in self.entries.values() {
                if p.exe.as_deref().is_some_and(|e| e.starts_with(&dir)) || p.cwd.as_deref().is_some_and(|c| c.starts_with(&dir)) {
                    record(p, false);
                }
            }
        }
        for &shell_pid in shell_pids {
            let Some(shell) = self.entries.get(&shell_pid) else { continue };
            let fg_pgrp = (shell.tpgid > 0 && shell.tpgid != shell.pgid).then_some(shell.tpgid);
            let (active, port_pids, _) = self.active_descendants(shell, fg_pgrp);
            for (_, d) in active { if port_pids.contains(&d.pid) { record(d, true); } }
        }
        let mut out: Vec<ListeningPort> = by_key.into_values().collect();
        out.sort_by_key(|lp| (lp.port, lp.pid));
        out
    }

    fn is_excluded_agent_tree(&self, pid: i32, shell_pids: &[i32], excluded_roots: &[i32]) -> bool {
        let (mut cur, mut seen) = (pid, HashSet::new());
        for _ in 0..32 {
            if cur <= 1 || !seen.insert(cur) { break; }
            if shell_pids.contains(&cur) { return false; }
            if excluded_roots.contains(&cur) { return true; }
            let Some(entry) = self.entries.get(&cur) else { break };
            if is_loom_or_agent_process(entry) { return true; }
            cur = entry.ppid;
        }
        false
    }

    /// True when `pid` is `ancestor_pid` or has `ancestor_pid` in its `ppid` chain.
    pub fn is_descendant_of(&self, pid: i32, ancestor_pid: i32) -> bool {
        if ancestor_pid <= 0 {
            return false;
        }
        let mut cur = pid;
        let mut seen = HashSet::new();
        for _ in 0..32 {
            if cur == ancestor_pid {
                return true;
            }
            if cur <= 1 || !seen.insert(cur) {
                break;
            }
            let Some(entry) = self.entries.get(&cur) else { break };
            cur = entry.ppid;
        }
        false
    }

    /// Detect whether a shell process (`shell_pid`) has an active (non-idle) command running.
    ///
    /// Catches both foreground jobs (`e_tpgid != pgid`) and background child processes
    /// (such as dev servers or watchers) along with any TCP ports they listen on, while
    /// ignoring long-lived prompt helpers (`gitstatusd`, `ssh-agent`, idle `zsh-async`
    /// subshells) when the shell itself holds the foreground prompt.
    pub fn active_command(&self, shell_pid: i32) -> Option<ActiveCommand> {
        let shell = self.entries.get(&shell_pid)?;
        let fg_pgrp = (shell.tpgid > 0 && shell.tpgid != shell.pgid).then_some(shell.tpgid);
        let (active, port_pids, all_ports) = self.active_descendants(shell, fg_pgrp);

        if !active.is_empty() {
            // Prefer: foreground non-shell > port-listening non-shell > deepest non-shell > deepest.
            let chosen = active
                .iter()
                .max_by_key(|(depth, d)| {
                    let non_shell = !is_shell_name(&d.name);
                    let in_fg = fg_pgrp.is_some_and(|fg| d.pgid == fg);
                    let has_port = port_pids.contains(&d.pid);
                    (in_fg && non_shell, has_port && non_shell, non_shell, *depth, std::cmp::Reverse(d.pid))
                })
                .map(|(_, d)| *d)?;
            return Some(ActiveCommand {
                pid: chosen.pid,
                name: chosen.name.clone(),
                listening_ports: all_ports,
            });
        }

        if let Some(fg) = fg_pgrp {
            let fg_entry = self.entries.get(&fg);
            let name = fg_entry.map(|e| e.name.clone()).unwrap_or_default();
            let listening_ports = fg_entry.map(|e| self.ports_for(e)).unwrap_or_default();
            return Some(ActiveCommand { pid: fg, name, listening_ports });
        }

        None
    }

    fn non_shell_ancestors(&self, shell_pid: i32, active: &[(usize, &ProcEntry)]) -> HashSet<i32> {
        let mut anc = HashSet::new();
        for (_, d) in active {
            if is_shell_name(&d.name) {
                continue;
            }
            let mut cur = d.ppid;
            let mut hops = 0;
            while cur > 1 && cur != shell_pid && hops < 32 && anc.insert(cur) {
                hops += 1;
                let Some(parent) = self.entries.get(&cur) else { break };
                cur = parent.ppid;
            }
        }
        anc
    }

    /// Descendants of `shell` that represent real commands rather than idle prompt helpers.
    fn active_descendants<'a>(&'a self, shell: &'a ProcEntry, fg_pgrp: Option<i32>) -> (Vec<(usize, &'a ProcEntry)>, HashSet<i32>, Vec<u16>) {
        let mut descendants: Vec<(usize, &'a ProcEntry)> = Vec::new();
        let mut seen: HashSet<i32> = HashSet::from([shell.pid]);
        let mut queue: VecDeque<(usize, i32)> = VecDeque::new();
        if let Some(kids) = self.children.get(&shell.pid) {
            for &kid in kids {
                if seen.insert(kid) {
                    queue.push_back((1, kid));
                }
            }
        }
        while let Some((depth, pid)) = queue.pop_front() {
            if depth > 32 {
                continue;
            }
            if let Some(entry) = self.entries.get(&pid) {
                descendants.push((depth, entry));
            }
            if let Some(kids) = self.children.get(&pid) {
                for &kid in kids {
                    if seen.insert(kid) {
                        queue.push_back((depth + 1, kid));
                    }
                }
            }
        }
        let mut all_ports: Vec<u16> = Vec::new();
        let mut port_pids: HashSet<i32> = HashSet::new();
        for (_, d) in &descendants {
            let ports = self.ports_for(d);
            if !ports.is_empty() {
                port_pids.insert(d.pid);
                all_ports.extend(ports);
            }
        }
        all_ports.sort_unstable();
        all_ports.dedup();
        let mut active: Vec<(usize, &'a ProcEntry)> = descendants
            .into_iter()
            .filter(|(_, d)| fg_pgrp.is_some_and(|fg| d.pgid == fg) || port_pids.contains(&d.pid) || !is_idle_shell_helper_name(&d.name))
            .collect();
        if fg_pgrp.is_none() {
            let anc = self.non_shell_ancestors(shell.pid, &active);
            active.retain(|(_, d)| !is_shell_name(&d.name) || port_pids.contains(&d.pid) || anc.contains(&d.pid));
        }
        (active, port_pids, all_ports)
    }

    fn ports_for(&self, p: &ProcEntry) -> Vec<u16> {
        if let Some(ports) = &p.listening_ports {
            let mut v = ports.clone();
            v.sort_unstable();
            v.dedup();
            return v;
        }
        if self.live {
            listening_tcp_ports(p.pid)
        } else {
            Vec::new()
        }
    }

    fn is_idle_shell(&self, p: &ProcEntry) -> bool {
        if !is_shell_name(&p.name) || (p.tpgid > 0 && p.tpgid != p.pgid) {
            return false;
        }
        let (active, _, _) = self.active_descendants(p, None);
        active.is_empty()
    }

    /// Walk `ppid` up to PID 1 to find the owning `.app` bundle or terminal multiplexer.
    fn parent_app(&self, pid: i32) -> Option<String> {
        let mut cur = pid;
        let mut seen = HashSet::new();
        let mut fallback: Option<String> = None;
        for _ in 0..32 {
            if cur <= 1 || !seen.insert(cur) {
                break;
            }
            let Some(entry) = self.entries.get(&cur) else { break };
            if let Some(app) = entry.exe.as_deref().and_then(app_bundle_name) {
                return Some(app);
            }
            if fallback.is_none() && cur != pid {
                let clean = entry.name.strip_prefix('-').unwrap_or(&entry.name);
                if matches!(clean, "tmux" | "screen" | "sshd" | "mosh-server") {
                    fallback = Some(clean.to_owned());
                }
            }
            cur = entry.ppid;
        }
        fallback
    }
}

/// Capture a lightweight process-tree snapshot and return active commands for each `(key, shell_pid)`.
/// Call off the hub/UI thread.
pub fn active_commands_for<K: Eq + Hash + Clone>(shells: &[(K, i32)]) -> HashMap<K, ActiveCommand> {
    if shells.is_empty() {
        return HashMap::new();
    }
    let Some(table) = ProcessTable::capture_tree() else {
        return HashMap::new();
    };
    let mut out = HashMap::new();
    for (key, pid) in shells {
        if let Some(cmd) = table.active_command(*pid) {
            out.insert(key.clone(), cmd);
        }
    }
    out
}

/// Filter out non-idle wrapper shells whose child process is already listed in `holders`.
fn compact_holders(holders: &[WorktreeHolder]) -> Vec<&WorktreeHolder> {
    let ppids_with_child_holder: HashSet<i32> = holders.iter().map(|h| h.ppid).collect();
    let kept: Vec<&WorktreeHolder> = holders
        .iter()
        .filter(|h| !(is_shell_name(&h.name) && !h.idle_shell && ppids_with_child_holder.contains(&h.pid)))
        .collect();
    if kept.is_empty() { holders.iter().collect() } else { kept }
}

/// Lowercase plain-English refusal clause for logs and `SweepReport::kept` (no trailing period).
///
/// Examples:
/// - `"an idle zsh shell in Rex is using this worktree"`
/// - `"node in Visual Studio Code (in apps/web, listening on port 3000) is using target"`
/// - `"Loom Dev is running from target"`
pub fn describe_holders(target: &str, holders: &[WorktreeHolder]) -> Option<String> {
    let shown = compact_holders(holders);
    match shown.as_slice() {
        [] => None,
        [one] => {
            let verb = if one.hold_kind == HoldKind::Executable { "is running from" } else { "is using" };
            Some(format!("{} {verb} {target}", one.describe()))
        }
        [a, b] => Some(format!("{} and {} are using {target}", a.describe(), b.describe())),
        [a, b, rest @ ..] => Some(format!("{}, {}, and {} more are using {target}", a.describe(), b.describe(), rest.len())),
    }
}

/// Complete plain-English refusal sentence (capitalizes leading `"an "`/`"a "` and ends with `.`).
pub fn holder_sentence(target: &str, holders: &[WorktreeHolder]) -> Option<String> {
    let clause = describe_holders(target, holders)?;
    let sentenced = if let Some(rest) = clause.strip_prefix("an ") {
        format!("An {rest}.")
    } else if let Some(rest) = clause.strip_prefix("a ") {
        format!("A {rest}.")
    } else {
        format!("{clause}.")
    };
    Some(sentenced)
}

fn format_ports(ports: &[u16]) -> String {
    match ports {
        [] => String::new(),
        [p] => format!("listening on port {p}"),
        many => {
            let list = many.iter().map(u16::to_string).collect::<Vec<_>>().join(", ");
            format!("listening on ports {list}")
        }
    }
}

/// Outermost `.app` bundle name in `exe` (e.g. `Visual Studio Code` for a nested `Code Helper.app`).
pub fn app_bundle_name(exe: &Path) -> Option<String> {
    let comps: Vec<&std::ffi::OsStr> = exe.iter().collect();
    for pair in comps.windows(2) {
        let name = pair[0].to_str()?;
        if pair[1] == "Contents"
            && let Some(app) = name.strip_suffix(".app")
            && !app.is_empty()
        {
            return Some(app.to_owned());
        }
    }
    None
}

/// Whether `name` is a known interactive shell (ignoring any leading `-` login-shell marker).
pub fn is_shell_name(name: &str) -> bool {
    let clean = name.strip_prefix('-').unwrap_or(name);
    matches!(clean, "zsh" | "bash" | "sh" | "fish" | "nu" | "tcsh" | "csh" | "ksh" | "dash" | "elvish" | "xonsh")
}

/// Long-lived prompt or session helper daemons commonly spawned by interactive shell rc files
/// (powerlevel10k `gitstatusd`, `ssh-agent`, `gpg-agent`, etc.) that stay alive while the shell
/// is idle at its prompt.
pub fn is_idle_shell_helper_name(name: &str) -> bool {
    let clean = name.strip_prefix('-').unwrap_or(name);
    clean.starts_with("gitstatusd")
        || matches!(clean, "ssh-agent" | "gpg-agent" | "dirmngr" | "keyboxd" | "scdaemon" | "dbus-daemon")
}

/// Start of the IANA / macOS dynamic/ephemeral TCP port range (`49152..=65535`).
pub const EPHEMERAL_PORT_MIN: u16 = 49_152;

/// True when `entry` is Loom itself or a thread agent runtime (`pi`, `claude`, or `~/.pi` node).
pub fn is_loom_or_agent_process(entry: &ProcEntry) -> bool {
    let is_name = |n: &str| matches!(n, "pi" | "pi-coding-agent" | "claude" | "loom" | "loom-dev" | "loom-hub" | "loomctl");
    if is_name(entry.name.strip_prefix('-').unwrap_or(&entry.name)) { return true; }
    entry.exe.as_deref().is_some_and(|exe| {
        matches!(app_bundle_name(exe).as_deref(), Some("Loom" | "Loom Dev"))
            || exe.file_name().and_then(|n| n.to_str()).is_some_and(is_name)
            || exe.components().any(|c| matches!(c.as_os_str().to_str(), Some(".pi" | "pi-coding-agent" | "@earendil-works")))
    })
}

/// Maximum byte length accepted for `<worktree>/.loom/ports.json`.
pub const MAX_PORT_LABELS_BYTES: u64 = 64 * 1024;

/// Load optional port labels from `<worktree>/.loom/ports.json` off the UI thread.
///
/// Supports both a flat map (`{"3000": "Web", "8080": "API"}`) and an offset-aware list
/// (`{"ports": [{"port": 3000, "label": "Web", "offset": true}]}`). When `"offset": true`,
/// adds `offset` (`LOOM_PORT_OFFSET`) so one committed file labels every parallel worktree.
/// Silently ignores absent, oversized (`> 64 KiB`), or malformed files.
pub fn load_port_labels(worktree: &Path, offset: Option<u32>) -> HashMap<u16, String> {
    let path = worktree.join(".loom").join("ports.json");
    let Ok(meta) = std::fs::metadata(&path) else {
        return HashMap::new();
    };
    if !meta.is_file() || meta.len() > MAX_PORT_LABELS_BYTES {
        return HashMap::new();
    }
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return HashMap::new();
    };
    if raw.len() as u64 > MAX_PORT_LABELS_BYTES {
        return HashMap::new();
    }
    parse_port_labels(&raw, offset)
}

fn parse_port_labels(raw: &str, offset: Option<u32>) -> HashMap<u16, String> {
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(raw) else {
        return HashMap::new();
    };
    let mut out = HashMap::new();
    if let Some(serde_json::Value::Array(items)) = map.get("ports") {
        let delta = offset.unwrap_or(0);
        for item in items {
            let Some(obj) = item.as_object() else { continue };
            let Some(base) = obj.get("port").and_then(|v| v.as_u64()).and_then(|n| u16::try_from(n).ok()).filter(|&p| p > 0) else {
                continue;
            };
            let Some(label) = obj.get("label").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            let apply_offset = obj.get("offset").and_then(|v| v.as_bool()).unwrap_or(false);
            let port = if apply_offset {
                let Some(shifted) = u32::from(base).checked_add(delta).and_then(|p| u16::try_from(p).ok()).filter(|&p| p > 0) else {
                    continue;
                };
                shifted
            } else {
                base
            };
            out.insert(port, label.to_owned());
        }
    }
    for (k, v) in &map {
        if let Ok(port) = k.trim().parse::<u16>()
            && port > 0
            && let Some(label) = v.as_str().map(str::trim).filter(|s| !s.is_empty())
        {
            out.entry(port).or_insert_with(|| label.to_owned());
        }
    }
    out
}

/// Query the kernel process start timestamp `(pbi_start_tvsec, pbi_start_tvusec)` for `pid`.
#[cfg(target_os = "macos")]
pub fn proc_start_time(pid: i32) -> Option<(u64, u64)> {
    if pid <= 0 {
        return None;
    }
    // SAFETY: all-zero `proc_bsdinfo` is valid before `proc_pidinfo` fills it.
    let mut bsd: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let bsd_size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `bsd` is writable for `bsd_size` bytes.
    let got = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut bsd).cast(), bsd_size) };
    (got == bsd_size).then_some((bsd.pbi_start_tvsec, bsd.pbi_start_tvusec))
}

/// Send `SIGTERM` to `pid` only after verifying `pid > 1`, `pid != self`, and its live BSD
/// start time still matches `expected` immediately before signaling. Never uses `pkill` or names.
#[cfg(target_os = "macos")]
pub fn stop_verified_pid(pid: i32, expected: (u64, u64)) -> Result<(), StopPidError> {
    if pid <= 1 || pid == std::process::id() as i32 {
        return Err(StopPidError::InvalidPid);
    }
    if expected == (0, 0) {
        return Err(StopPidError::StaleIdentity);
    }
    let Some(actual) = proc_start_time(pid) else {
        return Err(StopPidError::StaleIdentity);
    };
    if actual != expected {
        return Err(StopPidError::StaleIdentity);
    }
    // SAFETY: `pid > 1`, not self, and identity-verified against `PROC_PIDTBSDINFO` start time.
    let rc = unsafe { libc::kill(pid, libc::SIGTERM) };
    if rc == 0 {
        Ok(())
    } else {
        let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        if errno == libc::ESRCH { Err(StopPidError::StaleIdentity) } else { Err(StopPidError::SignalFailed(errno)) }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn proc_start_time(_pid: i32) -> Option<(u64, u64)> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn stop_verified_pid(_pid: i32, _expected: (u64, u64)) -> Result<(), StopPidError> {
    Err(StopPidError::Unsupported)
}

// ---- macOS libproc FFI -------------------------------------------------------------------

#[cfg(target_os = "macos")]
fn c_bytes_until_nul(raw: &[libc::c_char]) -> &[u8] {
    let len = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
    // SAFETY: `c_char` and `u8` have the same size (1) and alignment (1); `len <= raw.len()`.
    unsafe { std::slice::from_raw_parts(raw.as_ptr().cast::<u8>(), len) }
}

#[cfg(target_os = "macos")]
fn capture_os_procs(with_paths: bool) -> Option<Vec<ProcEntry>> {
    use std::os::unix::ffi::OsStrExt;

    // Ask macOS how many bytes the PID list needs, then add headroom for forks between calls.
    // SAFETY: null pointer with 0 buffer size is the documented query form of proc_listallpids.
    let needed = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    let cap = if needed > 0 { (needed as usize).saturating_add(128) } else { 8192 };
    let mut pids: Vec<libc::c_int> = vec![0; cap];
    // SAFETY: `pids` is valid for its whole byte length; proc_listallpids writes at most that.
    let n = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), (pids.len() * std::mem::size_of::<libc::c_int>()) as libc::c_int) };
    if n <= 0 {
        return None;
    }

    let mut path_buf = if with_paths { vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize] } else { Vec::new() };
    let mut out = Vec::with_capacity(n as usize);
    for &pid in pids.iter().take((n as usize).min(pids.len())) {
        if pid <= 0 {
            continue;
        }
        // SAFETY: all-zero `proc_bsdinfo` is valid to initialize before `proc_pidinfo` fills it.
        let mut bsd: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let bsd_size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: `bsd` is writable for `bsd_size` bytes.
        let got_bsd = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut bsd).cast(), bsd_size) };

        let exe = if with_paths {
            // SAFETY: `path_buf` is writable for `path_buf.len()` bytes.
            let plen = unsafe { libc::proc_pidpath(pid, path_buf.as_mut_ptr().cast(), path_buf.len() as u32) };
            (plen > 0).then(|| PathBuf::from(std::ffi::OsStr::from_bytes(&path_buf[..plen as usize])))
        } else {
            None
        };

        if got_bsd < bsd_size && exe.is_none() {
            continue;
        }

        let cwd = if with_paths {
            // SAFETY: all-zero `proc_vnodepathinfo` is valid before `proc_pidinfo` fills it.
            let mut vnode: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
            let vnode_size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
            // SAFETY: `vnode` is writable for `vnode_size` bytes.
            let got_vnode = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDVNODEPATHINFO, 0, (&raw mut vnode).cast(), vnode_size) };
            if got_vnode == vnode_size {
                let bytes = c_bytes_until_nul(vnode.pvi_cdir.vip_path.as_flattened());
                (!bytes.is_empty()).then(|| PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
            } else {
                None
            }
        } else {
            None
        };

        let name = if got_bsd == bsd_size {
            let long = c_bytes_until_nul(&bsd.pbi_name);
            let chosen = if !long.is_empty() { long } else { c_bytes_until_nul(&bsd.pbi_comm) };
            let s = String::from_utf8_lossy(chosen).into_owned();
            if !s.is_empty() {
                s
            } else {
                exe.as_deref().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
            }
        } else {
            exe.as_deref().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        };

        let (ppid, pgid, tpgid, start_time) = if got_bsd == bsd_size {
            (bsd.pbi_ppid as i32, bsd.pbi_pgid as i32, bsd.e_tpgid as i32, Some((bsd.pbi_start_tvsec, bsd.pbi_start_tvusec)))
        } else {
            (0, 0, 0, None)
        };

        out.push(ProcEntry { pid, ppid, pgid, tpgid, start_time, name, exe, cwd, listening_ports: None });
    }
    Some(out)
}

/// Local TCP ports currently in `LISTEN` state for `pid` (sorted, deduplicated).
#[cfg(target_os = "macos")]
pub fn listening_tcp_ports(pid: i32) -> Vec<u16> {
    // From macOS `<sys/proc_info.h>` (verified against SDK ABI):
    //   sizeof(struct socket_fdinfo) = 792
    //   offsetof(struct socket_fdinfo, psi.soi_kind) = 256
    //   offsetof(struct socket_fdinfo, psi.soi_proto.pri_tcp.tcpsi_ini.insi_lport) = 268
    //   offsetof(struct socket_fdinfo, psi.soi_proto.pri_tcp.tcpsi_state) = 344
    const PROC_PIDFDSOCKETINFO: libc::c_int = 3;
    const SOCKET_FDINFO_SIZE: usize = 792;
    const OFFSET_SOI_KIND: usize = 256;
    const OFFSET_TCP_LPORT: usize = 268;
    const OFFSET_TCP_STATE: usize = 344;
    const SOCKINFO_TCP: i32 = 2;
    const TSI_S_LISTEN: i32 = 1;

    #[repr(C, align(8))]
    struct RawSocketFdInfo([u8; SOCKET_FDINFO_SIZE]);

    // SAFETY: null pointer with size 0 queries the required buffer size for PROC_PIDLISTFDS.
    let needed = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    if needed <= 0 {
        return Vec::new();
    }
    let fd_size = std::mem::size_of::<libc::proc_fdinfo>();
    let count = (needed as usize / fd_size).saturating_add(16);
    let mut fds: Vec<libc::proc_fdinfo> = vec![
        libc::proc_fdinfo { proc_fd: 0, proc_fdtype: 0 };
        count
    ];
    // SAFETY: `fds` is valid for `fds.len() * fd_size` bytes.
    let bytes = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, fds.as_mut_ptr().cast(), (fds.len() * fd_size) as libc::c_int) };
    if bytes <= 0 {
        return Vec::new();
    }
    let n = (bytes as usize / fd_size).min(fds.len());
    let mut ports = Vec::new();
    let mut info = RawSocketFdInfo([0u8; SOCKET_FDINFO_SIZE]);
    for fd in &fds[..n] {
        if fd.proc_fdtype != libc::PROX_FDTYPE_SOCKET as u32 {
            continue;
        }
        // SAFETY: `info.0` is 8-byte aligned and writable for `SOCKET_FDINFO_SIZE` bytes.
        let got = unsafe { libc::proc_pidfdinfo(pid, fd.proc_fd, PROC_PIDFDSOCKETINFO, info.0.as_mut_ptr().cast(), SOCKET_FDINFO_SIZE as libc::c_int) };
        if got < (OFFSET_TCP_STATE + 4) as libc::c_int {
            continue;
        }
        let kind = i32::from_ne_bytes(info.0[OFFSET_SOI_KIND..OFFSET_SOI_KIND + 4].try_into().unwrap_or([0; 4]));
        let state = i32::from_ne_bytes(info.0[OFFSET_TCP_STATE..OFFSET_TCP_STATE + 4].try_into().unwrap_or([0; 4]));
        if kind == SOCKINFO_TCP && state == TSI_S_LISTEN {
            let raw_lport = i32::from_ne_bytes(info.0[OFFSET_TCP_LPORT..OFFSET_TCP_LPORT + 4].try_into().unwrap_or([0; 4]));
            let port = u16::from_be(raw_lport as u16);
            if port > 0 {
                ports.push(port);
            }
        }
    }
    ports.sort_unstable();
    ports.dedup();
    ports
}

#[cfg(not(target_os = "macos"))]
fn capture_os_procs(_with_paths: bool) -> Option<Vec<ProcEntry>> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn listening_tcp_ports(_pid: i32) -> Vec<u16> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry((pid, ppid, pgid, tpgid): (i32, i32, i32, i32), name: &str, exe: Option<&str>, cwd: Option<&str>, ports: &[u16]) -> ProcEntry {
        ProcEntry {
            pid,
            ppid,
            pgid,
            tpgid,
            start_time: None,
            name: name.to_owned(),
            exe: exe.map(PathBuf::from),
            cwd: cwd.map(PathBuf::from),
            listening_ports: Some(ports.to_vec()),
        }
    }

    #[test]
    fn app_bundle_name_picks_outermost_app() {
        assert_eq!(app_bundle_name(Path::new("/Applications/Rex.app/Contents/MacOS/rex")).as_deref(), Some("Rex"));
        assert_eq!(
            app_bundle_name(Path::new("/Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper.app/Contents/MacOS/Code Helper")).as_deref(),
            Some("Visual Studio Code")
        );
        assert_eq!(app_bundle_name(Path::new("/usr/bin/zsh")), None);
    }

    #[test]
    fn holders_attribute_parent_app_idle_shell_relative_cwd_and_ports() {
        let table = ProcessTable::from_entries(vec![
            entry((10, 1, 10, 0), "rex", Some("/Applications/Rex.app/Contents/MacOS/rex"), Some("/"), &[]),
            entry((11, 10, 11, 11), "-zsh", Some("/bin/zsh"), Some("/w/t-0001/crates/loom-core"), &[]),
            entry((20, 1, 20, 0), "Electron", Some("/Applications/Visual Studio Code.app/Contents/MacOS/Electron"), Some("/"), &[]),
            entry((21, 20, 21, 22), "zsh", Some("/bin/zsh"), Some("/w/t-0001/apps/web"), &[]),
            entry((22, 21, 22, 22), "node", Some("/opt/homebrew/bin/node"), Some("/w/t-0001/apps/web"), &[3000]),
            // Sibling prefix must not match.
            entry((30, 10, 30, 30), "zsh", Some("/bin/zsh"), Some("/w/t-0001-extra"), &[]),
            // Executable running from inside the worktree with cwd outside.
            entry((40, 1, 40, 0), "loom-dev", Some("/w/t-0001/target/Loom Dev.app/Contents/MacOS/loom-dev"), Some("/"), &[]),
        ]);

        let holders = table.holders_of(Path::new("/w/t-0001"));
        assert_eq!(holders.len(), 4, "sibling prefix excluded: {holders:?}");

        let node = holders.iter().find(|h| h.pid == 22).unwrap();
        assert_eq!(node.parent_app.as_deref(), Some("Visual Studio Code"));
        assert!(!node.idle_shell);
        assert_eq!(node.relative_cwd.as_deref(), Some(Path::new("apps/web")));
        assert_eq!(node.listening_ports, vec![3000]);
        assert_eq!(node.describe(), "node in Visual Studio Code (in apps/web, listening on port 3000)");

        let idle = holders.iter().find(|h| h.pid == 11).unwrap();
        assert_eq!(idle.parent_app.as_deref(), Some("Rex"));
        assert!(idle.idle_shell);
        assert_eq!(idle.relative_cwd.as_deref(), Some(Path::new("crates/loom-core")));
        assert_eq!(idle.describe(), "an idle zsh shell in Rex (in crates/loom-core)");

        let exe_only = holders.iter().find(|h| h.pid == 40).unwrap();
        assert_eq!(exe_only.hold_kind, HoldKind::Executable);
        assert_eq!(exe_only.relative_cwd, None);
        assert_eq!(exe_only.describe(), "Loom Dev");

        // Wrapper shell pid 21 is compacted away because its child `node` (pid 22) is already in holders.
        let sentence = holder_sentence("this worktree", &holders).unwrap();
        assert!(sentence.contains("node in Visual Studio Code (in apps/web, listening on port 3000)"), "{sentence}");
        assert!(!sentence.contains("zsh in Visual Studio Code"), "wrapper shell should be compacted: {sentence}");
    }

    #[test]
    fn holder_sentence_formats_single_and_multiple_holders() {
        let idle = WorktreeHolder {
            pid: 11,
            ppid: 10,
            name: "-zsh".into(),
            exe: Some(PathBuf::from("/bin/zsh")),
            parent_app: Some("Rex".into()),
            idle_shell: true,
            relative_cwd: Some(PathBuf::new()),
            listening_ports: vec![],
            hold_kind: HoldKind::WorkingDir,
        };
        assert_eq!(holder_sentence("this worktree", &[idle]).as_deref(), Some("An idle zsh shell in Rex is using this worktree."));

        let exe = WorktreeHolder {
            pid: 40,
            ppid: 1,
            name: "loom-dev".into(),
            exe: Some(PathBuf::from("/w/t-0001/target/Loom Dev.app/Contents/MacOS/loom-dev")),
            parent_app: Some("Loom Dev".into()),
            idle_shell: false,
            relative_cwd: None,
            listening_ports: vec![],
            hold_kind: HoldKind::Executable,
        };
        assert_eq!(describe_holders("target", &[exe]).as_deref(), Some("Loom Dev is running from target"));
    }

    #[test]
    fn active_command_detects_foreground_and_background_jobs_and_ignores_idle_shells() {
        let table = ProcessTable::from_entries(vec![
            // Idle shell.
            entry((100, 1, 100, 100), "zsh", Some("/bin/zsh"), Some("/w/t-1"), &[]),
            // Shell with background dev server (tpgid == pgid, so tcgetpgrp alone would say Idle!).
            entry((200, 1, 200, 200), "zsh", Some("/bin/zsh"), Some("/w/t-2"), &[]),
            entry((201, 200, 201, 200), "node", Some("/usr/local/bin/node"), Some("/w/t-2"), &[5173]),
            // Shell with foreground cargo test -> rustc.
            entry((300, 1, 300, 301), "zsh", Some("/bin/zsh"), Some("/w/t-3"), &[]),
            entry((301, 300, 301, 301), "cargo", Some("/usr/local/bin/cargo"), Some("/w/t-3"), &[]),
            entry((302, 301, 301, 301), "rustc", Some("/usr/local/bin/rustc"), Some("/w/t-3"), &[]),
        ]);

        assert_eq!(table.active_command(100), None);
        let bg = table.active_command(200).expect("background node server detected");
        assert_eq!(bg.name, "node");
        assert_eq!(bg.listening_ports, vec![5173]);
        assert_eq!(bg.label(), "node (port 5173)");

        let fg = table.active_command(300).expect("foreground cargo/rustc detected");
        assert_eq!(fg.name, "rustc");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn live_capture_sees_this_process_and_its_listening_tcp_port() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let pid = std::process::id() as i32;
        let ports = listening_tcp_ports(pid);
        assert!(ports.contains(&port), "expected port {port} in {ports:?}");

        let table = ProcessTable::capture().expect("proc_listallpids available");
        let me = table.entries.get(&pid).expect("current process in table");
        assert!(me.exe.is_some());
        assert!(me.cwd.is_some());
        assert!(me.start_time.is_some_and(|(sec, _)| sec > 0), "start_time populated: {:?}", me.start_time);

        let cwd = me.cwd.as_deref().unwrap();
        let labels = HashMap::from([(port, "Test".to_owned())]);
        let found = if table.is_excluded_agent_tree(pid, &[], &[]) {
            // When tests themselves run under Loom / pi, the live filter excludes this process tree.
            assert!(
                !table.listening_ports_for(Some(cwd), &[], &labels).iter().any(|p| p.pid == pid && p.port == port),
                "agent-hosted test process must be excluded by default"
            );
            table.listening_ports_for(Some(cwd), &[me.ppid], &labels)
        } else {
            table.listening_ports_for(Some(cwd), &[], &labels)
        };
        let lp = found.iter().find(|p| p.port == port && p.pid == pid).expect("listener detected via worktree");
        assert_eq!(lp.label.as_deref(), Some("Test"));
        assert!(lp.start_time.is_some_and(|(sec, _)| sec > 0));
        drop(listener);
    }

    #[test]
    fn listening_ports_for_dedups_and_sorts_worktree_and_terminal_sources() {
        let mut p1 = entry((50, 1, 50, 50), "zsh", Some("/bin/zsh"), Some("/w/t-1"), &[]);
        p1.start_time = Some((100, 1));
        let mut p2 = entry((51, 50, 51, 50), "node", Some("/usr/local/bin/node"), Some("/w/t-1"), &[8080, 3010]);
        p2.start_time = Some((100, 2));
        let mut p3 = entry((60, 1, 60, 60), "python3", Some("/usr/bin/python3"), Some("/w/t-1/api"), &[3010]);
        p3.start_time = Some((100, 3));
        let table = ProcessTable::from_entries(vec![p1, p2, p3]);
        let labels = HashMap::from([(3010, "Web".to_owned()), (8080, "API".to_owned())]);
        let ports = table.listening_ports_for(Some(Path::new("/w/t-1")), &[50], &labels);
        assert_eq!(ports.len(), 3);
        assert_eq!((ports[0].port, ports[0].pid, ports[0].from_terminal, ports[0].label.as_deref()), (3010, 51, true, Some("Web")));
        assert_eq!((ports[1].port, ports[1].pid, ports[1].from_terminal, ports[1].label.as_deref()), (3010, 60, false, Some("Web")));
        assert_eq!((ports[2].port, ports[2].pid, ports[2].from_terminal, ports[2].label.as_deref()), (8080, 51, true, Some("API")));
    }

    #[test]
    fn listening_ports_for_excludes_unlabeled_ephemeral_ports_and_keeps_labeled_ones() {
        let p = entry((70, 1, 70, 70), "node", Some("/opt/homebrew/bin/node"), Some("/w/t-1"), &[3000, 49_151, 49_152, 54_321, 61_000]);
        let table = ProcessTable::from_entries(vec![p]);
        let labels = HashMap::from([(61_000, "Custom".to_owned())]);
        let ports = table.listening_ports_for(Some(Path::new("/w/t-1")), &[], &labels);
        let nums: Vec<u16> = ports.iter().map(|lp| lp.port).collect();
        assert_eq!(nums, vec![3000, 49_151, 61_000], "unlabeled >= 49152 excluded; < 49152 and labeled kept");
        assert_eq!(ports[2].label.as_deref(), Some("Custom"));
    }

    #[test]
    fn listening_ports_for_excludes_loom_and_agent_pid_trees_but_keeps_terminal_dev_servers() {
        let table = ProcessTable::from_entries(vec![
            // Loom app process (pid 10) hosting both a worker agent and an embedded terminal shell.
            entry((10, 1, 10, 0), "loom", Some("/Applications/Loom.app/Contents/MacOS/loom"), Some("/"), &[]),
            // Worker pi agent spawned directly by Loom + its node MCP child (both must be excluded).
            entry((20, 10, 20, 0), "node", Some("/opt/homebrew/bin/node"), Some("/w/t-1"), &[9229]),
            entry((21, 20, 21, 0), "node", Some("/opt/homebrew/bin/node"), Some("/w/t-1"), &[4321]),
            // Standalone/reparented pi runtime + child server (must be excluded).
            entry((30, 1, 30, 0), "pi", Some("/Users/u/.pi/versions/1.8.0/app/pi"), Some("/w/t-1"), &[4100]),
            entry((31, 30, 31, 0), "node", Some("/opt/homebrew/bin/node"), Some("/w/t-1"), &[4101]),
            // Node binary running directly from ~/.pi (must be excluded).
            entry((35, 1, 35, 0), "node", Some("/Users/u/.pi/versions/1.8.0/bin/node"), Some("/w/t-1"), &[4102]),
            // Embedded ⌘J terminal shell under Loom (pid 40 in shell_pids) -> user vite dev server (MUST be kept!).
            entry((40, 10, 40, 40), "zsh", Some("/bin/zsh"), Some("/w/t-1"), &[]),
            entry((41, 40, 41, 40), "node", Some("/opt/homebrew/bin/node"), Some("/w/t-1"), &[5173, 55_000]),
            // External terminal dev server in Rex (MUST be kept!).
            entry((50, 1, 50, 0), "rex", Some("/Applications/Rex.app/Contents/MacOS/rex"), Some("/"), &[]),
            entry((51, 50, 51, 51), "zsh", Some("/bin/zsh"), Some("/w/t-1"), &[]),
            entry((52, 51, 52, 51), "cargo", Some("/Users/u/.cargo/bin/cargo"), Some("/w/t-1"), &[8080]),
        ]);

        let labels = HashMap::new();
        let ports = table.listening_ports_for_excluding(Some(Path::new("/w/t-1")), &[40], &[10], &labels);
        let got: Vec<(u16, i32, bool)> = ports.iter().map(|p| (p.port, p.pid, p.from_terminal)).collect();
        assert_eq!(got, vec![(5173, 41, true), (8080, 52, false)], "only real terminal & external dev servers kept: {ports:?}");
    }

    #[test]
    fn load_port_labels_handles_flat_offset_malformed_and_oversized() {
        let dir = std::env::temp_dir().join(format!("loom-port-labels-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".loom")).unwrap();

        // Missing file -> empty.
        assert!(load_port_labels(&dir, Some(10)).is_empty());

        // Flat map.
        std::fs::write(dir.join(".loom/ports.json"), r#"{"3000": "Web", "8080": "API", "bad": "X", "0": "Zero"}"#).unwrap();
        let flat = load_port_labels(&dir, Some(10));
        assert_eq!(flat.get(&3000).map(String::as_str), Some("Web"));
        assert_eq!(flat.get(&8080).map(String::as_str), Some("API"));
        assert_eq!(flat.len(), 2);

        // Offset-aware list.
        std::fs::write(
            dir.join(".loom/ports.json"),
            r#"{"ports":[{"port":3000,"label":"Web","offset":true},{"port":5432,"label":"Postgres","offset":false}]}"#,
        )
        .unwrap();
        let shifted = load_port_labels(&dir, Some(20));
        assert_eq!(shifted.get(&3020).map(String::as_str), Some("Web"));
        assert_eq!(shifted.get(&5432).map(String::as_str), Some("Postgres"));
        assert_eq!(shifted.len(), 2);
        let unshifted = load_port_labels(&dir, None);
        assert_eq!(unshifted.get(&3000).map(String::as_str), Some("Web"));

        // Malformed JSON -> silent empty.
        std::fs::write(dir.join(".loom/ports.json"), "{not json").unwrap();
        assert!(load_port_labels(&dir, Some(10)).is_empty());

        // Oversized (> 64 KiB) -> silent empty.
        let big = format!(r#"{{"3000":"{}"}}"#, "a".repeat((MAX_PORT_LABELS_BYTES as usize) + 16));
        std::fs::write(dir.join(".loom/ports.json"), big).unwrap();
        assert!(load_port_labels(&dir, Some(10)).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn stop_verified_pid_guards_identity_and_stops_matching_child() {
        let me = std::process::id() as i32;
        let my_start = proc_start_time(me).expect("current process start time");
        assert_eq!(stop_verified_pid(0, my_start), Err(StopPidError::InvalidPid));
        assert_eq!(stop_verified_pid(1, my_start), Err(StopPidError::InvalidPid));
        assert_eq!(stop_verified_pid(-5, my_start), Err(StopPidError::InvalidPid));
        assert_eq!(stop_verified_pid(me, my_start), Err(StopPidError::InvalidPid));

        let mut child = std::process::Command::new("/bin/sleep").arg("30").spawn().expect("spawn sleep");
        let cpid = child.id() as i32;
        let cstart = proc_start_time(cpid).expect("child start time");
        // Mismatched start time is refused and leaves the child alive.
        assert_eq!(stop_verified_pid(cpid, (cstart.0.saturating_add(1), cstart.1)), Err(StopPidError::StaleIdentity));
        assert_eq!(stop_verified_pid(cpid, (0, 0)), Err(StopPidError::StaleIdentity));
        assert!(child.try_wait().unwrap().is_none(), "child must remain alive on stale identity");

        // Matching (pid, start_time) sends SIGTERM cleanly and reaps the child.
        assert_eq!(stop_verified_pid(cpid, cstart), Ok(()));
        let status = child.wait().expect("reap stopped child");
        assert!(!status.success(), "sleep exited by SIGTERM");
    }
}
