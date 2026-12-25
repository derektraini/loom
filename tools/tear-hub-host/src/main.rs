//! Pass-2 `tear-host` model-based test binary driving real `Hub` + `fakeagent` + a local fake `gh`
//! binary + a worktree `setup_cmd` hook to check all `LoomHubProtocol.tla` invariants directly
//! against real Rust code and disk state:
//!
//! - `SlotCeiling`: active worker + answer slots never exceed the configured project cap (`CAP=1`).
//! - `NoConcurrentPrep`: at most one worktree `prepare()` runs at a time per thread.
//! - `NoConcurrentMerge`: at most one merge job runs at a time per thread branch (`LoomHubProtocol.tla`).
//! - `NoConcurrentRepoMerge` (extra invariant outside `LoomHubProtocol.tla`, matching `t-0161`):
//!   at most one merge job runs at a time across the same repository.
//! - `NoWorkDuringMerge`: no worker turn or worktree prep runs on a thread while a merge is in flight.
//! - `NoPausedWorker`: while the project is `Paused`, no thread is `Working` or emitting activity.
//! - `NoStrandedOutbox`: on an active project, no thread (including `Failed` after prep error)
//!   holds a `pending` user message on disk while neither `Queued` nor `Working` (guards fixed
//!   bug #1 via `StartThreadFailPrep`).
//! - `NoStrandedOutboxHealthy`: same for non-`Failed` threads.
//! - `NoUnreconciledSending`: at quiet, no user message remains in `sending` on disk (guards
//!   fixed bug #3 via `CrashMidSend` on `ReadyForReview`/`Stopped`/`Idle`/`WaitingOnYou`).
//!
//! Pass-2 actions: `StartThread { Commit | Question | Slow }`, `StartThreadFailPrep`, `Send`,
//! `StopThread`, `ResumeThread`, `Pause`, `Resume`, `Merge`, `CrashAndRecover`, `CrashMidSend`,
//! `Tick`.
//!
//! Tests served:
//! - `hub-protocol`: sequential Pass-2 model test (`maxSteps = 12`).
//! - `hub-protocol-concurrent`: concurrent-round Pass-2 model test (`concurrency = 2`, `maxSteps = 10`).
//!
//! Build:
//!   cargo build -p loom-fakeagent --bin fakeagent
//!   cargo build --manifest-path tools/tear-hub-host/Cargo.toml
//!
//! Run:
//!   LOOM_FAKEAGENT_BIN="$PWD/target/debug/fakeagent" \
//!     npx -y @anomaly/tear test --host "tools/tear-hub-host/target/debug/tear-hub-host" \
//!     --runs 25 --keep-going

use loom_core::clock::{Clock, ManualClock};
use loom_core::hub::{
    self, Command, HubHandle, HubOptions, IdleProbe, MergeTarget, ProjectEdit, SendMode, Target,
    UiEvent,
};
use loom_core::model::{
    AdvisorReview, Config, Delivery, HARD_MAX_PARALLEL, Item, ProjectStatus, StateKind, ThreadMeta,
    ThreadState, TranscriptItem, Wait,
};
use loom_core::store::{self, FaultFs, FaultKind, FsOp, Store};
use loom_engine::testing::WithEnv;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World, serve_tests};

const T0: i64 = 1_800_000_000;
const PROJECT_CAP: usize = 1;
const MAX_THREADS: usize = 2;
const SLUG: &str = "demo";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StartKind {
    Commit,
    Question,
    Slow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum HubAction {
    StartThread { kind: StartKind },
    StartThreadFailPrep,
    Send { thread: usize },
    StopThread { thread: usize },
    ResumeThread { thread: usize },
    Pause,
    Resume,
    Merge { thread: usize },
    CrashAndRecover,
    CrashMidSend { thread: usize },
    Tick,
}

#[derive(Clone, Debug, Serialize)]
struct HubReply {
    ok: bool,
    project_status: String,
    thread_count: usize,
    target_state: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
struct ThreadSnap {
    id: String,
    state: String,
    landed: bool,
    turns: u32,
    ahead: u32,
    pending_msgs: usize,
    sending_msgs: usize,
    queued_msgs: usize,
    sent_msgs: usize,
}

#[derive(Clone, Debug, Serialize)]
struct HubSnap {
    project_status: String,
    threads: Vec<ThreadSnap>,
    active_merges: BTreeMap<String, usize>,
    active_preps: BTreeMap<String, usize>,
    slot_count: usize,
    max_slots_seen: usize,
    work_during_merge: Option<String>,
    concurrent_merge: Option<String>,
    concurrent_repo_merge: Option<String>,
    concurrent_prep: Option<String>,
    paused_worker: Option<String>,
}

struct HubApp {
    root: PathBuf,
    home: PathBuf,
    scenario: PathBuf,
    log: PathBuf,
    gh_dir: PathBuf,
    gh_bin: PathBuf,
    prep_dir: PathBuf,
    store: Store,
    hub: HubHandle,
    rx: Receiver<UiEvent>,
    clock: Arc<ManualClock>,
    actual_cap: usize,
    bug: Option<String>,
    next_commit_file: usize,
    next_fail_prep: usize,
    step_seq: usize,
    /// Peak observed live + answer slot count across all drained `UiEvent`s and disk reads.
    max_slots_seen: usize,
    slot_ceiling_violation: Option<String>,
    work_during_merge_violation: Option<String>,
    concurrent_merge_violation: Option<String>,
    concurrent_repo_merge_violation: Option<String>,
    concurrent_prep_violation: Option<String>,
    paused_worker_violation: Option<String>,
    /// Turn counts recorded when a thread's branch entered `active_merges`.
    merge_start_turns: BTreeMap<String, u32>,
    /// Merge jobs started by `Hub::merge` (`Landing` entered) and not yet completed (`UiEvent::Review`).
    in_flight_merges: BTreeMap<String, usize>,
    /// Last `UiEvent::Activity` tids observed.
    last_activity_tids: Vec<String>,
    /// Threads whose active or pending initial turn is the long interruptible `job-slow` turn.
    slow_tids: BTreeSet<String>,
    /// Threads that were already `WaitingOnYou` across a `CrashAndRecover`.
    /// Matches `LoomHubProtocol.tla` (`HoldsAnswerSlot` lines 57-61 + `CrashAndRecover` line 419,
    /// `awaitingAnswer' = [t \in Threads |-> FALSE]`) and Hub's in-memory `ThreadRt.awaiting_answer`.
    recovered_waiting_tids: BTreeSet<String>,
    /// Whether this trial should remove `root` on `close`.
    owns_root: bool,
}

fn state_label(kind: StateKind) -> &'static str {
    match kind {
        StateKind::Queued => "Queued",
        StateKind::Working => "Working",
        StateKind::WaitingOnYou => "WaitingOnYou",
        StateKind::ReadyForReview => "ReadyForReview",
        StateKind::Landing => "Landing",
        StateKind::Idle => "Idle",
        StateKind::Failed => "Failed",
        StateKind::Stopped => "Stopped",
        StateKind::Resolved => "Resolved",
    }
}

fn project_status_label(status: ProjectStatus) -> &'static str {
    match status {
        ProjectStatus::Active => "active",
        ProjectStatus::Paused => "paused",
        ProjectStatus::Archived => "archived",
    }
}

fn fakeagent_bin() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        if let Some(p) = std::env::var_os("LOOM_FAKEAGENT_BIN").filter(|p| !p.is_empty()) {
            return PathBuf::from(p);
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(parent) = exe.parent()
        {
            let sibling = parent.join("fakeagent");
            if sibling.is_file() {
                return sibling;
            }
            if parent.ends_with("examples")
                && let Some(profile_dir) = parent.parent()
            {
                let bin = profile_dir.join("fakeagent");
                if bin.is_file() {
                    return bin;
                }
            }
        }
        // Check the workspace root target/debug/fakeagent beside tools/tear-hub-host.
        let workspace_bin = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/debug/fakeagent");
        if workspace_bin.is_file() {
            return workspace_bin;
        }
        loom_fakeagent::bin_path()
    })
    .clone()
}

fn run_git(dir: &Path, args: &[&str]) -> Result<String, Failure> {
    let out = loom_engine::proc::output_locked(
        std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1"),
    )
    .map_err(|e| Failure::assert("git-spawn", format!("spawn git {args:?}: {e}")))?;
    if !out.status.success() {
        return Err(Failure::assert(
            "git-exit",
            format!("git {args:?} failed: {}", String::from_utf8_lossy(&out.stderr)),
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn copy_dir(src: &Path, dst: &Path) -> Result<(), Failure> {
    std::fs::create_dir_all(dst)
        .map_err(|e| Failure::assert("io", format!("create_dir_all {}: {e}", dst.display())))?;
    let rd = std::fs::read_dir(src)
        .map_err(|e| Failure::assert("io", format!("read_dir {}: {e}", src.display())))?;
    for entry in rd.flatten() {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let ft = entry
            .file_type()
            .map_err(|e| Failure::assert("io", format!("file_type {}: {e}", from.display())))?;
        if ft.is_dir() {
            copy_dir(&from, &to)?;
        } else {
            std::fs::copy(&from, &to)
                .map_err(|e| Failure::assert("io", format!("copy {}: {e}", from.display())))?;
        }
    }
    Ok(())
}

fn template_repo() -> Result<&'static Path, Failure> {
    static TEMPLATE: OnceLock<PathBuf> = OnceLock::new();
    if let Some(p) = TEMPLATE.get() {
        return Ok(p.as_path());
    }
    let dir = std::env::temp_dir().join(format!("loom-tear-template-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)
        .map_err(|e| Failure::assert("io", format!("create template dir: {e}")))?;
    run_git(&dir, &["init", "-q", "-b", "main"])?;
    run_git(&dir, &["config", "user.name", "Test"])?;
    run_git(&dir, &["config", "user.email", "test@example.invalid"])?;
    run_git(&dir, &["config", "commit.gpgsign", "false"])?;
    run_git(&dir, &["config", "maintenance.auto", "false"])?;
    run_git(&dir, &["config", "gc.auto", "0"])?;
    std::fs::write(dir.join("README.md"), "hello\n")
        .map_err(|e| Failure::assert("io", format!("write README.md: {e}")))?;
    run_git(&dir, &["add", "README.md"])?;
    run_git(&dir, &["commit", "-q", "-m", "init"])?;
    // A synthetic origin URL makes `pr::branch_pr` invoke `HubOptions.gh_bin` without network I/O.
    run_git(&dir, &["remote", "add", "origin", "https://github.com/test/demo.git"])?;
    let canon = std::fs::canonicalize(&dir).unwrap_or(dir);
    let _ = TEMPLATE.set(canon);
    Ok(TEMPLATE.get().expect("template initialized").as_path())
}

fn write_fake_gh(gh_dir: &Path) -> Result<PathBuf, Failure> {
    let active_dir = gh_dir.join("active_merges");
    std::fs::create_dir_all(&active_dir)
        .map_err(|e| Failure::assert("io", format!("create active_merges dir: {e}")))?;
    let bin = gh_dir.join("gh");
    let script = format!(
        r#"#!/bin/sh
D='{d}'
case "$1 $2" in
  "auth status")
    exit 0
    ;;
  "pr view")
    branch="$3"
    tid=$(printf '%s' "$branch" | sed -n 's|.*/\(t-[0-9][0-9]*\)-.*|\1|p')
    hold="$D/hold_merge_$tid"
    if [ -n "$tid" ] && [ -f "$hold" ]; then
      marker="$D/active_merges/$$"
      printf '%s\n' "$branch" > "$marker"
      trap 'rm -f "$marker"' EXIT
      i=0
      while [ -f "$hold" ] && [ "$i" -lt 300 ]; do
        sleep 0.01
        i=$((i + 1))
      done
    fi
    echo "no pull requests found for branch" >&2
    exit 1
    ;;
esac
echo "unexpected gh args: $*" >&2
exit 2
"#,
        d = gh_dir.display()
    );
    std::fs::write(&bin, script)
        .map_err(|e| Failure::assert("io", format!("write fake gh: {e}")))?;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| Failure::assert("io", format!("chmod fake gh: {e}")))?;
    Ok(bin)
}

fn write_prep_hook(prep_dir: &Path) -> Result<PathBuf, Failure> {
    let active_dir = prep_dir.join("active_preps");
    std::fs::create_dir_all(&active_dir)
        .map_err(|e| Failure::assert("io", format!("create active_preps dir: {e}")))?;
    let bin = prep_dir.join("setup.sh");
    let script = format!(
        r#"#!/bin/sh
D='{d}'
base=$(basename "$PWD")
tid=$(printf '%s' "$base" | sed -n 's/^\(t-[0-9][0-9]*\)-.*/\1/p')
marker="$D/active_preps/$$"
printf '%s\n' "${{tid:-$base}}" > "$marker"
trap 'rm -f "$marker"' EXIT
case "$base" in
  *-fail-prep-*)
    flag="$D/failed_$base"
    if [ ! -f "$flag" ]; then
      touch "$flag"
      echo "injected worktree prep failure for $base" >&2
      exit 1
    fi
    ;;
esac
exit 0
"#,
        d = prep_dir.display()
    );
    std::fs::write(&bin, script)
        .map_err(|e| Failure::assert("io", format!("write prep hook: {e}")))?;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| Failure::assert("io", format!("chmod prep hook: {e}")))?;
    Ok(bin)
}

