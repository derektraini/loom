//! On-disk and in-memory shapes. Everything here is plain serde data: the store writes it as JSON
//! or JSONL, the hub owns it, and the UI receives clones.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The brief's hard ceiling on concurrently running worker threads (per app, not per project).
pub const HARD_MAX_PARALLEL: usize = 2;
/// Project instructions limit, matching the Projects beta.
pub const INSTRUCTIONS_LIMIT: usize = 16_000;
/// Local safety fuse: thread starts per calendar day per project.
pub const DAILY_THREAD_FUSE: u32 = 100;
/// A coordinator envelope may carry at most this many actions (amendment A1).
pub const MAX_ACTIONS_PER_TURN: usize = 4;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentChoice {
    pub provider: String,
    pub model: String,
    pub effort: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectStatus {
    #[default]
    Active,
    Paused,
    Archived,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotifyMode {
    #[default]
    Default,
    EveryTurn,
    Off,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Repo {
    pub name: String,
    pub path: String,
    /// Base branch new thread branches fork from. Empty = detect the repo's current branch.
    #[serde(default)]
    pub base: String,
    #[serde(default = "yes")]
    pub use_worktree: bool,
    #[serde(default)]
    pub setup_cmd: String,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub status: ProjectStatus,
    pub created: i64,
    pub coordinator: AgentChoice,
    pub threads: AgentChoice,
    #[serde(default = "default_permission_mode")]
    pub permission_mode: String,
    #[serde(default = "default_parallel")]
    pub max_parallel_threads: usize,
    #[serde(default)]
    pub require_go_ahead: bool,
    #[serde(default = "yes")]
    pub auto_continue_on_limit: bool,
    #[serde(default = "yes")]
    pub memory_enabled: bool,
    #[serde(default)]
    pub notifications: NotifyMode,
    /// Offer "Open PR" on Review: push the thread's branch and open a pull request with `gh`.
    /// Off by default; the local merge stays the default either way.
    #[serde(default)]
    pub pull_requests: bool,
    #[serde(default)]
    pub repos: Vec<Repo>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default = "one")]
    pub next_thread: u32,
    /// Thread starts on `fuse_day` (days since epoch), for the daily fuse.
    #[serde(default)]
    pub fuse_day: i64,
    #[serde(default)]
    pub fuse_count: u32,
}

fn one() -> u32 {
    1
}
fn default_parallel() -> usize {
    HARD_MAX_PARALLEL
}
/// New projects' thread permission mode. `acceptEdits`: file edits go ahead, commands ask in the
/// thread. `auto` stays an explicit per-project opt-in: in spike S6 its classifier ran an `rm -rf`
/// outside the worktree without asking, and Loom cannot make it ask.
pub const DEFAULT_PERMISSION_MODE: &str = "acceptEdits";

fn default_permission_mode() -> String {
    DEFAULT_PERMISSION_MODE.into()
}

impl Project {
    pub fn repo(&self, name: &str) -> Option<&Repo> {
        self.repos.iter().find(|r| r.name == name)
    }
    /// The enforced cap: the setting clamped to the app's hard ceiling.
    pub fn parallel_cap(&self) -> usize {
        self.max_parallel_threads.clamp(1, HARD_MAX_PARALLEL)
    }
}

/// The engine's thread states. What the user sees is [`DisplayState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadState {
    Queued,
    Working,
    WaitingOnYou,
    ReadyForReview,
    Landing,
    Idle,
    /// The turn ended in an error or the worker died mid-turn. Resumable: a message, or Resume,
    /// continues the same session.
    Failed,
    /// The turn was stopped on purpose (Stop, quit, pause). Resumable like `Failed`.
    Stopped,
    Resolved,
}

impl ThreadState {
    /// The engine's identifier for this state (what is stored and what the coordinator's
    /// `set_thread_state` action takes). Not shown to the user: see [`DisplayState`].
    pub fn id(self) -> &'static str {
        match self {
            ThreadState::Queued => "queued",
            ThreadState::Working => "working",
            ThreadState::WaitingOnYou => "waiting_on_you",
            ThreadState::ReadyForReview => "ready_for_review",
            ThreadState::Landing => "landing",
            ThreadState::Idle => "idle",
            ThreadState::Failed => "failed",
            ThreadState::Stopped => "stopped",
            ThreadState::Resolved => "resolved",
        }
    }
    pub fn parse(s: &str) -> Option<ThreadState> {
        Some(match s {
            "queued" => ThreadState::Queued,
            "working" => ThreadState::Working,
            "waiting_on_you" => ThreadState::WaitingOnYou,
            "ready_for_review" => ThreadState::ReadyForReview,
            "landing" => ThreadState::Landing,
            "idle" => ThreadState::Idle,
            "failed" => ThreadState::Failed,
            "stopped" => ThreadState::Stopped,
            "resolved" => ThreadState::Resolved,
            _ => return None,
        })
    }
}

/// The state a user sees: nine of them, the one mapping from the engine's [`ThreadState`]
/// (plus the limit park) to words, Overview groups and the coordinator's prompt. The engine,
/// its state machine and everything on disk keep [`ThreadState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DisplayState {
    WaitingOnYou,
    ReadyForReview,
    /// `WaitingOnYou` because a usage limit parked the thread. `manual`: Loom will not resume it
    /// by itself (no reset reported, auto-continue off, or it already auto-resumed once).
    ParkedOnLimit { manual: bool },
    Working,
    Queued,
    /// The engine's `Landing`: the branch is being merged.
    Merging,
    /// The turn errored or the worker died. Resume picks the session up again.
    Failed,
    /// Stopped by the user, a quit or a pause. Resume picks the session up again.
    Stopped,
    /// The engine's `Idle` and `Resolved`: nothing is running and nothing is asked of the user.
    /// A resolved thread still offers Reopen and an idle one still takes a message.
    Done,
}

impl DisplayState {
    /// Every display state in Overview order (the parked one once, as auto).
    pub const ALL: [DisplayState; 9] = [
        DisplayState::WaitingOnYou,
        DisplayState::Failed,
        DisplayState::ReadyForReview,
        DisplayState::ParkedOnLimit { manual: false },
        DisplayState::Working,
        DisplayState::Queued,
        DisplayState::Merging,
        DisplayState::Stopped,
        DisplayState::Done,
    ];

    pub fn of(state: ThreadState, park: Option<&LimitPark>) -> DisplayState {
        match state {
            ThreadState::WaitingOnYou => match park {
                Some(p) => DisplayState::ParkedOnLimit { manual: !p.auto },
                None => DisplayState::WaitingOnYou,
            },
            ThreadState::ReadyForReview => DisplayState::ReadyForReview,
            ThreadState::Working => DisplayState::Working,
            ThreadState::Queued => DisplayState::Queued,
            ThreadState::Landing => DisplayState::Merging,
            ThreadState::Failed => DisplayState::Failed,
            ThreadState::Stopped => DisplayState::Stopped,
            ThreadState::Idle | ThreadState::Resolved => DisplayState::Done,
        }
    }