fn scenario_rules() -> Value {
    json!({
        "rules": [
            {
                "when": { "role": "coordinator" },
                "envelope": { "say": "Noted." }
            },
            {
                "when": { "role": "thread", "contains": "job-commit-1" },
                "script": [
                    { "fs": { "write": "work-1.txt", "content": "one\n" } },
                    { "git_commit": "add work-1.txt" },
                    { "report": { "status": "done", "summary": "Committed work-1.txt" } }
                ]
            },
            {
                "when": { "role": "thread", "contains": "job-commit-2" },
                "script": [
                    { "fs": { "write": "work-2.txt", "content": "two\n" } },
                    { "git_commit": "add work-2.txt" },
                    { "report": { "status": "done", "summary": "Committed work-2.txt" } }
                ]
            },
            {
                "when": { "role": "thread", "contains": "job-commit-3" },
                "script": [
                    { "fs": { "write": "work-3.txt", "content": "three\n" } },
                    { "git_commit": "add work-3.txt" },
                    { "report": { "status": "done", "summary": "Committed work-3.txt" } }
                ]
            },
            {
                "when": { "role": "thread", "contains": "job-question" },
                "script": [
                    { "report": { "status": "needs_input", "summary": "Need input", "question": "Proceed?" } }
                ]
            },
            {
                "when": { "role": "thread", "contains": "job-slow" },
                "script": [
                    { "text": "working ", "repeat": 600, "delay_ms": 50 },
                    { "report": { "status": "done", "summary": "Slow done" } }
                ]
            },
            {
                "when": { "role": "thread", "contains": "followup-" },
                "script": [
                    { "report": { "status": "done", "summary": "Follow-up handled" } }
                ]
            },
            {
                "when": { "role": "thread" },
                "script": [
                    { "report": { "status": "done", "summary": "Done" } }
                ]
            }
        ]
    })
}

fn spawn_hub(
    home: &Path,
    scenario: &Path,
    log: &Path,
    gh_bin: &Path,
    clock: &Arc<ManualClock>,
) -> (HubHandle, Receiver<UiEvent>) {
    let env = [
        ("FAKEAGENT_SCENARIO", scenario.to_string_lossy().into_owned()),
        ("FAKEAGENT_LOG", log.to_string_lossy().into_owned()),
        ("GIT_CONFIG_GLOBAL", "/dev/null".to_owned()),
        ("GIT_CONFIG_NOSYSTEM", "1".to_owned()),
    ];
    let env_refs: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let pi: Arc<dyn loom_engine::Provider> =
        Arc::new(WithEnv::new(Arc::new(loom_engine::pi::Pi::at(fakeagent_bin())), &env_refs));

    let (sink, rx) = hub::channel_sink();
    let mut opts = HubOptions::new(home, sink);
    opts.providers = Some(vec![pi]);
    opts.tick = Duration::from_millis(10);
    // Exercise direct thread commands, not coordinator report batching.
    opts.report_debounce = Duration::from_secs(60);
    opts.mergeable_poll_delays = vec![Duration::from_millis(25)];
    opts.gh_bin = Some(gh_bin.to_path_buf());
    opts.clock = Some(clock.clone());
    (hub::spawn(opts), rx)
}

/// Extract `t-NNNN` from a Loom thread branch name (`loom/demo/t-0001-...`), or return the branch.
fn tid_from_branch(branch: &str) -> String {
    branch
        .rsplit('/')
        .next()
        .and_then(|seg| {
            let mut parts = seg.splitn(3, '-');
            let prefix = parts.next()?;
            let num = parts.next()?;
            if prefix == "t" && num.chars().all(|c| c.is_ascii_digit()) {
                Some(format!("t-{num}"))
            } else {
                None
            }
        })
        .unwrap_or_else(|| branch.to_owned())
}

/// Matches `LoomHubProtocol.tla::HoldsAnswerSlot` (lines 57-61) and `CrashAndRecover` (line 419,
/// which clears `awaitingAnswer' = [t \in Threads |-> FALSE]` on restart, mirroring Hub's in-memory
/// `ThreadRt.awaiting_answer`).
fn is_answer_slot(
    status: ProjectStatus,
    t: &ThreadMeta,
    recovered_waiting: &BTreeSet<String>,
) -> bool {
    status == ProjectStatus::Active
        && matches!(t.state, ThreadState::WaitingOnYou(Wait::Asked { .. }))
        && !recovered_waiting.contains(&t.id)
}

fn slot_count_of(
    status: ProjectStatus,
    threads: &[ThreadMeta],
    recovered_waiting: &BTreeSet<String>,
) -> usize {
    threads
        .iter()
        .filter(|t| {
            t.state.kind() == StateKind::Working || is_answer_slot(status, t, recovered_waiting)
        })
        .count()
}

fn read_marker_counts(dir: &Path, normalize_branch: bool) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for entry in rd.flatten() {
            if let Ok(text) = std::fs::read_to_string(entry.path()) {
                let raw = text.trim();
                if !raw.is_empty() {
                    let key = if normalize_branch {
                        tid_from_branch(raw)
                    } else {
                        raw.to_owned()
                    };
                    *counts.entry(key).or_insert(0) += 1;
                }
            }
        }
    }
    counts
}

impl HubApp {
    fn project_status(&self) -> ProjectStatus {
        self.store
            .load_project(SLUG)
            .map(|p| p.status)
            .unwrap_or(ProjectStatus::Active)
    }

    fn threads(&self) -> Vec<ThreadMeta> {
        self.store.list_threads(SLUG)
    }

    /// Active merge counts keyed by normalized thread id (`t-NNNN`), read directly from disk.
    fn active_merges(&self) -> BTreeMap<String, usize> {
        read_marker_counts(&self.gh_dir.join("active_merges"), true)
    }

    /// Active worktree preparation counts keyed by thread id (`t-NNNN`), read directly from disk.
    fn active_preps(&self) -> BTreeMap<String, usize> {
        read_marker_counts(&self.prep_dir.join("active_preps"), false)
    }

    fn audit_snapshot(
        &mut self,
        status: ProjectStatus,
        threads: &[ThreadMeta],
        activity_tids: &[String],
        activity_fresh: bool,
    ) {
        let active_merges = self.active_merges();
        let active_preps = self.active_preps();

        for (tid, count) in &active_preps {
            if *count > 1 && self.concurrent_prep_violation.is_none() {
                self.concurrent_prep_violation = Some(format!(
                    "thread {tid} has {count} concurrent worktree preparations in flight"
                ));
            }
        }

        let total_in_flight_merges: usize = self.in_flight_merges.values().sum();
        if total_in_flight_merges > 1 && self.concurrent_repo_merge_violation.is_none() {
            self.concurrent_repo_merge_violation = Some(format!(
                "repo has {total_in_flight_merges} concurrent merge jobs in flight ({:?})",
                self.in_flight_merges
            ));
        }
        let total_active_merges: usize = active_merges.values().sum();
        if total_active_merges > 1 && self.concurrent_repo_merge_violation.is_none() {
            self.concurrent_repo_merge_violation = Some(format!(
                "repo has {total_active_merges} concurrent active merges in flight ({active_merges:?})"
            ));
        }
        for (tid, count) in &self.in_flight_merges {
            if *count > 1 && self.concurrent_merge_violation.is_none() {
                self.concurrent_merge_violation = Some(format!(
                    "thread {tid} has {count} concurrent merge jobs in flight (active_gh={})",
                    active_merges.get(tid).copied().unwrap_or(0)
                ));
            }
        }
        for (tid, count) in &active_merges {
            if *count > 1 && self.concurrent_merge_violation.is_none() {
                self.concurrent_merge_violation = Some(format!(
                    "thread {tid} has {count} concurrent merge jobs in flight"
                ));
            }
            if !self.merge_start_turns.contains_key(tid)
                && let Some(t) = threads.iter().find(|t| &t.id == tid)
            {
                self.merge_start_turns.insert(tid.clone(), t.turns);
            }
        }
        self.merge_start_turns.retain(|tid, _| {
            active_merges.contains_key(tid)
                || self.in_flight_merges.get(tid).copied().unwrap_or(0) > 0
        });

        for t in threads {
            let merge_active = active_merges.contains_key(&t.id)
                || self.in_flight_merges.get(&t.id).copied().unwrap_or(0) > 0;
            if merge_active {
                let turned = self
                    .merge_start_turns
                    .get(&t.id)
                    .is_some_and(|&start_turns| t.turns > start_turns);
                let in_activity = activity_tids.iter().any(|id| id == &t.id);
                let in_prep = active_preps.contains_key(&t.id);
                if (t.state.kind() == StateKind::Working || in_activity || turned || in_prep)
                    && self.work_during_merge_violation.is_none()
                {
                    self.work_during_merge_violation = Some(format!(
                        "thread {} ran worker/prep work while merge was in flight (state={:?}, in_activity={}, in_prep={}, turns={})",
                        t.id,
                        t.state.kind(),
                        in_activity,
                        in_prep,
                        t.turns
                    ));
                }
            }
        }

        if status == ProjectStatus::Paused && self.paused_worker_violation.is_none() {
            let working: Vec<String> = threads
                .iter()
                .filter(|t| t.state.kind() == StateKind::Working)
                .map(|t| t.id.clone())
                .collect();
            if !working.is_empty() || (activity_fresh && !activity_tids.is_empty()) {
                self.paused_worker_violation = Some(format!(
                    "project is Paused while workers are active (working={working:?}, activity={activity_tids:?})"
                ));
            }
        }

        // Clear `recovered_waiting_tids` once a thread leaves `WaitingOnYou`.
        self.recovered_waiting_tids.retain(|tid| {
            threads
                .iter()
                .any(|t| &t.id == tid && t.state.kind() == StateKind::WaitingOnYou)
        });

        let slots = slot_count_of(status, threads, &self.recovered_waiting_tids)
            .max(activity_tids.len());
        if slots > self.max_slots_seen {
            self.max_slots_seen = slots;
        }
        if (slots > PROJECT_CAP || slots > HARD_MAX_PARALLEL) && self.slot_ceiling_violation.is_none() {
            let holders: Vec<String> = threads
                .iter()
                .filter(|t| {
                    t.state.kind() == StateKind::Working
                        || is_answer_slot(status, t, &self.recovered_waiting_tids)
                })
                .map(|t| format!("{}({})", t.id, state_label(t.state.kind())))
                .collect();
            self.slot_ceiling_violation = Some(format!(
                "slots taken ({slots}) exceeded cap ({PROJECT_CAP}); holders={holders:?}, activity={activity_tids:?}"
            ));
        }
    }