    /// The Overview group key (`group:<key>`) and a stable identifier for scenes and tests.
    pub fn key(self) -> &'static str {
        match self {
            DisplayState::WaitingOnYou => "waiting_on_you",
            DisplayState::ReadyForReview => "ready_for_review",
            DisplayState::ParkedOnLimit { .. } => "parked_on_limit",
            DisplayState::Working => "working",
            DisplayState::Queued => "queued",
            DisplayState::Merging => "merging",
            DisplayState::Failed => "failed",
            DisplayState::Stopped => "stopped",
            DisplayState::Done => "done",
        }
    }

    /// The words for this state, everywhere it is named (pills, group headers, accessible
    /// labels, the coordinator's thread table).
    pub fn label(self) -> &'static str {
        match self {
            DisplayState::WaitingOnYou => "Waiting on you",
            DisplayState::ReadyForReview => "Ready for review",
            DisplayState::ParkedOnLimit { .. } => "Parked on limit",
            DisplayState::Working => "Working",
            DisplayState::Queued => "Queued",
            DisplayState::Merging => "Merging",
            DisplayState::Failed => "Failed",
            DisplayState::Stopped => "Stopped",
            DisplayState::Done => "Done",
        }
    }

    /// Overview order: the order of [`DisplayState::ALL`].
    pub fn rank(self) -> usize {
        DisplayState::ALL.iter().position(|d| d.key() == self.key()).unwrap_or(usize::MAX)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GitFacts {
    #[serde(default)]
    pub ahead: u32,
    #[serde(default)]
    pub dirty: bool,
    /// The thread's branch is reachable from the base branch (landed outside the app or by merge).
    #[serde(default)]
    pub landed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThreadMeta {
    pub id: String,
    pub title: String,
    pub state: ThreadState,
    #[serde(default)]
    pub reason: String,
    pub provider: String,
    pub native_session_id: String,
    pub model: String,
    pub effort: String,
    /// `code` (has a repo worktree) or `research` (private work folder).
    pub kind: String,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub base: Option<String>,
    /// Commit the branch was forked from, pinned at creation (no fetch, never re-resolved).
    #[serde(default)]
    pub base_oid: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    /// Working directory: the worktree for code threads, `threads/<tid>/work` otherwise.
    pub cwd: String,
    /// `coordinator`, `user`, `schedule` or `suggestion`.
    pub origin: String,
    pub created: i64,
    pub updated: i64,
    #[serde(default)]
    pub resolved_at: Option<i64>,
    /// Completed turns.
    #[serde(default)]
    pub turns: u32,
    /// The provider session exists (first spawn succeeded): later spawns use `--resume`.
    #[serde(default)]
    pub started: bool,
    /// Hash of the memory index this thread last saw, for `<memory_update>` injection.
    #[serde(default)]
    pub memory_rev: String,
    /// Hash of the full context snapshot in `brief.md` ("what did this thread know?").
    #[serde(default)]
    pub context_hash: String,
    #[serde(default)]
    pub git: GitFacts,
    /// Last report summary, bounded, for the coordinator's thread table and the Overview row.
    #[serde(default)]
    pub last_report: String,
    /// Last cumulative cost the provider reported for `native_session_id` (amendment A2).
    #[serde(default)]
    pub cost_checkpoint_usd: f64,
    /// When a usage limit stopped the thread: unix seconds the provider said it resets.
    #[serde(default)]
    pub limit_resets_at: Option<i64>,
    /// Monotonic spawn counter used to fence events from stale processes (amendment A1).
    #[serde(default)]
    pub run_seq: u64,
    /// The first prompt has not been delivered yet (thread is queued or being prepared).
    #[serde(default)]
    pub pending_prompt: bool,
    /// Tools the user allowed "for this thread". Provider session rules die with the process,
    /// so the hub remembers the choice and answers matching prompts itself after a respawn.
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    /// The workspace is ready (worktree created, setup command run). Tracked explicitly: a
    /// worktree folder existing does not mean its setup finished.
    #[serde(default)]
    pub prepared: bool,
    /// Auto-continue after a usage limit already fired once; it is not re-armed until a turn
    /// completes normally, so a limit that keeps rejecting cannot loop unattended.
    #[serde(default)]
    pub limit_continued: bool,
    /// Set while the thread is parked on a usage limit. Persisted, so a park survives a restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_park: Option<LimitPark>,
    /// The chat was reverted onto a fresh provider session: the next message must carry the
    /// conversation so far, because the agent has no memory of it.
    #[serde(default)]
    pub reseed: bool,
    /// The git tree the worktree is expected to hold: what the last checkpoint recorded, or what
    /// the last revert restored. A different tree means something changed outside the thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint_tree: Option<String>,
    /// The providers this thread has run on, oldest first. The provider is a property of a
    /// segment, not of the thread: `provider` / `native_session_id` above are the current
    /// segment's. Empty for a thread that has only ever had one (see [`ThreadMeta::provider_trail`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub segments: Vec<Segment>,
    /// A handoff packet (a file name under the thread's `handoffs/`) that the next message
    /// delivered to the provider must carry, because the session it goes to is new.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed_packet: Option<String>,
    /// The fan-out group this thread is a candidate of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fanout: Option<String>,
    /// The pull request opened for this thread's branch (opt-in, see [`Project::pull_requests`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<crate::pr::PullRequest>,
    /// A fan-out candidate that was not picked: its worktree is removed, its branch, transcript
    /// and checkpoints are kept, and it can be reopened as a normal thread.
    #[serde(default, skip_serializing_if = "is_false")]
    pub archived: bool,
    /// Seconds this thread has spent in turns (summed over ended turns).
    #[serde(default)]
    pub work_secs: i64,
    /// Set for a thread imported from a CLI's own session store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported: Option<Imported>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// One stretch of a thread on one provider session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub provider: String,
    pub native_session_id: String,
    /// Unix seconds the segment began, and the thread's completed turns at that point.
    pub since: i64,
    #[serde(default)]
    pub since_turn: u32,
    /// The transcript item that opens the segment (the handoff event), 0 for the first segment.
    #[serde(default)]
    pub since_n: u64,
}

/// Where an imported thread came from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Imported {
    pub provider: String,
    /// The CLI's own session id and the record it was read from.
    pub session_id: String,
    pub source: String,
    pub at: i64,
    /// Transcript items copied from the CLI's record (everything after them was run by Loom).
    #[serde(default)]
    pub items: u64,
    /// The CLI session cannot be resumed (the reason is in `note`): the transcript is shown
    /// read-only and "Continue as new thread" seeds a fresh thread from it.
    #[serde(default)]
    pub read_only: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// The session's record file, when the CLI resumes by file rather than by id (pi).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_file: Option<String>,
}

impl ThreadMeta {
    /// The state the user sees (see [`DisplayState`]).
    pub fn display_state(&self) -> DisplayState {
        DisplayState::of(self.state, self.limit_park.as_ref())
    }
    /// Every provider this thread has run on, in order, without repeats in a row.
    pub fn provider_trail(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for p in self.segments.iter().map(|s| s.provider.clone()).chain([self.provider.clone()]) {
            if out.last() != Some(&p) {
                out.push(p);
            }
        }
        out
    }
}

/// A thread parked on its plan's usage limit. The turn that hit the limit is kept in the
/// provider's session; resuming continues that session and never re-sends the user's message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LimitPark {
    /// Unix seconds the limit stopped the thread.
    pub since: i64,
    /// Unix seconds the provider said the limit resets, when it said so.
    #[serde(default)]
    pub resets_at: Option<i64>,
    /// Loom will resume the thread by itself shortly after `resets_at`. False means manual
    /// resume only: no reset time was reported, the project turned auto-continue off, or this
    /// limit already auto-resumed once.
    #[serde(default)]
    pub auto: bool,
}

/// One row of `conversation.jsonl`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConvEntry {
    pub n: u64,
    pub ts: i64,
    /// `user`, `coordinator`, `thread_card`, `suggestions`, `proposal`, `system`, `route_choice`,
    /// `handoff_suggestion`, `fanout_suggestion`, `todo_suggestions`, `fanout_card`.
    pub kind: String,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<Suggestion>,
    /// Coordinator turn number that produced this entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<u64>,
    /// For cards with a lifecycle: `open`, `applied`, `dismissed`, `started`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub status: String,
    /// For `thread_card`: what the thread was asked (its first request), so the card is a
    /// dispatch record that reads the same after a restart.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub asked: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Suggestion {
    pub title: String,
    pub prompt: String,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    /// Set once started: the thread id it became.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<String>,
    /// For a fan-out proposal: how many attempts (2 to 4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u8>,
    /// For a suggested todo: it would block the merge until checked.
    #[serde(default, skip_serializing_if = "is_false")]
    pub blocks_merge: bool,
}

/// One row of a thread's `transcript.jsonl`: the UI's source of truth for a thread view.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TranscriptItem {
    pub n: u64,
    pub ts: i64,
    /// `user`, `assistant`, `thinking`, `tool`, `permission`, `system`, `report`, `handoff`.
    pub kind: String,
    #[serde(default)]
    pub text: String,
    /// Tool name, for `tool` and `permission`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tool: String,
    /// Tool-use id or permission request id.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// `running`, `ok`, `error` (tool); `open`, `allowed`, `allowed_session`, `denied` (permission);
    /// `pending`, `sent`, `uncertain` (user message delivery, amendment A1).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub status: String,
    /// Compact rendering of the tool input (a command, a path).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// For a `report` that asks a choice: the question alone (the text also carries it).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub question: String,
    /// For a `report` that asks a choice: its decision card's answers (2 to 4).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<crate::report::Choice>,
    /// The option the worker recommends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended: Option<usize>,
    /// The option the user picked. A card is open while this is unset, no later user message
    /// exists and the thread is still waiting on the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picked: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LibItem {
    pub id: String,
    /// Path relative to the project's `library/` folder.
    pub path: String,
    /// `user` or `thread`.
    pub origin: String,
    #[serde(default)]
    pub thread: Option<String>,
    pub size: u64,
    pub sha256: String,
    pub added: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageRow {
    pub ts: i64,
    /// `coordinator` or `thread`.
    pub scope: String,
    #[serde(default)]
    pub thread: Option<String>,
    pub provider: String,
    pub model: String,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// This turn's cost (a checkpoint delta, never a raw cumulative). `None` if unreported.
    #[serde(default)]
    pub cost_usd: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Schedule {
    pub id: String,
    pub title: String,
    pub prompt: String,
    /// Five-field cron (`m h dom mon dow`), local time.
    pub cron: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub last_run: Option<i64>,
    #[serde(default)]
    pub next_run: Option<i64>,
}

/// A message the user queued behind the coordinator's current turn (the composer's queue mode).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HeldMessage {
    pub id: u64,
    pub text: String,
    pub ts: i64,
}