    fn drain_and_audit(&mut self) -> Vec<UiEvent> {
        let mut drained = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            match &ev {
                UiEvent::Activity { slug, items } if slug == SLUG => {
                    self.last_activity_tids = items.iter().map(|i| i.tid.clone()).collect();
                    let status = self.project_status();
                    let threads = self.threads();
                    let activity = self.last_activity_tids.clone();
                    self.audit_snapshot(status, &threads, &activity, true);
                }
                UiEvent::Threads { slug, threads } if slug == SLUG => {
                    let status = self.project_status();
                    let activity = self.last_activity_tids.clone();
                    self.audit_snapshot(status, threads, &activity, false);
                }
                UiEvent::Review { slug, tid, .. } if slug == SLUG => {
                    if let Some(count) = self.in_flight_merges.get_mut(tid) {
                        *count = count.saturating_sub(1);
                        if *count == 0 {
                            self.in_flight_merges.remove(tid);
                        }
                    }
                }
                _ => {}
            }
            drained.push(ev);
        }
        let status = self.project_status();
        let threads = self.threads();
        let activity = self.last_activity_tids.clone();
        self.audit_snapshot(status, &threads, &activity, false);
        drained
    }

    /// FIFO barrier on the hub thread: `Command::Refresh` always emits `UiEvent::Providers`.
    fn sync_barrier(&mut self, what: &str) -> Result<(), Failure> {
        let _ = self.drain_and_audit();
        self.hub.send(Command::Refresh);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let drained = self.drain_and_audit();
            if drained.iter().any(|ev| matches!(ev, UiEvent::Providers(_))) {
                return Ok(());
            }
            if Instant::now() > deadline {
                return Err(Failure::assert(
                    "hub-barrier-timeout",
                    format!("timed out waiting for hub barrier after {what}"),
                ));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn wait_until(&mut self, what: &str, secs: f64, pred: impl Fn(&HubApp) -> bool) -> Result<(), Failure> {
        let deadline = Instant::now() + Duration::from_secs_f64(secs);
        loop {
            let _ = self.drain_and_audit();
            if pred(self) {
                return Ok(());
            }
            if Instant::now() > deadline {
                return Err(Failure::assert(
                    "hub-wait-timeout",
                    format!("timed out waiting for {what}"),
                ));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Wait for any fast running worker turn or auto-started queued thread to reach a settled state.
    /// Does NOT wait on held merges or intentionally running `Slow` threads (those are released
    /// explicitly by `Tick`, `StopThread`, `Pause`, `CrashAndRecover`, or `close`).
    fn settle_workers(&mut self, what: &str) -> Result<(), Failure> {
        self.wait_until(what, 15.0, |app| {
            let status = app.project_status();
            let threads = app.threads();
            let any_fast_working = threads
                .iter()
                .any(|t| t.state.kind() == StateKind::Working && !app.slow_tids.contains(&t.id));
            if any_fast_working
                || (app.concurrent_prep_violation.is_none() && !app.active_preps().is_empty())
            {
                return false;
            }
            if status == ProjectStatus::Active {
                let slots = slot_count_of(status, &threads, &app.recovered_waiting_tids);
                let any_startable_queued = slots < app.actual_cap
                    && threads.iter().any(|t| {
                        t.state.kind() == StateKind::Queued
                            && app.store.transcript(SLUG, &t.id).iter().any(|item| {
                                matches!(
                                    item.body,
                                    Item::User {
                                        status: Delivery::Pending | Delivery::Sending,
                                        ..
                                    }
                                ) || (t.turns == 0
                                    && matches!(
                                        item.body,
                                        Item::User { status: Delivery::Sent, .. }
                                    ))
                            })
                    });
                if any_startable_queued {
                    return false;
                }
            }
            true
        })?;
        self.sync_barrier(what)
    }

    fn release_all_merge_holds(&self) {
        if let Ok(rd) = std::fs::read_dir(&self.gh_dir) {
            for entry in rd.flatten() {
                if entry.file_name().to_string_lossy().starts_with("hold_merge_") {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
    }

    /// Shut down Hub cleanly, optionally inject a mid-send `Delivery::Sending` crash state on
    /// `mid_send_tid` (when it is in `ReadyForReview`/`Stopped`/`Idle`/`WaitingOnYou`), and
    /// respawn Hub over the exact same `home` so `apply_recovery` runs.
    fn restart_hub(&mut self, mid_send_tid: Option<&str>) -> Result<(), Failure> {
        self.release_all_merge_holds();
        self.hub.shutdown();
        let deadline = Instant::now() + Duration::from_secs(2);
        while (!self.active_merges().is_empty() || !self.active_preps().is_empty())
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }

        self.in_flight_merges.clear();
        self.merge_start_turns.clear();
        self.last_activity_tids.clear();

        // Keep `slow_tids` only for threads that were still Queued (never started their slow turn).
        let queued_unstarted: BTreeSet<String> = self
            .threads()
            .into_iter()
            .filter(|t| t.state.kind() == StateKind::Queued && t.turns == 0)
            .map(|t| t.id)
            .collect();
        self.slow_tids.retain(|tid| queued_unstarted.contains(tid));

        if let Some(tid) = mid_send_tid
            && let Ok(meta) = self.store.load_thread(SLUG, tid)
            && matches!(
                meta.state.kind(),
                StateKind::ReadyForReview
                    | StateKind::Stopped
                    | StateKind::Idle
                    | StateKind::WaitingOnYou
            )
        {
            // Simulate a crash inside `Hub::flush_outbox` right after `set_delivery(..., Sending)`
            // and before `TurnStarted` updates `thread.json` to `Working`.
            let next_n = self
                .store
                .transcript(SLUG, tid)
                .iter()
                .map(|i| i.n)
                .max()
                .unwrap_or(0)
                + 1;
            let stuck = TranscriptItem {
                n: next_n,
                ts: self.clock.now_unix(),
                body: Item::User {
                    text: format!("mid-send-crash-step-{}", self.step_seq),
                    status: Delivery::Sending,
                    steer: None,
                },
            };
            store::append_jsonl(&self.store.transcript_path(SLUG, tid), &stuck)
                .map_err(|e| Failure::assert("io", format!("append mid-send item: {e}")))?;
        }

        let (hub, rx) = spawn_hub(&self.home, &self.scenario, &self.log, &self.gh_bin, &self.clock);
        self.hub = hub;
        self.rx = rx;
        // `ThreadRt.awaiting_answer` is in-memory only and cleared on restart.
        for t in self.threads() {
            if t.state.kind() == StateKind::WaitingOnYou {
                self.recovered_waiting_tids.insert(t.id);
            }
        }
        self.sync_barrier("CrashAndRecover")?;
        self.settle_workers("CrashAndRecover settle")
    }

    fn snapshot(&self) -> HubSnap {
        let status = self.project_status();
        let threads = self.threads();
        let thread_snaps = threads
            .iter()
            .map(|t| {
                let items = self.store.transcript(SLUG, &t.id);
                let mut pending = 0;
                let mut sending = 0;
                let mut queued = 0;
                let mut sent = 0;
                for item in &items {
                    if let Item::User { status, .. } = &item.body {
                        match status {
                            Delivery::Pending => pending += 1,
                            Delivery::Sending => sending += 1,
                            Delivery::Queued => queued += 1,
                            Delivery::Sent => sent += 1,
                            Delivery::Removed | Delivery::Failed | Delivery::Uncertain => {}
                        }
                    }
                }
                ThreadSnap {
                    id: t.id.clone(),
                    state: state_label(t.state.kind()).to_owned(),
                    landed: t.git.landed,
                    turns: t.turns,
                    ahead: t.git.ahead,
                    pending_msgs: pending,
                    sending_msgs: sending,
                    queued_msgs: queued,
                    sent_msgs: sent,
                }
            })
            .collect();
        HubSnap {
            project_status: project_status_label(status).to_owned(),
            threads: thread_snaps,
            active_merges: self.active_merges(),
            active_preps: self.active_preps(),
            slot_count: slot_count_of(status, &threads, &self.recovered_waiting_tids),
            max_slots_seen: self.max_slots_seen,
            work_during_merge: self.work_during_merge_violation.clone(),
            concurrent_merge: self.concurrent_merge_violation.clone(),
            concurrent_repo_merge: self.concurrent_repo_merge_violation.clone(),
            concurrent_prep: self.concurrent_prep_violation.clone(),
            paused_worker: self.paused_worker_violation.clone(),
        }
    }

    fn reply_for(&self, target_tid: Option<&str>) -> HubReply {
        let threads = self.threads();
        let target_state = target_tid.and_then(|tid| {
            threads
                .iter()
                .find(|t| t.id == tid)
                .map(|t| state_label(t.state.kind()).to_owned())
        });
        HubReply {
            ok: true,
            project_status: project_status_label(self.project_status()).to_owned(),
            thread_count: threads.len(),
            target_state,
        }
    }
}

struct HubHost;

impl Host for HubHost {
    type App = HubApp;
    type Action = HubAction;
    type Reply = HubReply;
    type Snap = HubSnap;

    fn open(&self, ctx: &HostCtx) -> Result<HubApp, Failure> {
        static TRIAL_SEQ: AtomicU32 = AtomicU32::new(0);
        let seq = TRIAL_SEQ.fetch_add(1, Ordering::SeqCst);
        let base = if ctx.data_dir.is_empty() {
            std::env::temp_dir().join(format!("loom-tear-host-{}", std::process::id()))
        } else {
            PathBuf::from(&ctx.data_dir)
        };
        let p = base.join(format!("trial-{seq}"));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p)
            .map_err(|e| Failure::assert("io", format!("create trial dir: {e}")))?;
        let root = std::fs::canonicalize(&p).unwrap_or(p);
        let owns_root = true;

        let home = root.join("home");
        let repo = root.join("demo");
        let log = root.join("fakelog");
        let scenario = root.join("scenario.json");
        let gh_dir = root.join("gh");
        let prep_dir = root.join("prep");

        copy_dir(template_repo()?, &repo)?;
        std::fs::create_dir_all(&log)
            .map_err(|e| Failure::assert("io", format!("create fakelog: {e}")))?;
        std::fs::write(
            &scenario,
            serde_json::to_string_pretty(&scenario_rules())
                .map_err(|e| Failure::assert("json", format!("serialize scenario: {e}")))?,
        )
        .map_err(|e| Failure::assert("io", format!("write scenario: {e}")))?;
        let gh_bin = write_fake_gh(&gh_dir)?;
        let prep_hook = write_prep_hook(&prep_dir)?;

        let actual_cap = if ctx.bug.as_deref() == Some("slot-ceiling") {
            PROJECT_CAP + 1
        } else {
            PROJECT_CAP
        };

        let store = Store::new(&home);
        let mut cfg = Config {
            worktree_root: Some(root.join("worktrees").to_string_lossy().into_owned()),
            keep_awake: false,
            coordinator_timeout_secs: 20,
            default_max_parallel: actual_cap,
            default_pull_requests: true,
            default_advisor_review: AdvisorReview::Off,
            ..Config::default()
        };
        cfg.default_coordinator.model = "haiku".into();
        cfg.default_threads.model = "haiku".into();
        store
            .save_config(&cfg)
            .map_err(|e| Failure::assert("store", format!("save config: {e}")))?;

        let clock = Arc::new(ManualClock::new(T0));
        let (hub, rx) = spawn_hub(&home, &scenario, &log, &gh_bin, &clock);

        let mut app = HubApp {
            root,
            home,
            scenario,
            log,
            gh_dir,
            gh_bin,
            prep_dir,
            store,
            hub,
            rx,
            clock,
            actual_cap,
            bug: ctx.bug.clone(),
            next_commit_file: 1,
            next_fail_prep: 1,
            step_seq: 0,
            max_slots_seen: 0,
            slot_ceiling_violation: None,
            work_during_merge_violation: None,
            concurrent_merge_violation: None,
            concurrent_repo_merge_violation: None,
            concurrent_prep_violation: None,
            paused_worker_violation: None,
            merge_start_turns: BTreeMap::new(),
            in_flight_merges: BTreeMap::new(),
            last_activity_tids: Vec::new(),
            slow_tids: BTreeSet::new(),
            recovered_waiting_tids: BTreeSet::new(),
            owns_root,
        };

        app.hub.send(Command::CreateProject {
            name: "Demo".into(),
            goal: "Tear hub protocol Pass 2".into(),
            repos: vec![repo],
            files: vec![],
            explore: false,
        });
        app.wait_until("project created", 10.0, |a| a.store.load_project(SLUG).is_ok())?;
        app.sync_barrier("project init")?;

        // Wire the worktree `setup_cmd` hook so every `prepare()` records active_preps and
        // `StartThreadFailPrep` threads fail deterministically on their first preparation.
        let mut proj = app
            .store
            .load_project(SLUG)
            .map_err(|e| Failure::assert("store", format!("load project: {e}")))?;
        for r in &mut proj.repos {
            r.setup_cmd = prep_hook.to_string_lossy().into_owned();
        }
        app.hub.send(Command::UpdateProject {
            slug: SLUG.into(),
            edit: ProjectEdit::Repos(proj.repos),
        });
        app.sync_barrier("project setup_cmd")?;
        Ok(app)
    }

    fn act(&self, app: &mut HubApp, action: HubAction, _ctx: &HostCtx) -> Result<HubReply, Failure> {
        app.step_seq += 1;
        let mut target_tid: Option<String> = None;

        match action {
            HubAction::StartThread { kind } => {
                let threads_before = app.threads();
                let count_before = threads_before.len();
                let status_before = app.project_status();
                let slots_before = slot_count_of(status_before, &threads_before, &app.recovered_waiting_tids);
                let (title, prompt) = match kind {
                    StartKind::Commit => {
                        let n = app.next_commit_file.min(MAX_THREADS);
                        app.next_commit_file += 1;
                        (format!("Work {n}"), format!("job-commit-{n}"))
                    }
                    StartKind::Question => ("Ask user".to_owned(), "job-question".to_owned()),
                    StartKind::Slow => ("Slow job".to_owned(), "job-slow".to_owned()),
                };
                app.hub.send(Command::StartThread {
                    slug: SLUG.into(),
                    title,
                    prompt,
                    repo: Some("demo".into()),
                });
                app.sync_barrier("StartThread")?;
                let threads_after = app.threads();
                if threads_after.len() > count_before {
                    let tid = threads_after.last().map(|t| t.id.clone()).unwrap();
                    if kind == StartKind::Slow {
                        app.slow_tids.insert(tid.clone());
                    }
                    // Optional planted bug to prove `NoConcurrentPrep` catches and shrinks.
                    if app.bug.as_deref() == Some("concurrent-prep") {
                        let active = app.prep_dir.join("active_preps");
                        let _ = std::fs::write(active.join("planted-1"), format!("{tid}\n"));
                        let _ = std::fs::write(active.join("planted-2"), format!("{tid}\n"));
                        let _ = app.drain_and_audit();
                    }
                    if status_before == ProjectStatus::Active && slots_before < app.actual_cap {
                        if kind == StartKind::Slow {
                            app.wait_until("StartThread Slow entered Working", 15.0, |a| {
                                a.store.load_thread(SLUG, &tid).is_ok_and(|m| {
                                    (m.state.kind() == StateKind::Working && m.started)
                                        || matches!(
                                            m.state.kind(),
                                            StateKind::Failed | StateKind::Stopped
                                        )
                                })
                            })?;
                        } else {
                            app.wait_until("StartThread first turn completed", 15.0, |a| {
                                a.store.load_thread(SLUG, &tid).is_ok_and(|m| {
                                    m.turns >= 1
                                        && matches!(
                                            m.state.kind(),
                                            StateKind::ReadyForReview
                                                | StateKind::WaitingOnYou
                                                | StateKind::Idle
                                                | StateKind::Failed
                                                | StateKind::Stopped
                                        )
                                })
                            })?;
                        }
                    }
                    target_tid = Some(tid);
                }
                app.settle_workers("StartThread settle")?;
            }
            HubAction::StartThreadFailPrep => {
                let threads_before = app.threads();
                let count_before = threads_before.len();
                let status_before = app.project_status();
                let slots_before = slot_count_of(status_before, &threads_before, &app.recovered_waiting_tids);
                let n = app.next_fail_prep;
                app.next_fail_prep += 1;
                app.hub.send(Command::StartThread {
                    slug: SLUG.into(),
                    title: format!("Fail prep {n}"),
                    prompt: format!("job-fail-prep-{n}"),
                    repo: Some("demo".into()),
                });
                app.sync_barrier("StartThreadFailPrep")?;
                let threads_after = app.threads();
                if threads_after.len() > count_before {
                    let tid = threads_after.last().map(|t| t.id.clone()).unwrap();
                    if status_before == ProjectStatus::Active && slots_before < app.actual_cap {
                        app.wait_until("StartThreadFailPrep failed", 15.0, |a| {
                            a.store.load_thread(SLUG, &tid).is_ok_and(|m| {
                                matches!(
                                    m.state.kind(),
                                    StateKind::Failed
                                        | StateKind::ReadyForReview
                                        | StateKind::Stopped
                                )
                            })
                        })?;
                    }
                    target_tid = Some(tid);
                }
                app.settle_workers("StartThreadFailPrep settle")?;
            }
            HubAction::Send { thread } => {
                let threads = app.threads();
                if let Some(t) = threads.get(thread) {
                    let tid = t.id.clone();
                    let turns_before = t.turns;
                    let status_before = app.project_status();
                    let is_slow_running =
                        t.state.kind() == StateKind::Working && app.slow_tids.contains(&tid);
                    let slots_other = threads
                        .iter()
                        .filter(|other| {
                            other.id != tid
                                && (other.state.kind() == StateKind::Working
                                    || is_answer_slot(status_before, other, &app.recovered_waiting_tids))
                        })
                        .count();
                    let has_slot =
                        status_before == ProjectStatus::Active && slots_other < app.actual_cap;
                    if status_before == ProjectStatus::Active
                        && t.state.kind() != StateKind::Queued
                        && !is_slow_running
                    {
                        app.slow_tids.remove(&tid);
                    }
                    let text = format!("followup-step-{}", app.step_seq);
                    app.hub.send(Command::Send {
                        slug: SLUG.into(),
                        target: Target::Thread(tid.clone()),
                        text,
                        mode: SendMode::Now,
                    });
                    app.sync_barrier("Send")?;

                    // Optional planted bug to prove `NoUnreconciledSending` catches and shrinks.
                    if app.bug.as_deref() == Some("unreconciled-sending")
                        && status_before == ProjectStatus::Active
                    {
                        let stuck = TranscriptItem {
                            n: 9_000 + app.step_seq as u64,
                            ts: app.clock.now_unix(),
                            body: Item::User {
                                text: "planted-unreconciled".into(),
                                status: Delivery::Sending,
                                steer: None,
                            },
                        };
                        let _ = store::append_jsonl(&app.store.transcript_path(SLUG, &tid), &stuck);
                    }

                    // Optional planted bug to prove `NoPausedWorker` catches and shrinks.
                    if app.bug.as_deref() == Some("paused-worker")
                        && status_before == ProjectStatus::Paused
                        && let Ok(mut meta) = app.store.load_thread(SLUG, &tid)
                    {
                        meta.state = ThreadState::Working;
                        let _ = app.store.save_thread(SLUG, &meta);
                        let _ = app.drain_and_audit();
                    }

                    if has_slot && !is_slow_running {
                        app.wait_until("Send turn completed", 15.0, |a| {
                            a.store.load_thread(SLUG, &tid).is_ok_and(|m| {
                                (m.turns > turns_before && m.state.kind() != StateKind::Working)
                                    || matches!(
                                        m.state.kind(),
                                        StateKind::Queued
                                            | StateKind::Landing
                                            | StateKind::Failed
                                            | StateKind::Stopped
                                    )
                            })
                        })?;
                    }
                    if app.paused_worker_violation.is_none() {
                        app.settle_workers("Send settle")?;
                    }
                    target_tid = Some(tid);
                }
            }
            HubAction::StopThread { thread } => {
                let threads = app.threads();
                if let Some(t) = threads.get(thread) {
                    let tid = t.id.clone();
                    let state_before = t.state.kind();
                    app.hub.send(Command::StopThread {
                        slug: SLUG.into(),
                        tid: tid.clone(),
                    });
                    app.sync_barrier("StopThread")?;
                    if state_before == StateKind::Working {
                        app.wait_until("StopThread ended Working", 10.0, |a| {
                            a.store
                                .load_thread(SLUG, &tid)
                                .is_ok_and(|m| m.state.kind() != StateKind::Working)
                        })?;
                        app.slow_tids.remove(&tid);
                    }
                    app.settle_workers("StopThread settle")?;
                    target_tid = Some(tid);
                }
            }
            HubAction::ResumeThread { thread } => {
                let threads = app.threads();
                if let Some(t) = threads.get(thread) {
                    let tid = t.id.clone();
                    let state_before = t.state.kind();
                    let turns_before = t.turns;
                    let status_before = app.project_status();
                    let slots_other = threads
                        .iter()
                        .filter(|other| {
                            other.id != tid
                                && (other.state.kind() == StateKind::Working
                                    || is_answer_slot(status_before, other, &app.recovered_waiting_tids))
                        })
                        .count();
                    let has_slot =
                        status_before == ProjectStatus::Active && slots_other < app.actual_cap;
                    if matches!(state_before, StateKind::Stopped | StateKind::Failed) {
                        app.slow_tids.remove(&tid);
                    }
                    app.hub.send(Command::ResumeThread {
                        slug: SLUG.into(),
                        tid: tid.clone(),
                    });
                    app.sync_barrier("ResumeThread")?;
                    if matches!(state_before, StateKind::Stopped | StateKind::Failed) && has_slot {
                        app.wait_until("ResumeThread turn completed", 15.0, |a| {
                            a.store.load_thread(SLUG, &tid).is_ok_and(|m| {
                                (m.turns > turns_before && m.state.kind() != StateKind::Working)
                                    || matches!(
                                        m.state.kind(),
                                        StateKind::Queued | StateKind::Failed | StateKind::Stopped
                                    )
                            })
                        })?;
                    }
                    app.settle_workers("ResumeThread settle")?;
                    target_tid = Some(tid);
                }
            }
            HubAction::Pause => {
                app.hub.send(Command::Pause { slug: SLUG.into() });
                app.sync_barrier("Pause")?;
                app.wait_until("project paused", 10.0, |a| {
                    a.project_status() == ProjectStatus::Paused
                        && a.threads().iter().all(|t| t.state.kind() != StateKind::Working)
                })?;
                let queued_unstarted: BTreeSet<String> = app
                    .threads()
                    .into_iter()
                    .filter(|t| t.state.kind() == StateKind::Queued && t.turns == 0)
                    .map(|t| t.id)
                    .collect();
                app.slow_tids.retain(|tid| queued_unstarted.contains(tid));
                app.sync_barrier("Pause settled")?;
            }
            HubAction::Resume => {
                app.hub.send(Command::Resume { slug: SLUG.into() });
                app.sync_barrier("Resume")?;
                app.settle_workers("Resume settle")?;
            }
            HubAction::Merge { thread } => {
                let threads = app.threads();
                if let Some(t) = threads.get(thread) {
                    let tid = t.id.clone();
                    let merges_before = app.active_merges().get(&tid).copied().unwrap_or(0);
                    let state_before = t.state.kind();
                    let had_in_flight = app.in_flight_merges.get(&tid).copied().unwrap_or(0) > 0;
                    // Hold this thread's `fake_gh pr view` in flight until `Tick` (or `close`).
                    let hold_path = app.gh_dir.join(format!("hold_merge_{tid}"));
                    std::fs::write(&hold_path, b"hold")
                        .map_err(|e| Failure::assert("io", format!("write hold_merge: {e}")))?;

                    app.hub.send(Command::Merge {
                        slug: SLUG.into(),
                        tid: tid.clone(),
                        target: MergeTarget::LocalOnly,
                    });
                    app.sync_barrier("Merge")?;

                    let entered_landing = app
                        .store
                        .load_thread(SLUG, &tid)
                        .is_ok_and(|m| m.state.kind() == StateKind::Landing);
                    if entered_landing && state_before != StateKind::Landing {
                        *app.in_flight_merges.entry(tid.clone()).or_insert(0) += 1;
                        app.wait_until("fake_gh entered active_merges", 5.0, |a| {
                            a.active_merges().get(&tid).copied().unwrap_or(0) > merges_before
                                || a.in_flight_merges.get(&tid).copied().unwrap_or(0) == 0
                        })?;
                    } else if !had_in_flight {
                        let _ = std::fs::remove_file(&hold_path);
                    }
                    let _ = app.drain_and_audit();
                    target_tid = Some(tid);
                }
            }
            HubAction::CrashAndRecover => {
                app.restart_hub(None)?;
            }
            HubAction::CrashMidSend { thread } => {
                let tid = app.threads().get(thread).map(|t| t.id.clone());
                app.restart_hub(tid.as_deref())?;
                target_tid = tid;
            }
            HubAction::Tick => {
                app.clock.advance_secs(35);
                app.hub.tick();
                // Release held merges one thread at a time in sorted `tid` order so two
                // different threads don't race on `.git/index.lock` nondeterministically.
                let tids: Vec<String> = app.in_flight_merges.keys().cloned().collect();
                for tid in tids {
                    let _ = std::fs::remove_file(app.gh_dir.join(format!("hold_merge_{tid}")));
                    app.wait_until("in-flight merge finished", 15.0, |a| {
                        a.in_flight_merges.get(&tid).copied().unwrap_or(0) == 0
                            && a.active_merges().get(&tid).copied().unwrap_or(0) == 0
                    })?;
                }
                app.release_all_merge_holds();
                app.wait_until("in-flight merges and fast workers finished", 15.0, |a| {
                    a.active_merges().is_empty()
                        && a.threads().iter().all(|t| {
                            t.state.kind() != StateKind::Landing
                                && (t.state.kind() != StateKind::Working
                                    || a.slow_tids.contains(&t.id))
                        })
                })?;
                app.settle_workers("Tick settle")?;
            }
        }

        Ok(app.reply_for(target_tid.as_deref()))
    }

    /// Concurrent round hook (`concurrency: Some(2)`): when a round contains multiple command
    /// actions that do not restart Hub or flush held merges, enqueue them back-to-back into Hub's
    /// FIFO `mpsc` channel before settling so Hub processes the concurrent burst in one pass while
    /// remaining deterministic under `--replay --twice`.
    fn round(
        &self,
        app: &mut HubApp,
        actions: Vec<HubAction>,
        ctx: &HostCtx,
    ) -> Result<Vec<HubReply>, Failure> {
        if actions.len() <= 1
            || actions.iter().any(|a| {
                matches!(
                    a,
                    HubAction::CrashAndRecover
                        | HubAction::CrashMidSend { .. }
                        | HubAction::Tick
                        | HubAction::StartThreadFailPrep
                )
            })
        {
            return actions
                .into_iter()
                .map(|action| self.act(app, action, ctx))
                .collect();
        }

        let threads_snapshot = app.threads();
        let mut targets: Vec<Option<String>> = Vec::with_capacity(actions.len());
        let mut started_slow = false;
        let mut paused = false;

        for action in actions {
            app.step_seq += 1;
            match action {
                HubAction::StartThread { kind } => {
                    let (title, prompt) = match kind {
                        StartKind::Commit => {
                            let n = app.next_commit_file.min(MAX_THREADS);
                            app.next_commit_file += 1;
                            (format!("Work {n}"), format!("job-commit-{n}"))
                        }
                        StartKind::Question => ("Ask user".to_owned(), "job-question".to_owned()),
                        StartKind::Slow => {
                            started_slow = true;
                            ("Slow job".to_owned(), "job-slow".to_owned())
                        }
                    };
                    app.hub.send(Command::StartThread {
                        slug: SLUG.into(),
                        title,
                        prompt,
                        repo: Some("demo".into()),
                    });
                    targets.push(None);
                }
                HubAction::Send { thread } => {
                    if let Some(t) = threads_snapshot.get(thread) {
                        let tid = t.id.clone();
                        if app.project_status() == ProjectStatus::Active
                            && t.state.kind() != StateKind::Queued
                            && !(t.state.kind() == StateKind::Working && app.slow_tids.contains(&tid))
                        {
                            app.slow_tids.remove(&tid);
                        }
                        let text = format!("followup-step-{}", app.step_seq);
                        app.hub.send(Command::Send {
                            slug: SLUG.into(),
                            target: Target::Thread(tid.clone()),
                            text,
                            mode: SendMode::Now,
                        });
                        targets.push(Some(tid));
                    } else {
                        targets.push(None);
                    }
                }
                HubAction::StopThread { thread } => {
                    if let Some(t) = threads_snapshot.get(thread) {
                        let tid = t.id.clone();
                        app.slow_tids.remove(&tid);
                        app.hub.send(Command::StopThread {
                            slug: SLUG.into(),
                            tid: tid.clone(),
                        });
                        targets.push(Some(tid));
                    } else {
                        targets.push(None);
                    }
                }
                HubAction::ResumeThread { thread } => {
                    if let Some(t) = threads_snapshot.get(thread) {
                        let tid = t.id.clone();
                        app.slow_tids.remove(&tid);
                        app.hub.send(Command::ResumeThread {
                            slug: SLUG.into(),
                            tid: tid.clone(),
                        });
                        targets.push(Some(tid));
                    } else {
                        targets.push(None);
                    }
                }
                HubAction::Pause => {
                    paused = true;
                    app.hub.send(Command::Pause { slug: SLUG.into() });
                    targets.push(None);
                }
                HubAction::Resume => {
                    app.hub.send(Command::Resume { slug: SLUG.into() });
                    targets.push(None);
                }
                HubAction::Merge { thread } => {
                    if let Some(t) = threads_snapshot.get(thread) {
                        let tid = t.id.clone();
                        let hold_path = app.gh_dir.join(format!("hold_merge_{tid}"));
                        std::fs::write(&hold_path, b"hold")
                            .map_err(|e| Failure::assert("io", format!("write hold_merge: {e}")))?;
                        app.hub.send(Command::Merge {
                            slug: SLUG.into(),
                            tid: tid.clone(),
                            target: MergeTarget::LocalOnly,
                        });
                        targets.push(Some(tid));
                    } else {
                        targets.push(None);
                    }
                }
                HubAction::StartThreadFailPrep
                | HubAction::CrashAndRecover
                | HubAction::CrashMidSend { .. }
                | HubAction::Tick => unreachable!("handled by sequential fallback above"),
            }
        }

        app.sync_barrier("round burst")?;

        if started_slow {
            for t in app.threads() {
                if t.title == "Slow job" && t.turns == 0 {
                    app.slow_tids.insert(t.id);
                }
            }
        }
        // Track any merges that entered Landing during the burst; release stray holds otherwise.
        for t in app.threads() {
            let hold_path = app.gh_dir.join(format!("hold_merge_{}", t.id));
            if t.state.kind() == StateKind::Landing {
                let entry = app.in_flight_merges.entry(t.id.clone()).or_insert(0);
                if *entry == 0 {
                    *entry = 1;
                }
            } else if app.in_flight_merges.get(&t.id).copied().unwrap_or(0) == 0 {
                let _ = std::fs::remove_file(&hold_path);
            }
        }
        if paused {
            app.wait_until("round paused", 10.0, |a| {
                a.project_status() == ProjectStatus::Paused
                    && a.threads().iter().all(|t| t.state.kind() != StateKind::Working)
            })?;
            let queued_unstarted: BTreeSet<String> = app
                .threads()
                .into_iter()
                .filter(|t| t.state.kind() == StateKind::Queued && t.turns == 0)
                .map(|t| t.id)
                .collect();
            app.slow_tids.retain(|tid| queued_unstarted.contains(tid));
        }

        app.settle_workers("round settle")?;
        Ok(targets
            .iter()
            .map(|tid| app.reply_for(tid.as_deref()))
            .collect())
    }

    fn observe(&self, app: &HubApp, _ctx: &HostCtx) -> Option<HubSnap> {
        Some(app.snapshot())
    }

    fn close(&self, app: HubApp, _ctx: &HostCtx) {
        app.release_all_merge_holds();
        app.hub.shutdown();
        let deadline = Instant::now() + Duration::from_secs(2);
        while (!app.active_merges().is_empty() || !app.active_preps().is_empty())
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        if app.owns_root {
            let _ = std::fs::remove_dir_all(&app.root);
        }
    }
}

fn hub_choices(w: &World<'_, ()>) -> Vec<Choice<HubAction>> {
    let app = w.app::<HubApp>("hub");
    let status = app.project_status();
    let threads = app.threads();
    let mut out = Vec::new();

    if threads.len() < MAX_THREADS {
        out.push(Choice::exact(HubAction::StartThread { kind: StartKind::Commit }).weight(3));
        out.push(Choice::exact(HubAction::StartThread { kind: StartKind::Question }).weight(2));
        out.push(Choice::exact(HubAction::StartThread { kind: StartKind::Slow }).weight(2));
        out.push(Choice::exact(HubAction::StartThreadFailPrep).weight(1));
    }
    for (i, t) in threads.iter().enumerate() {
        out.push(Choice::exact(HubAction::Send { thread: i }).weight(2));
        if matches!(t.state.kind(), StateKind::Working | StateKind::WaitingOnYou) {
            out.push(Choice::exact(HubAction::StopThread { thread: i }).weight(2));
        }
        if matches!(t.state.kind(), StateKind::Stopped | StateKind::Failed) {
            out.push(Choice::exact(HubAction::ResumeThread { thread: i }).weight(2));
        }
        if t.branch().is_some() && !t.git.landed && t.git.ahead > 0 {
            out.push(Choice::exact(HubAction::Merge { thread: i }).weight(2));
        }
        if matches!(
            t.state.kind(),
            StateKind::ReadyForReview
                | StateKind::Stopped
                | StateKind::Idle
                | StateKind::WaitingOnYou
        ) {
            out.push(Choice::exact(HubAction::CrashMidSend { thread: i }).weight(1));
        }
    }
    match status {
        ProjectStatus::Active => out.push(Choice::exact(HubAction::Pause).weight(1)),
        ProjectStatus::Paused => out.push(Choice::exact(HubAction::Resume).weight(2)),
        ProjectStatus::Archived => {}
    }
    out.push(Choice::exact(HubAction::CrashAndRecover).weight(1));
    out.push(Choice::exact(HubAction::Tick).weight(1));
    out
}

fn check_invariants(w: &World<'_, ()>) -> Result<(), Failure> {
    let app = w.app::<HubApp>("hub");
    let status = app.project_status();
    let threads = app.threads();
    let active_merges = app.active_merges();
    let active_preps = app.active_preps();

    // 1. SlotCeiling: live + answer slots never exceed CAP (1) or HARD_MAX_PARALLEL (8).
    if let Some(msg) = &app.slot_ceiling_violation {
        return Err(Failure::assert("SlotCeiling", msg.clone()));
    }
    let slots_now = slot_count_of(status, &threads, &app.recovered_waiting_tids);
    if slots_now > PROJECT_CAP || slots_now > HARD_MAX_PARALLEL {
        return Err(Failure::assert(
            "SlotCeiling",
            format!("slots taken ({slots_now}) exceeded cap ({PROJECT_CAP})"),
        ));
    }

    // 2. NoConcurrentPrep: at most one worktree prepare() per thread at a time.
    if let Some(msg) = &app.concurrent_prep_violation {
        return Err(Failure::assert("NoConcurrentPrep", msg.clone()));
    }
    for (tid, count) in &active_preps {
        if *count > 1 {
            return Err(Failure::assert(
                "NoConcurrentPrep",
                format!("thread {tid} has {count} concurrent worktree preparations in flight"),
            ));
        }
    }

    // 3. NoConcurrentMerge (LoomHubProtocol.tla): at most one merge job per thread branch at a time.
    if let Some(msg) = &app.concurrent_merge_violation {
        return Err(Failure::assert("NoConcurrentMerge", msg.clone()));
    }
    for (tid, count) in &app.in_flight_merges {
        if *count > 1 {
            return Err(Failure::assert(
                "NoConcurrentMerge",
                format!("thread {tid} has {count} concurrent merges in flight"),
            ));
        }
    }
    for (tid, count) in &active_merges {
        if *count > 1 {
            return Err(Failure::assert(
                "NoConcurrentMerge",
                format!("thread {tid} has {count} concurrent merges in flight"),
            ));
        }
    }

    // 3b. NoConcurrentRepoMerge (extra invariant outside LoomHubProtocol.tla, matching t-0161):
    //     at most one merge job across the same repository at a time.
    if let Some(msg) = &app.concurrent_repo_merge_violation {
        return Err(Failure::assert("NoConcurrentRepoMerge", msg.clone()));
    }
    let total_in_flight_merges: usize = app.in_flight_merges.values().sum();
    if total_in_flight_merges > 1 {
        return Err(Failure::assert(
            "NoConcurrentRepoMerge",
            format!("repo has {total_in_flight_merges} concurrent merges in flight"),
        ));
    }
    let total_active_merges: usize = active_merges.values().sum();
    if total_active_merges > 1 {
        return Err(Failure::assert(
            "NoConcurrentRepoMerge",
            format!("repo has {total_active_merges} concurrent active merges in flight"),
        ));
    }

    // 4. NoWorkDuringMerge: no worker turn or worktree prep runs while a merge is in flight.
    if let Some(msg) = &app.work_during_merge_violation {
        return Err(Failure::assert("NoWorkDuringMerge", msg.clone()));
    }
    for t in &threads {
        if active_merges.contains_key(&t.id)
            && (t.state.kind() == StateKind::Working || active_preps.contains_key(&t.id))
        {
            return Err(Failure::assert(
                "NoWorkDuringMerge",
                format!("thread {} is Working/Preparing while merge is in flight", t.id),
            ));
        }
    }

    // 5. NoPausedWorker: while Paused, no thread is Working or emitting activity.
    if let Some(msg) = &app.paused_worker_violation {
        return Err(Failure::assert("NoPausedWorker", msg.clone()));
    }
    if status == ProjectStatus::Paused {
        for t in &threads {
            if t.state.kind() == StateKind::Working {
                return Err(Failure::assert(
                    "NoPausedWorker",
                    format!("thread {} is Working while project is Paused", t.id),
                ));
            }
        }
    }

    // 6. NoStrandedOutbox & NoStrandedOutboxHealthy: on an active project, no thread has a
    //    `pending` user message on disk while neither `Queued` nor `Working`.
    if status == ProjectStatus::Active {
        for t in &threads {
            let items = app.store.transcript(SLUG, &t.id);
            let pending_count = items
                .iter()
                .filter(|i| matches!(i.body, Item::User { status: Delivery::Pending, .. }))
                .count();
            if pending_count > 0
                && !matches!(t.state.kind(), StateKind::Queued | StateKind::Working)
            {
                let name = if t.state.kind() == StateKind::Failed {
                    "NoStrandedOutbox"
                } else {
                    "NoStrandedOutboxHealthy"
                };
                return Err(Failure::assert(
                    name,
                    format!(
                        "thread {} in state {:?} has {pending_count} pending user message(s) stranded on disk",
                        t.id,
                        t.state.kind()
                    ),
                ));
            }
        }
    }

    // 7. NoUnreconciledSending: at quiet, no thread has a `sending` user message left on disk.
    for t in &threads {
        let items = app.store.transcript(SLUG, &t.id);
        let sending_count = items
            .iter()
            .filter(|i| matches!(i.body, Item::User { status: Delivery::Sending, .. }))
            .count();
        if sending_count > 0 {
            return Err(Failure::assert(
                "NoUnreconciledSending",
                format!(
                    "thread {} in state {:?} has {sending_count} unreconciled sending message(s) on disk",
                    t.id,
                    t.state.kind()
                ),
            ));
        }
    }

    Ok(())
}

struct HubProtocolTest;

impl Test for HubProtocolTest {
    type State = ();
    type Action = HubAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "hub-protocol".to_owned(),
            description: Some(
                "Pass-2 sequential model test of real Hub + fakeagent against all LoomHubProtocol.tla invariants"
                    .to_owned(),
            ),
            max_steps: Some(12),
            bug: Some("slot-ceiling".to_owned()),
            services: None,
            hosts: vec!["hub".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("hub", HubHost)
    }

    fn state(&self) {}

    fn choices(&self, w: &World<'_, ()>) -> Vec<Choice<HubAction>> {
        hub_choices(w)
    }

    fn act(&self, w: &mut World<'_, ()>, action: HubAction) -> Result<(), Failure> {
        w.send("hub", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        check_invariants(w)
    }
}

struct HubProtocolConcurrentTest;

impl Test for HubProtocolConcurrentTest {
    type State = ();
    type Action = HubAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "hub-protocol-concurrent".to_owned(),
            description: Some(
                "Pass-2 concurrent-round (concurrency=2) model test of real Hub + fakeagent against LoomHubProtocol.tla invariants"
                    .to_owned(),
            ),
            max_steps: Some(10),
            bug: Some("slot-ceiling".to_owned()),
            services: None,
            hosts: vec!["hub".to_owned()],
            concurrency: Some(2),
            allow_pending: None,
            processes: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("hub", HubHost)
    }

    fn state(&self) {}

    fn choices(&self, w: &World<'_, ()>) -> Vec<Choice<HubAction>> {
        hub_choices(w)
    }

    fn act(&self, w: &mut World<'_, ()>, action: HubAction) -> Result<(), Failure> {
        w.send("hub", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        check_invariants(w)
    }
}

// =================================================================================================
// Pass-3 test (`hub-timers-faults`): deterministic ManualClock timers + FaultFs EIO crash boundaries
// =================================================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum FaultOpChoice {
    WriteTmp,
    PartialWriteTmp,
    SyncTmp,
    Rename,
    AppendPartial,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum TimerFaultAction {
    StartSlow,
    StartTransient,
    StopThread { thread: usize },
    AdvanceClock { secs: u64 },
    ToggleAway,
    InjectEio { fault: FaultOpChoice },
    CrashAndRecover,
}

#[derive(Clone, Debug, Serialize)]
struct TimerFaultSnap {
    now_unix: i64,
    away: bool,
    injected_faults: usize,
    threads: Vec<String>,
    stalled: Vec<String>,
}

const TIMER_AWAY_AFTER_SECS: u64 = 600;

struct TimerFaultApp {
    root: PathBuf,
    home: PathBuf,
    scenario: PathBuf,
    log: PathBuf,
    store: Store,
    hub: HubHandle,
    rx: Receiver<UiEvent>,
    clock: Arc<ManualClock>,
    fs: Arc<FaultFs>,
    last_input: Arc<AtomicI64>,
    step_seq: usize,
    stalled: Vec<String>,
    /// Latest Hub in-memory thread snapshot observed via `UiEvent::Threads`.
    last_ui_threads: BTreeMap<String, ThreadMeta>,
    /// Highest committed `turns` observed on disk per thread id (for monotonicity check).
    max_disk_turns: BTreeMap<String, u32>,
    /// True when the latest step injected an EIO fault (in-memory may briefly lead disk until next save/recovery).
    last_step_faulted: bool,
    /// True right after `CrashAndRecover` (Hub reloaded from disk and emitted fresh `UiEvent::Threads`).
    just_recovered: bool,
    /// Threads whose initial `job-slow` turn has not yet ended (still `Queued` or hung `Working`).
    slow_tids: BTreeSet<String>,
    owns_root: bool,
}

fn timer_fault_scenario() -> Value {
    json!({
        "rules": [
            {
                "when": { "role": "coordinator" },
                "envelope": { "say": "Caught up." }
            },
            {
                "when": { "role": "thread", "contains": "job-slow" },
                "hang": true,
                "ignore_abort": true
            },
            {
                "when": { "role": "thread", "contains": "job-transient" },
                "script": [
                    { "result_error": "API Error: 529 overloaded" }
                ]
            },
            {
                "when": { "role": "thread", "contains": "Loom started this turn to carry on" },
                "script": [
                    { "report": { "status": "done", "summary": "Recovered on auto retry" } }
                ]
            },
            {
                "when": { "role": "thread" },
                "script": [
                    { "report": { "status": "done", "summary": "Done" } }
                ]
            }
        ]
    })
}

fn spawn_timer_fault_hub(
    home: &Path,
    scenario: &Path,
    log: &Path,
    clock: &Arc<ManualClock>,
    fs: &Arc<FaultFs>,
    last_input: &Arc<AtomicI64>,
) -> (HubHandle, Receiver<UiEvent>) {
    let env = [
        ("FAKEAGENT_SCENARIO", scenario.to_string_lossy().into_owned()),
        ("FAKEAGENT_LOG", log.to_string_lossy().into_owned()),
        ("GIT_CONFIG_GLOBAL", "/dev/null".to_owned()),
        ("GIT_CONFIG_NOSYSTEM", "1".to_owned()),
    ];
    let env_refs: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let pi: Arc<dyn loom_engine::Provider> =
        Arc::new(WithEnv::new(Arc::new(loom_engine::pi::Pi::at(fakeagent_bin())), &env_refs));

    let (sink, rx) = hub::channel_sink();
    let mut opts = HubOptions::new(home, sink);
    opts.providers = Some(vec![pi]);
    // Disable background wall-clock ticker: every timer step is driven explicitly via ManualClock + HubHandle::tick.
    opts.tick = Duration::ZERO;
    opts.report_debounce = Duration::from_secs(2);
    opts.clock = Some(clock.clone());
    opts.fs = Some(fs.clone());
    let c = clock.clone();
    let li = last_input.clone();
    let idle: IdleProbe = Arc::new(move || Some((c.now_unix() - li.load(Ordering::SeqCst)).max(0) as u64));
    opts.idle = Some(idle);
    (hub::spawn(opts), rx)
}

impl TimerFaultApp {
    /// Derived directly from `ManualClock` and `last_input` using the exact same threshold as
    /// Hub's `IdleProbe`, so `away` never drifts after `AdvanceClock` steps.
    fn is_away(&self) -> bool {
        let idle = (self.clock.now_unix() - self.last_input.load(Ordering::SeqCst)).max(0) as u64;
        idle >= TIMER_AWAY_AFTER_SECS
    }

    fn record_event(&mut self, ev: UiEvent) {
        match ev {
            UiEvent::Stalls { items, .. } => {
                self.stalled = items.into_iter().map(|s| s.tid).collect();
            }
            UiEvent::Threads { slug, threads } if slug == SLUG => {
                self.last_ui_threads = threads.into_iter().map(|t| (t.id.clone(), t)).collect();
            }
            _ => {}
        }
    }

    fn drain(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            self.record_event(ev);
        }
    }

    fn sync_barrier(&mut self, what: &str) -> Result<(), Failure> {
        self.hub.send(Command::ReportIdle);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match self.rx.recv_timeout(Duration::from_millis(50)) {
                Ok(UiEvent::Idle(_)) => return Ok(()),
                Ok(ev) => self.record_event(ev),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    if Instant::now() > deadline {
                        return Err(Failure::assert("timeout", format!("timed out waiting for {what}")));
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(Failure::assert("disconnected", format!("hub channel closed during {what}")));
                }
            }
        }
    }

    fn threads(&self) -> Vec<ThreadMeta> {
        self.store.list_threads(SLUG)
    }

    fn wait_until<F>(&mut self, what: &str, timeout_secs: f64, mut pred: F) -> Result<(), Failure>
    where
        F: FnMut(&mut TimerFaultApp) -> bool,
    {
        let deadline = Instant::now() + Duration::from_secs_f64(timeout_secs);
        loop {
            self.drain();
            if pred(self) {
                return Ok(());
            }
            if Instant::now() > deadline {
                return Err(Failure::assert("timeout", format!("timed out waiting for {what}")));
            }
            match self.rx.recv_timeout(Duration::from_millis(20)) {
                Ok(ev) => self.record_event(ev),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(Failure::assert(
                        "disconnected",
                        format!("hub channel closed while waiting for {what}"),
                    ));
                }
            }
        }
    }

    /// Wait until all fast turns (`job-transient`, auto-retry, `fault-probe-*`), background
    /// worktree preparations (`loom-prep-*`), turn-end checkpoints (`loom-checkpoint`), and
    /// coordinator turns have settled, and any active `job-slow` thread has entered `Working`
    /// (`started = true`), so every step ends in a quiescent, deterministic state across
    /// `--replay --twice`.
    /// When `started_tid` is `Some(tid)` (and a slot was free before starting), also wait for
    /// `tid` to leave `Queued`.
    fn settle(&mut self, what: &str, started_tid: Option<&str>) -> Result<(), Failure> {
        self.wait_until(what, 15.0, |a| {
            // Query Hub on its FIFO actor channel first: acts as a barrier so `UiEvent::Threads`
            // emitted up to this point are already queued on `a.rx`, and catches background
            // worktree prep / turn-end checkpoint / coordinator turns that do not appear on disk.
            if a.hub.has_background_work() {
                return false;
            }
            a.drain();
            let disk_threads = a.threads();
            let is_settled = |t: &ThreadMeta| match t.state.kind() {
                StateKind::Working => a.slow_tids.contains(&t.id) && t.started,
                StateKind::Queued if started_tid == Some(t.id.as_str()) => false,
                _ => true,
            };
            // Check both persisted disk state and Hub's latest emitted in-memory view (after a
            // `thread.json` EIO on `TurnStarted`, disk still shows the pre-turn state while Hub
            // is actively running the turn in memory).
            disk_threads.iter().all(is_settled) && a.last_ui_threads.values().all(is_settled)
        })?;
        let active_slow: BTreeSet<String> = self
            .threads()
            .into_iter()
            .filter(|t| {
                self.slow_tids.contains(&t.id)
                    && matches!(t.state.kind(), StateKind::Queued | StateKind::Working)
            })
            .map(|t| t.id)
            .collect();
        self.slow_tids = active_slow;
        self.sync_barrier(what)?;
        self.drain();
        Ok(())
    }

    fn snapshot(&self) -> TimerFaultSnap {
        let threads = self
            .threads()
            .into_iter()
            .map(|t| format!("{}:{}", t.id, state_label(t.state.kind())))
            .collect();
        TimerFaultSnap {
            now_unix: self.clock.now_unix(),
            away: self.is_away(),
            injected_faults: self.fs.injected_count(),
            threads,
            stalled: self.stalled.clone(),
        }
    }
}

struct TimerFaultHost;

impl Host for TimerFaultHost {
    type App = TimerFaultApp;
    type Action = TimerFaultAction;
    type Reply = TimerFaultSnap;
    type Snap = TimerFaultSnap;

    fn open(&self, ctx: &HostCtx) -> Result<TimerFaultApp, Failure> {
        static TRIAL: AtomicU32 = AtomicU32::new(0);
        let id = TRIAL.fetch_add(1, Ordering::SeqCst);
        let base = if ctx.data_dir.is_empty() {
            std::env::temp_dir().join(format!("loom-tear-timers-{}", std::process::id()))
        } else {
            PathBuf::from(&ctx.data_dir)
        };
        let owns_root = ctx.data_dir.is_empty();
        let root = base.join(format!("trial-{id}"));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root)
            .map_err(|e| Failure::assert("io", format!("create root: {e}")))?;

        let home = root.join("home");
        let repo = root.join("demo");
        let log = root.join("fakelog");
        let scenario = root.join("scenario.json");
        copy_dir(template_repo()?, &repo)?;
        // `hub-timers-faults` has `default_pull_requests: false` and never invokes `gh`; drop
        // the synthetic `origin` remote so `prepare()` never hits the network on `git fetch`.
        run_git(&repo, &["remote", "remove", "origin"])?;
        std::fs::create_dir_all(&log)
            .map_err(|e| Failure::assert("io", format!("create log dir: {e}")))?;
        std::fs::write(
            &scenario,
            serde_json::to_string_pretty(&timer_fault_scenario()).expect("serialize scenario"),
        )
        .map_err(|e| Failure::assert("io", format!("write scenario: {e}")))?;

        let store = Store::new(&home);
        let mut cfg = Config {
            worktree_root: Some(root.join("worktrees").to_string_lossy().into_owned()),
            keep_awake: false,
            coordinator_timeout_secs: 15,
            default_max_parallel: PROJECT_CAP,
            default_pull_requests: false,
            default_advisor_review: AdvisorReview::Off,
            away_after_secs: TIMER_AWAY_AFTER_SECS,
            stall_after_secs: 120,
            ..Config::default()
        };
        cfg.default_coordinator.model = "haiku".into();
        cfg.default_threads.model = "haiku".into();
        store
            .save_config(&cfg)
            .map_err(|e| Failure::assert("store", format!("save config: {e}")))?;

        let clock = Arc::new(ManualClock::new(T0));
        let fs = Arc::new(FaultFs::os());
        let last_input = Arc::new(AtomicI64::new(T0));
        let (hub, rx) = spawn_timer_fault_hub(&home, &scenario, &log, &clock, &fs, &last_input);

        let mut app = TimerFaultApp {
            root,
            home,
            scenario,
            log,
            store,
            hub,
            rx,
            clock,
            fs,
            last_input,
            step_seq: 0,
            stalled: Vec::new(),
            last_ui_threads: BTreeMap::new(),
            max_disk_turns: BTreeMap::new(),
            last_step_faulted: false,
            just_recovered: false,
            slow_tids: BTreeSet::new(),
            owns_root,
        };

        app.hub.send(Command::CreateProject {
            name: "Demo".into(),
            goal: "Deterministic timers and FaultFs crash boundaries".into(),
            repos: vec![repo],
            files: vec![],
            explore: false,
        });
        app.sync_barrier("create project")?;
        Ok(app)
    }

    fn act(
        &self,
        app: &mut TimerFaultApp,
        action: TimerFaultAction,
        _ctx: &HostCtx,
    ) -> Result<TimerFaultSnap, Failure> {
        app.step_seq += 1;
        app.fs.clear_rules();
        app.last_step_faulted = false;
        app.just_recovered = false;

        match action {
            TimerFaultAction::StartSlow => {
                let before = app.threads();
                let count_before = before.len();
                let slot_free = before.iter().filter(|t| t.state.kind() == StateKind::Working).count() < PROJECT_CAP;
                app.hub.send(Command::StartThread {
                    slug: SLUG.into(),
                    title: format!("Slow {}", app.step_seq),
                    prompt: "job-slow".into(),
                    repo: Some("demo".into()),
                });
                app.sync_barrier("start slow")?;
                let threads_after = app.threads();
                let new_tid = if threads_after.len() > count_before {
                    threads_after.last().map(|t| t.id.clone())
                } else {
                    None
                };
                if let Some(ref tid) = new_tid {
                    app.slow_tids.insert(tid.clone());
                }
                app.settle("start slow settle", if slot_free { new_tid.as_deref() } else { None })?;
            }
            TimerFaultAction::StartTransient => {
                let before = app.threads();
                let count_before = before.len();
                let slot_free = before.iter().filter(|t| t.state.kind() == StateKind::Working).count() < PROJECT_CAP;
                app.hub.send(Command::StartThread {
                    slug: SLUG.into(),
                    title: format!("Transient {}", app.step_seq),
                    prompt: "job-transient".into(),
                    repo: Some("demo".into()),
                });
                app.sync_barrier("start transient")?;
                let threads_after = app.threads();
                let new_tid = if threads_after.len() > count_before {
                    threads_after.last().map(|t| t.id.clone())
                } else {
                    None
                };
                app.settle("start transient settle", if slot_free { new_tid.as_deref() } else { None })?;
            }
            TimerFaultAction::StopThread { thread } => {
                if let Some(t) = app.threads().get(thread) {
                    app.hub.send(Command::StopThread { slug: SLUG.into(), tid: t.id.clone() });
                    app.sync_barrier("stop thread")?;
                    app.settle("stop thread settle", None)?;
                }
            }
            TimerFaultAction::AdvanceClock { secs } => {
                app.clock.advance_secs(secs);
                app.hub.tick();
                app.sync_barrier("advance clock tick")?;
                app.settle("advance clock settle", None)?;
            }
            TimerFaultAction::ToggleAway => {
                if app.is_away() {
                    app.last_input.store(app.clock.now_unix(), Ordering::SeqCst);
                    app.clock.advance(Duration::from_millis(500));
                } else {
                    app.clock.advance_secs(TIMER_AWAY_AFTER_SECS + 5);
                }
                app.hub.tick();
                app.sync_barrier("toggle away tick")?;
                app.settle("toggle away settle", None)?;
            }
            TimerFaultAction::InjectEio { fault } => {
                let faults_before = app.fs.injected_count();
                match fault {
                    FaultOpChoice::WriteTmp => {
                        app.fs.fail_next(FsOp::WriteTmp, Some("thread.json"), FaultKind::Eio);
                    }
                    FaultOpChoice::PartialWriteTmp => {
                        app.fs.fail_next(
                            FsOp::WriteTmp,
                            Some("thread.json"),
                            FaultKind::PartialWriteEio { prefix_bytes: 16 },
                        );
                    }
                    FaultOpChoice::SyncTmp => {
                        app.fs.fail_next(FsOp::SyncTmp, Some("thread.json"), FaultKind::Eio);
                    }
                    FaultOpChoice::Rename => {
                        app.fs.fail_next(FsOp::Rename, Some("thread.json"), FaultKind::Eio);
                    }
                    FaultOpChoice::AppendPartial => {
                        app.fs.fail_next(
                            FsOp::Append,
                            Some("transcript.jsonl"),
                            FaultKind::PartialWriteEio { prefix_bytes: 12 },
                        );
                    }
                }
                if let Some(t) = app.threads().first() {
                    app.hub.send(Command::Send {
                        slug: SLUG.into(),
                        target: Target::Thread(t.id.clone()),
                        text: format!("fault-probe-{}", app.step_seq),
                        mode: SendMode::Now,
                    });
                    app.sync_barrier("inject eio probe")?;
                }
                app.fs.clear_rules();
                app.last_step_faulted = app.fs.injected_count() > faults_before;
                app.settle("inject eio settle", None)?;
            }
            TimerFaultAction::CrashAndRecover => {
                app.fs.clear_rules();
                app.hub.shutdown();
                let (hub, rx) = spawn_timer_fault_hub(
                    &app.home,
                    &app.scenario,
                    &app.log,
                    &app.clock,
                    &app.fs,
                    &app.last_input,
                );
                app.hub = hub;
                app.rx = rx;
                app.stalled.clear();
                app.last_ui_threads.clear();
                app.hub.send(Command::OpenProject { slug: SLUG.into() });
                app.sync_barrier("crash recover")?;
                app.settle("crash recover settle", None)?;
                app.just_recovered = true;
            }
        }

        app.drain();
        for t in app.threads() {
            let entry = app.max_disk_turns.entry(t.id).or_insert(0);
            if t.turns > *entry {
                *entry = t.turns;
            }
        }
        Ok(app.snapshot())
    }

    fn observe(&self, app: &TimerFaultApp, _ctx: &HostCtx) -> Option<TimerFaultSnap> {
        Some(app.snapshot())
    }

    fn close(&self, app: TimerFaultApp, _ctx: &HostCtx) {
        app.fs.clear_rules();
        app.hub.shutdown();
        if app.owns_root {
            let _ = std::fs::remove_dir_all(&app.root);
        }
    }
}

fn timer_fault_choices(w: &World<'_, ()>) -> Vec<Choice<TimerFaultAction>> {
    let app = w.app::<TimerFaultApp>("hub");
    let threads = app.threads();
    let mut out = Vec::new();
    if threads.len() < MAX_THREADS {
        out.push(Choice::exact(TimerFaultAction::StartSlow).weight(2));
        out.push(Choice::exact(TimerFaultAction::StartTransient).weight(2));
    }
    for (i, t) in threads.iter().enumerate() {
        if matches!(t.state.kind(), StateKind::Working | StateKind::WaitingOnYou) {
            out.push(Choice::exact(TimerFaultAction::StopThread { thread: i }).weight(2));
        }
    }
    out.push(Choice::exact(TimerFaultAction::AdvanceClock { secs: 5 }).weight(2));
    out.push(Choice::exact(TimerFaultAction::AdvanceClock { secs: 65 }).weight(2));
    out.push(Choice::exact(TimerFaultAction::AdvanceClock { secs: 180 }).weight(1));
    out.push(Choice::exact(TimerFaultAction::ToggleAway).weight(2));
    for fault in [
        FaultOpChoice::WriteTmp,
        FaultOpChoice::PartialWriteTmp,
        FaultOpChoice::SyncTmp,
        FaultOpChoice::Rename,
        FaultOpChoice::AppendPartial,
    ] {
        out.push(Choice::exact(TimerFaultAction::InjectEio { fault }).weight(1));
    }
    out.push(Choice::exact(TimerFaultAction::CrashAndRecover).weight(1));
    out
}

fn check_timer_fault_invariants(w: &World<'_, ()>) -> Result<(), Failure> {
    let app = w.app::<TimerFaultApp>("hub");

    // 1. AtomicJsonIntegrity: project.json and every thread.json on disk must always parse cleanly.
    if let Err(e) = app.store.load_project(SLUG) {
        return Err(Failure::assert("AtomicJsonIntegrity", format!("corrupt project.json: {e:#}")));
    }
    let threads_dir = app.store.project_dir(SLUG).join("threads");
    if let Ok(rd) = std::fs::read_dir(&threads_dir) {
        for entry in rd.flatten() {
            let path = entry.path().join("thread.json");
            if path.exists()
                && let Err(e) = store::read_json::<ThreadMeta>(&path)
            {
                return Err(Failure::assert(
                    "AtomicJsonIntegrity",
                    format!("corrupt {}: {e:#}", path.display()),
                ));
            }
        }
    }

    // 2. SlotCeiling: working threads never exceed PROJECT_CAP or HARD_MAX_PARALLEL.
    let threads = app.threads();
    let working = threads.iter().filter(|t| t.state.kind() == StateKind::Working).count();
    if working > PROJECT_CAP || working > HARD_MAX_PARALLEL {
        return Err(Failure::assert(
            "SlotCeiling",
            format!("working threads ({working}) exceeded cap ({PROJECT_CAP})"),
        ));
    }

    // 3. DiskMonotonicity: once a thread is committed to disk, subsequent EIO faults never
    //    remove it or roll its persisted turn count backwards.
    let disk_map: BTreeMap<String, &ThreadMeta> =
        threads.iter().map(|t| (t.id.clone(), t)).collect();
    for (tid, &min_turns) in &app.max_disk_turns {
        let Some(disk_t) = disk_map.get(tid) else {
            return Err(Failure::assert(
                "DiskMonotonicity",
                format!("previously committed thread {tid} vanished from disk"),
            ));
        };
        if disk_t.turns < min_turns {
            return Err(Failure::assert(
                "DiskMonotonicity",
                format!("thread {tid} disk turns regressed from {min_turns} to {}", disk_t.turns),
            ));
        }
    }

    // 4. StateDiskConvergence: after CrashAndRecover (and on any quiet unfaulted step once
    //    threads have settled), Hub's emitted in-memory ThreadMeta view must match disk 1-for-1.
    let all_quiet = threads
        .iter()
        .all(|t| !matches!(t.state.kind(), StateKind::Working | StateKind::Queued))
        && app
            .last_ui_threads
            .values()
            .all(|t| !matches!(t.state.kind(), StateKind::Working | StateKind::Queued));
    if app.just_recovered || (!app.last_step_faulted && all_quiet && !app.last_ui_threads.is_empty()) {
        if app.last_ui_threads.len() != disk_map.len() {
            return Err(Failure::assert(
                "StateDiskConvergence",
                format!(
                    "UI thread count ({}) diverged from disk ({})",
                    app.last_ui_threads.len(),
                    disk_map.len()
                ),
            ));
        }
        for (tid, ui_t) in &app.last_ui_threads {
            let Some(disk_t) = disk_map.get(tid) else {
                return Err(Failure::assert(
                    "StateDiskConvergence",
                    format!("UI thread {tid} missing from disk"),
                ));
            };
            if ui_t.state.kind() != disk_t.state.kind()
                || ui_t.turns != disk_t.turns
                || ui_t.retried != disk_t.retried
            {
                return Err(Failure::assert(
                    "StateDiskConvergence",
                    format!(
                        "thread {tid} diverged: ui=({:?}, turns={}, retried={}) vs disk=({:?}, turns={}, retried={})",
                        ui_t.state.kind(),
                        ui_t.turns,
                        ui_t.retried,
                        disk_t.state.kind(),
                        disk_t.turns,
                        disk_t.retried
                    ),
                ));
            }
        }
    }

    // 5. RetryBudgetBounded: a thread whose one-shot retry latch is already set never arms another retry.
    for t in &threads {
        if t.retried && t.state.retry().is_some() {
            return Err(Failure::assert(
                "RetryBudgetBounded",
                format!("thread {} has retried=true with another pending retry", t.id),
            ));
        }
    }

    Ok(())
}

struct HubTimersFaultsTest;

impl Test for HubTimersFaultsTest {
    type State = ();
    type Action = TimerFaultAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "hub-timers-faults".to_owned(),
            description: Some(
                "Deterministic ManualClock timer advances (stop grace, stall watchdog, retry backoff, away catch-up) + FaultFs EIO crash-boundary fuzzing"
                    .to_owned(),
            ),
            max_steps: Some(12),
            bug: None,
            services: None,
            hosts: vec!["hub".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("hub", TimerFaultHost)
    }

    fn state(&self) {}

    fn choices(&self, w: &World<'_, ()>) -> Vec<Choice<TimerFaultAction>> {
        timer_fault_choices(w)
    }

    fn act(&self, w: &mut World<'_, ()>, action: TimerFaultAction) -> Result<(), Failure> {
        w.send("hub", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        check_timer_fault_invariants(w)
    }
}

fn main() -> ExitCode {
    if let Err(err) = serve_tests(vec![
        Box::new(HubProtocolTest),
        Box::new(HubProtocolConcurrentTest),
        Box::new(HubTimersFaultsTest),
    ]) {
        eprintln!("tear_hub_host: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