/// Live plan-limit meters from the provider's `rate_limit_event`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RateMeters {
    pub status: String,
    pub resets_at: Option<i64>,
    pub five_hour: Option<f32>,
    pub seven_day: Option<f32>,
    pub seen_at: i64,
    /// Which CLI reported it (`claude`). Limits belong to the signed-in account, not a project.
    #[serde(default)]
    pub provider: String,
    /// When each window resets (unix seconds), when reported per window.
    #[serde(default)]
    pub five_hour_resets_at: Option<i64>,
    #[serde(default)]
    pub seven_day_resets_at: Option<i64>,
}

/// What the window remembers between launches (`state.json`). Written by the hub, never by the UI thread.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UiPrefs {
    #[serde(default)]
    pub last_project: Option<String>,
    #[serde(default)]
    pub sidebar_width: f32,
    #[serde(default = "yes")]
    pub sidebar_open: bool,
    #[serde(default)]
    pub inspector_width: f32,
    #[serde(default = "yes")]
    pub inspector_open: bool,
    /// The first-project moment (the name materialising in dither) has played. It plays once.
    #[serde(default)]
    pub welcomed: bool,
}

/// App-level configuration (`config.json` in `LOOM_HOME`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub claude_bin: Option<String>,
    #[serde(default)]
    pub pi_bin: Option<String>,
    #[serde(default)]
    pub codex_bin: Option<String>,
    #[serde(default)]
    pub worktree_root: Option<String>,
    #[serde(default = "yes")]
    pub keep_awake: bool,
    #[serde(default = "default_coordinator")]
    pub default_coordinator: AgentChoice,
    #[serde(default = "default_threads")]
    pub default_threads: AgentChoice,
    /// Seconds a thread's process may sit idle before its stdin is closed.
    #[serde(default = "default_grace")]
    pub idle_grace_secs: u64,
    /// Coordinator turn timeout.
    #[serde(default = "default_coord_timeout")]
    pub coordinator_timeout_secs: u64,
    /// Optional per-call budget passed to the CLI (`--max-budget-usd`); used by smoke tests.
    #[serde(default)]
    pub max_budget_usd: Option<f64>,
    /// How long after a usage limit's reported reset a parked thread is resumed.
    #[serde(default = "default_limit_grace")]
    pub limit_grace_secs: i64,
    /// After this many seconds with no keyboard or mouse input, thread results are held and
    /// arrive as one catch-up message when the person is back. 0 turns holding off.
    #[serde(default = "default_away_after")]
    pub away_after_secs: u64,
    /// While other threads are still working, a finished thread's report waits up to this long
    /// to share one coordinator turn with theirs. A thread that needs the person never waits.
    #[serde(default = "default_report_batch")]
    pub report_batch_secs: u64,
    /// Schedules also run while Loom is closed, through a launchd agent (`loom_core::background`).
    #[serde(default)]
    pub background_schedules: bool,
}

fn default_coordinator() -> AgentChoice {
    AgentChoice { provider: "claude".into(), model: "opus".into(), effort: "low".into() }
}
fn default_threads() -> AgentChoice {
    AgentChoice { provider: "claude".into(), model: "opus".into(), effort: "medium".into() }
}
fn default_grace() -> u64 {
    120
}
fn default_coord_timeout() -> u64 {
    120
}
fn default_limit_grace() -> i64 {
    30
}
fn default_away_after() -> u64 {
    30 * 60
}
fn default_report_batch() -> u64 {
    90
}

impl Default for Config {
    fn default() -> Self {
        Config {
            claude_bin: None,
            pi_bin: None,
            codex_bin: None,
            worktree_root: None,
            keep_awake: true,
            default_coordinator: default_coordinator(),
            default_threads: default_threads(),
            idle_grace_secs: default_grace(),
            coordinator_timeout_secs: default_coord_timeout(),
            max_budget_usd: None,
            limit_grace_secs: default_limit_grace(),
            away_after_secs: default_away_after(),
            report_batch_secs: default_report_batch(),
            background_schedules: false,
        }
    }
}

/// Q2: while a fan-out group is active, its members may start while fewer than this many workers
/// run in total (app-wide). Every other thread still needs fewer than [`HARD_MAX_PARALLEL`].
pub const FANOUT_MAX_PARALLEL: usize = 4;
/// A fan-out runs this many attempts at most, and at least [`FANOUT_MIN`]; 3 is the default.
pub const FANOUT_MIN: u8 = 2;
pub const FANOUT_MAX: u8 = 4;
pub const FANOUT_DEFAULT: u8 = 3;

/// One fan-out: several attempts at one prompt, each a code thread in its own worktree, all forked
/// from one pinned commit. A row of `projects/<slug>/fanouts.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FanoutGroup {
    /// `f-001`.
    pub id: String,
    pub title: String,
    pub prompt: String,
    /// The project repository the attempts run in.
    pub repo: String,
    /// The base branch, and the one commit of it every attempt starts from (pinned at creation).
    pub base: String,
    pub base_oid: String,
    pub count: u8,
    /// Member thread ids, attempt 1 first.
    #[serde(default)]
    pub members: Vec<String>,
    /// `active` (attempts may run, the ceiling exception holds), `picked` (a winner was merged and
    /// the others archived) or `closed` (ended without a winner; the attempts stay ordinary threads).
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub winner: Option<String>,
    pub created: i64,
    #[serde(default)]
    pub updated: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<i64>,
    /// What archiving did to each loser, in words (kept worktrees say why).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub notes: BTreeMap<String, String>,
    /// Losers that were reopened as ordinary threads (never archived again by recovery).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reopened: Vec<String>,
}

impl FanoutGroup {
    pub fn is_active(&self) -> bool {
        self.status == "active"
    }
}

/// A CLI session that can be brought into a project (Q3), as the "Import session" list shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImportRow {
    /// `claude` or `pi`.
    pub provider: String,
    pub session_id: String,
    /// The CLI's own record of the session.
    pub file: String,
    /// The session's working directory.
    pub cwd: String,
    pub first_prompt: String,
    /// Unix seconds the record was last written.
    pub last_active: i64,
    #[serde(default)]
    pub branch: Option<String>,
    /// The project repository the directory belongs to.
    pub repo: String,
    /// `main checkout`, `subfolder` or `linked worktree`.
    pub place: String,
    /// The directory is not the project folder (the repository's main checkout).
    pub differs: bool,
    /// Importing resumes the CLI session itself; otherwise it is a read-only import.
    pub resumable: bool,
    /// The kind in words: "resumes the claude session" or "read-only: <why>".
    pub kind: String,
}

// ---- phase 3 lane A (Q1 handoff, Q2 fan-out, Q3 import): add above this line ----
// ----
// ---- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line ----
/// Short, filesystem-safe slug.
pub fn slugify(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            dash = false;
        } else if !out.is_empty() && !dash {
            out.push('-');
            dash = true;
        }
        if out.len() >= max {
            break;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() { "untitled".into() } else { out }
}

/// Truncate on a char boundary, appending an ellipsis when cut.
/// A thread's open decision card: its newest item is a `report` with options and no pick, with
/// nothing the user sent after it. Whether the thread still waits is the caller's check.
pub fn open_decision(items: &[TranscriptItem]) -> Option<&TranscriptItem> {
    let i = items.iter().rposition(|i| i.kind == "report")?;
    let card = &items[i];
    let answered = card.picked.is_some() || items[i + 1..].iter().any(|i| i.kind == "user");
    (!card.options.is_empty() && !answered).then_some(card)
}

pub fn clip(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_safe_and_bounded() {
        assert_eq!(slugify("Fix flaky login test!", 40), "fix-flaky-login-test");
        assert_eq!(slugify("  ../../etc/passwd ", 40), "etc-passwd");
        assert_eq!(slugify("日本語", 40), "untitled");
        assert!(slugify(&"a b ".repeat(50), 12).len() <= 12);
    }

    #[test]
    fn clip_respects_char_boundaries() {
        assert_eq!(clip("héllo wörld", 6), "héllo…");
        assert_eq!(clip("short", 10), "short");
    }

    #[test]
    fn a_project_saved_without_a_permission_mode_loads_as_accept_edits() {
        let p: Project = serde_json::from_value(serde_json::json!({
            "id":"x","slug":"x","name":"x","created":0,
            "coordinator":{"provider":"claude","model":"opus","effort":"low"},
            "threads":{"provider":"claude","model":"opus","effort":"medium"}
        }))
        .unwrap();
        assert_eq!(p.permission_mode, "acceptEdits");
    }

    #[test]
    fn parallel_cap_never_exceeds_the_hard_ceiling() {
        let mut p: Project = serde_json::from_value(serde_json::json!({
            "id":"x","slug":"x","name":"x","created":0,
            "coordinator":{"provider":"claude","model":"opus","effort":"low"},
            "threads":{"provider":"claude","model":"opus","effort":"medium"}
        }))
        .unwrap();
        assert_eq!(p.parallel_cap(), HARD_MAX_PARALLEL);
        p.max_parallel_threads = 9;
        assert_eq!(p.parallel_cap(), HARD_MAX_PARALLEL);
        p.max_parallel_threads = 0;
        assert_eq!(p.parallel_cap(), 1);
    }

    #[test]
    fn display_states_collapse_the_engine_states_into_nine() {
        use DisplayState as D;
        use ThreadState as S;
        let auto = LimitPark { since: 0, resets_at: Some(10), auto: true };
        let manual = LimitPark { since: 0, resets_at: None, auto: false };
        let cases = [
            (S::WaitingOnYou, None, D::WaitingOnYou, "Waiting on you"),
            (S::WaitingOnYou, Some(&auto), D::ParkedOnLimit { manual: false }, "Parked on limit"),
            (S::WaitingOnYou, Some(&manual), D::ParkedOnLimit { manual: true }, "Parked on limit"),
            (S::ReadyForReview, None, D::ReadyForReview, "Ready for review"),
            (S::Working, None, D::Working, "Working"),
            (S::Queued, None, D::Queued, "Queued"),
            (S::Landing, None, D::Merging, "Merging"),
            (S::Failed, None, D::Failed, "Failed"),
            (S::Stopped, None, D::Stopped, "Stopped"),
            (S::Idle, None, D::Done, "Done"),
            (S::Resolved, None, D::Done, "Done"),
        ];
        for (st, park, want, label) in cases {
            let got = D::of(st, park);
            assert_eq!(got, want, "{st:?} {park:?}");
            assert_eq!(got.label(), label);
        }
        // A park only matters while the thread is waiting: a stale park on a working thread is ignored.
        assert_eq!(D::of(S::Working, Some(&auto)), D::Working);
        // Nine names, nine group keys, none of them the engine's internal words.
        let labels: std::collections::HashSet<_> = D::ALL.iter().map(|d| d.label()).collect();
        let keys: std::collections::HashSet<_> = D::ALL.iter().map(|d| d.key()).collect();
        assert_eq!((labels.len(), keys.len()), (9, 9));
        for d in D::ALL {
            for word in ["Landing", "Idle", "Resolved", "landing", "idle", "resolved"] {
                assert!(!d.label().contains(word) && !d.key().contains(word), "{d:?}");
            }
        }
        assert_eq!(D::ALL.map(|d| d.key()), ["waiting_on_you", "failed", "ready_for_review", "parked_on_limit", "working", "queued", "merging", "stopped", "done"]);
        assert_eq!(D::ParkedOnLimit { manual: true }.rank(), 3);
    }

    #[test]
    fn a_thread_meta_maps_through_its_park() {
        let mut t: ThreadMeta = serde_json::from_value(serde_json::json!({
            "id":"t-0001","title":"x","state":"waiting_on_you","provider":"claude","native_session_id":"",
            "model":"opus","effort":"low","kind":"code","cwd":"/tmp","origin":"user","created":0,"updated":0
        }))
        .unwrap();
        assert_eq!(t.display_state(), DisplayState::WaitingOnYou);
        t.limit_park = Some(LimitPark { since: 1, resets_at: None, auto: false });
        assert_eq!(t.display_state(), DisplayState::ParkedOnLimit { manual: true });
        t.state = ThreadState::Landing;
        assert_eq!(t.display_state().label(), "Merging");
    }
}
