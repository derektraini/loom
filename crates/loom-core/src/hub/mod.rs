//! The hub: one thread that owns all project state. Commands come from the UI (or `loomctl`),
//! agent events come from reader threads, and a ticker drives timers. It is the only writer of
//! project files, so memory, thread state and the conversation never race.
//!
//! Safety contracts enforced here (amendment A1):
//! - **Persist first**: a message is on disk before anything is dispatched for it.
//! - **Idempotent dispatch**: every coordinator action has a `(event id, hop, index)` key in
//!   `dispatch.jsonl`; a key seen before is never executed again.
//! - **No automatic replay**: work whose delivery is uncertain after a crash is marked, not re-sent.
//! - **Run fencing**: each spawned process has a run number; events from a stale run are dropped.
//! - **Bounded starts**: report turns cannot start threads; each project's cap and an app-wide
//!   hard ceiling cap running workers.

mod advisor;
mod autopilot;
mod away;
mod checkpoints;
mod comments;
mod coord;
mod diagnostics;
mod maint;
mod power;

pub use maint::run_teardown_cmd_with_timeout;
mod pr;
mod principles;
mod remote;
mod review_edit;
mod routing;
mod schedule;
mod handoff;
mod steps;
mod plan;
// ----
mod checks;
mod links;
mod waits;
mod threads;
mod watchdog;
mod transient;

use coord::{DispatchRow, DispatchState};
use threads::{NewThread, expire_permission, settle_after_crash};
pub use away::{IdleProbe, system_idle};
pub use crate::clock::{Clock, ManualClock, MonoInstant, SystemClock};
pub use crate::store::{FaultFs, FaultKind, FaultRule, FsEvent, FsOp, OsFs, StagedFile, StoreFs};
use crate::checkpoint::CheckpointKind;
use crate::coordinator::prompt::Event;
use crate::library::Library;
use crate::memory::Memory;
use crate::model::*;
use crate::store::{self, Store};
use loom_engine::{AgentEvent, Cancel, Decision, Probe, Provider, Session, TurnEnd};
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub use crate::model::{Route, Target};

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub enum PermChoice {
    AllowOnce,
    AllowSession,
    /// Deny, with an optional user note passed straight back to the agent as guidance.
    Deny(Option<String>),
    /// Allow, and allow this tool for every thread of the project for calls inside the worktree.
    AllowInProject,
    /// Allow, and keep the request's narrow outside-the-worktree grant for the project. Refused
    /// for a request the scope guard always asks about.
    AllowOutside,
}

/// A permission rule of a project to take back.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub enum Revoke {
    /// One of the project's outside-the-worktree grants, by id.
    Grant(String),
    /// Stop always allowing a tool.
    AlwaysAllow(String),
    /// Remove a narrow Layer 1 permission rule by id.
    PermissionRule(String),
}

/// How a message is sent: the composers' three modes (Enter, Cmd+Enter, Option+Enter), or `Now`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum SendMode {
    /// Idle: send. Turn running: steer it (inject the message into the current turn). Where a
    /// turn cannot be steered (the coordinator's one-shot, a provider without steering) this
    /// falls back to `Queue`, and the composer's hint line says so.
    Steer,
    /// Stop the current turn, then send.
    Interrupt,
    /// Hold the message until the current turn ends, then send it. Listed and removable until then.
    Queue,
    /// A plain message from a panel button or a script, not a composer: sent or queued at once,
    /// never held, steered or interrupted.
    Now,
}

/// One change to a project's settings: each Project Settings control sends exactly one.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub enum ProjectEdit {
    Name(String),
    Icon(String),
    Goal(String),
    Coordinator(AgentChoice),
    Threads(AgentChoice),
    Advisor(AgentChoice),
    AdvisorReview(AdvisorReview),
    PermissionMode(PermissionMode),
    PermissionPolicy(crate::perm_review::PermissionPolicy),
    AddPermissionRule(crate::perm_review::PermissionRule),
    MaxParallelThreads(usize),
    RequireGoAhead(bool),
    AutoContinueOnLimit(bool),
    MemoryEnabled(bool),
    Notifications(NotifyMode),
    PullRequests(bool),
    PrLandingMode(PrLandingMode),
    SafeguardNudge(bool),
    Autopilot(bool),
    AutopilotAdvisorThreshold(crate::autopilot::AutopilotAdvisorThreshold),
    AutopilotMaxLoops(u8),
    AutopilotFixVerification(bool),
    AutopilotRebasePolicy(crate::autopilot::RebasePolicy),
    Repos(Vec<Repo>),
    Env(BTreeMap<String, String>),
    /// The `pre_tool` policy script: an absolute path to an executable file, or empty to turn
    /// it off. A path that fails [`crate::model::check_pre_tool`] refuses the edit.
    PreTool(String),
    /// The project's own worktree folder. `None` (or a blank path) goes back to the Loom folder.
    WorktreeRoot(Option<String>),
    /// Release-freeze toggle: pause starting new threads for this project.
    FreezeNewThreads(bool),
    /// Opt-in request-boundary prompt snapshots (kept strictly outside transcripts).
    PromptSnapshots(bool),
    /// Opt-in "Land in order" sequencing hint for Auto-pilot (`RebasePolicy::AtLand`).
    LandInOrder(bool),
    /// Cross-project Coordinator messaging policy (`Allowed`, `AskEveryTime`, `Off`).
    CrossProjectPolicy(CrossProjectPolicy),
    /// Replace the project's directional trusted cross-project query pairs.
    TrustedQueryPairs(Vec<TrustedQueryPair>),
    /// Settings to put back on the Loom default (their override is dropped).
    Reset(Vec<Overridable>),
}

impl ProjectEdit {
    /// The settings control the edit comes from (see [`write_key`]).
    fn key(&self) -> &'static str {
        match self {
            Self::Name(_) => "settings-name",
            Self::Goal(_) => "settings-goal",
            Self::Icon(_) => "settings-icon",
            Self::Coordinator(_) => "settings-coordinator",
            Self::Threads(_) => "settings-threads",
            Self::Advisor(_) => "settings-advisor",
            Self::AdvisorReview(_) => "settings-advisor-review",
            Self::PermissionMode(_) => "settings-permission-mode",
            Self::PermissionPolicy(_) | Self::AddPermissionRule(_) => "settings-perm-policy",
            Self::MaxParallelThreads(_) => "settings-max-parallel",
            Self::RequireGoAhead(_) => "settings-go-ahead",
            Self::AutoContinueOnLimit(_) => "settings-auto-continue",
            Self::MemoryEnabled(_) => "settings-memory-enabled",
            Self::Notifications(_) => "settings-notifications",
            Self::PullRequests(_) => "settings-pull-requests",
            Self::PrLandingMode(_) => "settings-pr-landing-mode",
            Self::SafeguardNudge(_) => "settings-safeguard-nudge",
            Self::Autopilot(_) => "settings-autopilot",
            Self::AutopilotAdvisorThreshold(_) => "settings-autopilot-threshold",
            Self::AutopilotMaxLoops(_) => "settings-autopilot-max-loops",
            Self::AutopilotFixVerification(_) => "settings-autopilot-fix-verification",
            Self::AutopilotRebasePolicy(_) => "settings-autopilot-rebase-policy",
            Self::Repos(_) => "settings-repos",
            Self::Env(_) => "settings-env",
            Self::PreTool(_) => "settings-pre-tool",
            Self::WorktreeRoot(_) => "settings-worktree-root",
            Self::FreezeNewThreads(_) => "settings-freeze-new-threads",
            Self::PromptSnapshots(_) => "settings-prompt-snapshots",
            Self::LandInOrder(_) => "settings-land-in-order",
            Self::CrossProjectPolicy(_) => "settings-cross-project-policy",
            Self::TrustedQueryPairs(_) => "settings-trusted-query-pairs",
            Self::Reset(_) => "settings-project",
        }
    }
}

/// Where the user asked to merge a thread's branch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub enum MergeTarget {
    /// Merge on GitHub via the thread's pull request (or reconcile a PR already merged there).
    /// Never silently falls back to a local merge when no open pull request exists.
    #[default]
    GitHubPr,
    /// Explicitly merge locally into the base branch (`git merge --no-ff`). Nothing is pushed.
    LocalOnly,
}

/// What the user is told when a thread they pressed something on is no longer in the project.
/// It has no title to name, and its id means nothing to the user.
pub const THREAD_GONE: &str = "That thread is no longer in this project.";

/// Memory file mutations grouped under [`Command::Memory`].
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub enum MemoryOp {
    SaveFile { file: String, text: String },
    DeleteFile { file: String },
    Undo,
}

/// Read-only cross-project Coordinator query operations grouped under [`Command::ProjectQuery`].
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub enum ProjectQueryOp {
    /// Approve (optionally trusting the directional pair) or cancel a pending Card B query.
    Respond { query_id: String, approve: bool, trust_pair: bool },
    /// Send a direct read-only follow-up question (`depth = 1`) to the same target project.
    FollowUp { target: String, question: String, reply_to: Option<String>, quote: Option<String> },
}

/// Read-only Coordinator `/btw` side-question operations grouped under [`Command::Btw`].
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub enum BtwOp {
    Ask(String),
    Cancel,
}

/// Read-only prompt-improvement operations grouped under [`Command::ImprovePrompt`].
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub enum ImproveOp {
    /// Run Felix Rieseberg's 4-question Depth prompt on `draft` (empty deepens the active task).
    Run { target: Target, draft: String },
    /// Cancel any in-flight prompt improvement for `target`.
    Cancel { target: Target },
}

/// Operations on GitHub pull requests (opt-in via `Project::pull_requests`).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub enum PrOp {
    /// Push the thread's branch and open (or push new commits to) its pull request with `gh`.
    Open { tid: String },
    /// Re-read the state of the thread's pull request from GitHub.
    Refresh { tid: String },
    /// Mark a Draft PR ready for review (gated on thread done + all safeguards settled).
    MarkReady { tid: String },
    /// Fetch an existing GitHub pull request (`#123`, `123`, or URL) into a new worktree thread.
    Checkout { repo: Option<String>, pr_ref: String, prompt: Option<String> },
}

/// Actions on an in-thread decision card (`Command::Decision`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub enum DecisionOp {
    /// Commit 1 (single-choice) or 1+ (multi-choice) option indices. Research threads and
    /// follow-up decisions resolve immediately to `Done` without another LLM turn.
    Resolve { picks: Vec<usize>, launch: crate::model::DecisionLaunchMode },
    /// Escape hatch: close the decision and mark the thread `Done` with zero spawned threads and
    /// zero extra tokens.
    CloseNone,
    /// Launch one staged follow-up option (or every remaining staged follow-up when `option` is
    /// `None`) from an already-resolved decision card.
    StartStaged { option: Option<usize> },
    /// Skip/dismiss one staged follow-up option without spawning a thread.
    DismissStaged { option: usize },
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub enum Command {
    /// Re-emit the project list and provider probes.
    Refresh,
    /// Re-probe the CLIs (the "Recheck" button).
    Recheck,
    CreateProject { name: String, goal: String, repos: Vec<PathBuf>, files: Vec<PathBuf>, explore: bool },
    OpenProject { slug: String },
    /// A message to the coordinator or to a thread.
    Send { slug: String, target: Target, text: String, mode: SendMode },
    RouteChoice { slug: String, entry: u64, choice: Route },
    StopCoordinator { slug: String },
    RestartCoordinator { slug: String },
    /// Start a thread directly, without the coordinator (manual chooser, suggestions, schedules).
    StartThread { slug: String, title: String, prompt: String, repo: Option<String> },
    /// Remove a queued message before it is sent: a thread's (transcript item `id`) or the
    /// coordinator's (held id).
    RemoveQueued { slug: String, target: Target, id: u64 },
    /// Send a thread's queued message now instead of waiting for a turn to end.
    SendQueuedNow { slug: String, tid: String, id: u64 },
    /// Diff comment operations (add, resolve/reopen, delete, send batch).
    Comment { slug: String, tid: String, op: crate::comments::CommentOp },
    /// Edit one single line on the new side of a thread's diff in its worktree (off-actor, CAS + checkpoint).
    EditDiffLine { slug: String, tid: String, path: String, line: u32, expected: String, replacement: String },
    /// Re-emit a thread's checkpoint list.
    LoadCheckpoints { slug: String, tid: String },
    /// Revert a thread to a checkpoint: its files, its chat, or both. Checkpointed first.
    Revert { slug: String, tid: String, id: u64, what: crate::checkpoint::RevertWhat },
    OpenThread { slug: String, tid: String },
    AnswerPermission { slug: String, tid: String, req: String, choice: PermChoice },
    /// Answer a thread's question card: (question text, answer) pairs, or `None` to skip it.
    AnswerQuestion { slug: String, tid: String, req: String, answers: Option<Vec<(String, String)>> },
    /// Pick option `pick` (0-based) on the decision card in transcript item `n`.
    AnswerDecision { slug: String, tid: String, n: u64, pick: usize },
    /// Resolve, close ("None · Mark done"), or launch/dismiss staged follow-ups on decision card `n`.
    Decision { slug: String, tid: String, n: u64, op: DecisionOp },
    StopThread { slug: String, tid: String },
    /// Execute the recovery nudge for a stalled thread (Stop turn or Restart agent).
    NudgeThread { slug: String, tid: String },
    ResolveThread { slug: String, tid: String },
    ReopenThread { slug: String, tid: String },
    SetThreadModel { slug: String, tid: String, model: String, effort: String },
    /// Force-stop a running thread turn and resume immediately on `model` / `effort`, preserving
    /// session history and worktree state.
    ForceStopAndSwitchThreadModel { slug: String, tid: String, model: String, effort: String },
    /// Cancel an in-flight Coordinator turn and re-run the same event immediately on `choice`.
    ForceStopAndSwitchCoordinator { slug: String, choice: AgentChoice },
    /// Switch a limit-parked pi thread to a different model/effort in place and resume it.
    SwitchParkedModel { slug: String, tid: String, model: String, effort: String },
    /// Toggle per-thread "Quiet reports": non-failure updates attach as quiet notes instead of waking the Coordinator.
    SetThreadQuiet { slug: String, tid: String, quiet: bool },
    /// Per-thread Auto-pilot opt-in/opt-out override (`None` inherits project setting).
    SetThreadAutopilot { slug: String, tid: String, autopilot: Option<bool> },
    /// Resume a paused or circuit-tripped thread's Auto-pilot (full reset or +1 retry loop).
    ResumeAutopilot { slug: String, tid: String, mode: crate::autopilot::AutopilotResume },
    /// Explicitly bundle unresolved Verification failures into one Auto-pilot fix turn from Review.
    FixVerificationWithAutopilot { slug: String, tid: String },
    /// One-click Pause all: turns off Auto-pilot for the project and clears active thread stages.
    PauseAllAutopilot { slug: String },
    /// `index: None` starts every not-yet-started item.
    StartSuggestion { slug: String, entry: u64, index: Option<usize> },
    ApplyProposal { slug: String, entry: u64, apply: bool },
    SaveInstructions { slug: String, text: String },
    UpdateProject { slug: String, edit: ProjectEdit },
    Revoke { project: String, what: Revoke },
    /// Project memory file operations (`SaveFile`, `DeleteFile`, `Undo`).
    Memory { slug: String, op: MemoryOp },
    /// Read-only Coordinator `/btw` side question (`Ask`, `Cancel`), isolated from conversation and actions.
    Btw { slug: String, op: BtwOp },
    /// Read-only prompt improvement (`Run`, `Cancel`) for Coordinator or Thread composers.
    ImprovePrompt { slug: String, op: ImproveOp },
    /// Settings > Routing Inspector operations (pause, reset model, save/undo `routing/rules.md`).
    Routing { slug: String, op: crate::routing::RoutingOp },
    AddLibrary { slug: String, paths: Vec<PathBuf>, replace: bool },
    RemoveLibrary { slug: String, id: String },
    LoadReview { slug: String, tid: String },
    /// Run an on-demand pre-land Advisor review ("Second opinion" on Review).
    RunAdvisor { slug: String, tid: String },
    Merge { slug: String, tid: String, target: MergeTarget },
    /// The user removed a land-order link (Remove link); `RestoreLink` is its Undo.
    RemoveLink { slug: String, tid: String, on: String },
    RestoreLink { slug: String, tid: String, link: crate::model::AfterLink },
    /// The user stopped waiting on a peer's answer (Stop waiting); `RestoreWait` is its Undo.
    StopWaiting { slug: String, tid: String, on: String },
    RestoreWait { slug: String, tid: String, wait: crate::model::PeerWait },
    /// GitHub pull request operations (`Open`, `Refresh`, `MarkReady`, `Checkout`).
    Pr { slug: String, op: PrOp },
    /// Two-step PR landing: hard Safeguards gate -> sign commits -> lease push -> open/mark-ready
    /// PR without merging (thread stays open in `ReadyForReview`).
    SignAndPushPr { slug: String, tid: String },
    /// Fetch `origin/<base>` and fast-forward clean local base branch(es) for this project
    /// (or one named repository when `repo` is `Some`). Never forces or touches dirty checkouts.
    SyncBase { slug: String, repo: Option<String> },
    /// Push local `<base>` to `origin/<base>` (strictly fast-forward; never force-pushes).
    PushBase { slug: String, repo: Option<String> },
    /// Duplicate an existing worktree thread from its committed HEAD into a fresh independent worktree.
    ForkThread { slug: String, tid: String, prompt: Option<String> },
    /// Open or refresh the in-place Land preview for a Ready to land thread.
    PreviewLand { slug: String, tid: String },
    /// Approve or dismiss a gated [`crate::remote::RemoteOpRecord`].
    RespondRemote { slug: String, op_id: String, approve: bool },
    /// Cross-project read-only Coordinator query operations (`Respond`, `FollowUp`).
    ProjectQuery { slug: String, op: ProjectQueryOp },
    /// Move local `<base>` to `origin/<base>` after all four D7 safety checks pass.
    MoveBaseToOrigin { slug: String, repo: String, expected_local: String, expected_remote: String },
    /// Undo a prior `MoveBaseToOrigin` using its saved backup ref, only if base still sits at `expected_current`.
    RestoreBaseBackup { slug: String, repo: String, base: String, backup_ref: String, expected_current: String },
    AskRebase { slug: String, tid: String },
    ContinueAfterLimit { slug: String, tid: String },
    /// Pick up a failed or stopped thread's session where it ended.
    ResumeThread { slug: String, tid: String },
    Pause { slug: String },
    Resume { slug: String },
    Archive { slug: String },
    Unarchive { slug: String },
    /// `skip_teardown` (Delete Anyway): a delete that removes worktrees held for a failed
    /// `teardown_cmd` goes on without running it again.
    Delete { slug: String, remove_worktrees: bool, skip_teardown: bool },
    /// Continue a thread on the other provider (`to: None`) or on `to`, in place: same thread,
    /// worktree and checkpoints, a fresh native session seeded with a handoff packet.
    Handoff { slug: String, tid: String, to: Option<String> },
    /// Dismiss an open conversation card (a handoff suggestion, or another card with a lifecycle).
    DismissCard { slug: String, entry: u64 },
    /// A read-only import: start a fresh thread seeded with a handoff packet built from it.
    ContinueImport { slug: String, tid: String },
    // ----
    /// Add a merge check to a thread's list.
    AddCheck { slug: String, tid: String, text: String },
    /// Check a merge check off or reopen it, or edit its text.
    UpdateCheck { slug: String, tid: String, id: u64, patch: crate::checks::CheckPatch },
    DeleteCheck { slug: String, tid: String, id: u64 },
    /// Put back a merge check the user deleted (the toast's Undo), as it was: done, linked, in
    /// its place. It keeps its id unless a newer check took it.
    RestoreCheck { slug: String, tid: String, check: Box<crate::checks::Check> },
    /// "Add as merge check" on a diff comment: a check linked to it. The comment stays.
    CheckFromComment { slug: String, tid: String, comment: u64 },
    /// Undo a coordinator `add_safeguards` receipt: removes the safeguards it added.
    UndoSafeguards { slug: String, entry: u64 },
    /// Tooling-note friction operations on `projects/<slug>/friction.jsonl`.
    Friction { slug: String, op: FrictionOp },
    /// Per-project Lasting Principles shelf operations (`projects/<slug>/principles.json` + `principles/*.md`).
    Principles { slug: String, op: crate::principles::PrinciplesOp },
    /// Post-failure "What was missing?" diagnostic operations (apply, undo, dismiss, optional 1-shot AI).
    Diagnostic { slug: String, op: crate::diagnostics::DiagnosticOp },
    /// Global `⌘K` palette operations (off-actor message search).
    Palette(PaletteOp),
    /// Interactive Plan sheet operation (`EditGoal`, `RefreshGoal`, `ToggleStep`, `AddStep`,
    /// `StartStep`, `PromoteLooseThread`, `ResolveLooseThread`, `ScanLooseThreads`, `Restore`).
    /// `op_id` is echoed in `UiEvent::Plan::applied_op` when the op saves a new revision.
    Plan { slug: String, op_id: u64, op: crate::plan::PlanOp },
    /// Strictly manual Ideas Constellation request for `slug` (local <10 ms signals + Effort::Medium synthesis).
    ProactiveIdeas { slug: String, mode: crate::ideas::SynthMode },
    /// Persist or undo a dismissed Ideas title in `projects/<slug>/ideas_dismissed.json` (capped at 50).
    DismissIdea { slug: String, title: String, undo: bool },
    /// Remember window layout and the open project for the next launch.
    SaveUi(Box<UiPrefs>),
    /// Answer with [`UiEvent::Idle`].
    ReportIdle,
    /// Change app-wide settings in `config.json` (Loom Settings).
    UpdateConfig(ConfigEdit),
    /// Re-read every project's usage for Loom Settings > Usage (answered by `UiEvent::UsageAll`).
    LoadUsageAll,
    /// Per-project recurring schedule operations (`Upsert`, `Delete`, `SetPaused`, `RunNow`, `UpdateGuardrails`).
    Schedule { slug: String, op: crate::schedule::ScheduleOp },
    /// IOKit `kIOMessageSystemWillSleep` hook (or deterministic test trigger): gracefully interrupt
    /// in-flight sessions and persist `SleepCheckpoint` atomically before macOS sleeps.
    SystemWillSleep,
    /// IOKit `kIOMessageSystemHasPoweredOn` hook (or deterministic test trigger): shift stall clocks,
    /// coalesce missed schedule fires, and resume sleep-paused sessions with at most one nudge.
    SystemDidWake,
}

/// Operations on a project's `friction.jsonl` tooling notes.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub enum FrictionOp {
    /// Dismiss one tooling note from `projects/<slug>/friction.jsonl`.
    Dismiss(FrictionEntry),
    /// Dismiss every tooling note from `projects/<slug>/friction.jsonl`.
    DismissAll,
    /// Put back dismissed tooling notes (the toast's Undo).
    Restore(Vec<FrictionEntry>),
}

/// Off-actor operations requested by the global `⌘K` command palette.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub enum PaletteOp {
    /// Full-text search across the open project's conversation and thread transcripts (`seq`-fenced).
    SearchMessages { slug: String, seq: u64, query: String },
}

/// One change to the app-wide settings that Loom Settings edits: each control sends exactly one.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub enum ConfigEdit {
    KeepAwake(bool),
    AwayAfterSecs(u64),
    /// `None` clears the override (find the CLI by itself).
    PiBin(Option<String>),
    /// `None` goes back to the default location.
    WorktreeRoot(Option<String>),
    /// `None` clears the explicit ToT checkout override (reverts to auto-detection).
    TotRepoPath(Option<String>),
    DefaultCoordinator(AgentChoice),
    DefaultThreads(AgentChoice),
    DefaultAdvisor(AgentChoice),
    DefaultAdvisorReview(AdvisorReview),
    DefaultPermissionMode(PermissionMode),
    DefaultMaxParallel(usize),
    DefaultRequireGoAhead(bool),
    DefaultAutoContinueOnLimit(bool),
    DefaultPullRequests(bool),
    DefaultPrLandingMode(PrLandingMode),
    DefaultSafeguardNudge(bool),
    DefaultAutopilot(bool),
    DefaultAutopilotAdvisorThreshold(crate::autopilot::AutopilotAdvisorThreshold),
    DefaultAutopilotMaxLoops(u8),
    DefaultAutopilotFixVerification(bool),
    DefaultAutopilotRebasePolicy(crate::autopilot::RebasePolicy),
    DefaultNotifications(NotifyMode),
    DefaultMemoryEnabled(bool),
    CoordinatorTimeoutSecs(u64),
    IdleGraceSecs(u64),
    LimitGraceSecs(i64),
    ReportBatchSecs(u64),
    MaxBudgetUsd(Option<f64>),
    /// Instructions for every project. Refused (left as they were) past `INSTRUCTIONS_LIMIT`.
    Instructions(String),
    /// Environment variables for every project (replaces the map).
    Env(BTreeMap<String, String>),
    Appearance(crate::model::Appearance),
    Density(crate::model::Density),
    BuildCleanup(BuildCleanup),
    ReuseBuilds(bool),
    /// Models to hide from the model pickers, and models to show again. Each one is a change
    /// to the saved list, not a new list, so two quick toggles never undo each other.
    HideModels(Vec<String>),
    ShowModels(Vec<String>),
}

impl ConfigEdit {
    /// Write the edit into `c`, cleaning the value the way Loom Settings offers it.
    pub fn apply_to(&self, c: &mut Config) {
        let path = |v: &Option<String>| v.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned);
        let choice = |v: &AgentChoice| AgentChoice { provider: crate::model::valid_provider(&v.provider), ..v.clone() };
        match self {
            Self::KeepAwake(v) => c.keep_awake = *v,
            Self::AwayAfterSecs(v) => c.away_after_secs = *v,
            Self::PiBin(v) => c.pi_bin = path(v),
            Self::WorktreeRoot(v) => c.worktree_root = path(v),
            Self::TotRepoPath(v) => c.tot_repo_path = path(v),
            Self::DefaultCoordinator(v) => c.default_coordinator = choice(v),
            Self::DefaultThreads(v) => c.default_threads = choice(v),
            Self::DefaultAdvisor(v) => c.default_advisor = choice(v),
            Self::DefaultAdvisorReview(v) => c.default_advisor_review = *v,
            Self::DefaultPermissionMode(v) => c.default_permission_mode = *v,
            Self::DefaultMaxParallel(v) => c.default_max_parallel = (*v).clamp(1, HARD_MAX_PARALLEL),
            Self::DefaultRequireGoAhead(v) => c.default_require_go_ahead = *v,
            Self::DefaultAutoContinueOnLimit(v) => c.default_auto_continue_on_limit = *v,
            Self::DefaultPullRequests(v) => c.default_pull_requests = *v,
            Self::DefaultPrLandingMode(v) => c.default_pr_landing_mode = *v,
            Self::DefaultSafeguardNudge(v) => c.default_safeguard_nudge = *v,
            Self::DefaultAutopilot(v) => c.default_autopilot = *v,
            Self::DefaultAutopilotAdvisorThreshold(v) => c.default_autopilot_advisor_threshold = *v,
            Self::DefaultAutopilotMaxLoops(v) => c.default_autopilot_max_loops = crate::autopilot::clamp_max_loops(*v),
            Self::DefaultAutopilotFixVerification(v) => c.default_autopilot_fix_verification = *v,
            Self::DefaultAutopilotRebasePolicy(v) => c.default_autopilot_rebase_policy = *v,
            Self::DefaultNotifications(v) => c.default_notifications = *v,
            Self::DefaultMemoryEnabled(v) => c.default_memory_enabled = *v,
            // Timeouts never go to zero: a zero timeout would end every turn at once.
            Self::CoordinatorTimeoutSecs(v) => c.coordinator_timeout_secs = (*v).max(10),
            Self::IdleGraceSecs(v) => c.idle_grace_secs = (*v).max(10),
            Self::LimitGraceSecs(v) => c.limit_grace_secs = (*v).max(0),
            Self::ReportBatchSecs(v) => c.report_batch_secs = *v,
            Self::MaxBudgetUsd(v) => c.max_budget_usd = v.filter(|b| b.is_finite() && *b > 0.0),
            Self::Instructions(v) => {
                if v.chars().count() <= crate::model::INSTRUCTIONS_LIMIT {
                    c.instructions.clone_from(v);
                }
            }
            Self::Env(v) => c.env = v.iter().map(|(k, v)| (k.trim().to_owned(), v.clone())).filter(|(k, _)| !k.is_empty()).collect(),
            Self::Appearance(v) => c.appearance = *v,
            Self::Density(v) => c.density = *v,
            Self::BuildCleanup(v) => c.build_cleanup = *v,
            Self::ReuseBuilds(v) => c.reuse_builds = *v,
            Self::HideModels(v) => c.hidden_models.extend(v.iter().map(|m| m.trim()).filter(|m| !m.is_empty()).map(str::to_owned)),
            Self::ShowModels(v) => c.hidden_models.retain(|h| !v.iter().any(|m| m.trim() == h)),
        }
    }
}

/// The app-wide settings that Loom Settings shows: `config.json` plus a few facts about this Mac.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AppSettings {
    pub cfg: Config,
    /// `LOOM_HOME`: where Loom keeps its data.
    pub home: PathBuf,
    /// Where thread worktrees go now (the configured folder, or the default).
    pub worktree_root: PathBuf,
    /// Where `gh` was found, or why not. `None`: not looked for (tests with injected CLIs).
    pub gh: Option<Result<PathBuf, String>>,
}

impl AppSettings {
    pub fn defaults(&self) -> Settings {
        self.cfg.project_defaults()
    }
}

/// What the hub tells the UI. Coarse on purpose: lists are small and replaced whole; only the hot
/// paths (conversation entries, transcript items, live text) are incremental.
/// Serialized (by `loomctl bridge`) as `{"ev": <variant>, "data": <payload>}`.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "ev", content = "data")]
pub enum UiEvent {
    /// Sent once at startup, before the project list.
    UiPrefs(UiPrefs),
    /// `activity`: per project slug, the Unix time of its newest coordinator entry or thread
    /// change (its creation when it has neither), for the sidebar's Recent activity order.
    /// `flags`: per project slug, the conversation entries its row reads (`ConvFlags`), so a
    /// project the user has not opened since launch ranks and reads right at once.
    Projects { active: Vec<Project>, archived: Vec<Project>, activity: BTreeMap<String, i64>, flags: BTreeMap<String, crate::model::ConvFlags> },
    Providers(Vec<Probe>),
    Project(Project),
    /// A project was created or opened: the UI should show it.
    ProjectOpened { slug: String },
    ProjectGone { slug: String },
    /// A delete that removes worktrees is held: these teardowns failed, as (thread title, error
    /// excerpt). Nothing was deleted; Delete Anyway sends the delete again without the teardown.
    DeleteBlocked { slug: String, failures: Vec<(String, String)> },
    Conversation { slug: String, entries: Vec<ConvEntry> },
    /// Append, or replace the entry with the same `n`.
    ConvEntry { slug: String, entry: ConvEntry },
    /// `stream` is the coordinator's reply so far; `stuck` is set when its replies are not getting through;
    /// `status` describes a live silent read hop (e.g. checking threads or GitHub PRs) before prose streams.
    CoordState { slug: String, busy: bool, stream: String, stuck: Option<String>, running: Option<AgentChoice>, status: Option<String> },
    /// Ephemeral state for a read-only Coordinator `/btw` side question (never persisted).
    BtwState { slug: String, busy: bool, question: String, answer: String, error: Option<String> },
    /// Ephemeral state for a read-only prompt-improvement ("Depth Slip") run (never persisted).
    ImproveState { slug: String, target: Target, original: String, state: crate::improve::ImprovePhase },
    Threads { slug: String, threads: Vec<ThreadMeta> },
    Transcript { slug: String, tid: String, items: Vec<TranscriptItem> },
    /// Append, or replace the item with the same `n`.
    TranscriptItem { slug: String, tid: String, item: TranscriptItem },
    /// Live assistant text for the turn in flight (`""` clears it).
    ThreadStream { slug: String, tid: String, text: String },
    /// Currently stalled threads in `slug` (replaces the list whenever the set changes).
    Stalls { slug: String, items: Vec<crate::stall::Stall> },
    Library { slug: String, items: Vec<LibItem>, clashes: Vec<String> },
    Memory {
        slug: String,
        index: String,
        files: Vec<(String, String)>,
        history: usize,
        /// `Some(findings)` when the off-actor deterministic lint pass completed for this
        /// snapshot; `None` on immediate actor emits so the UI keeps prior findings instead of
        /// flashing a false all-clear while lint is pending.
        lint: Option<Vec<crate::memory::MemoryLintFinding>>,
    },
    Instructions { slug: String, text: String },
    /// The coordinator's plan and when it last changed (see `crate::plan`). `applied_op` is
    /// `Some(op_id)` only when this revision was produced by that specific `Command::Plan`.
    Plan { slug: String, text: String, meta: crate::plan::PlanMeta, applied_op: Option<u64> },
    /// Inline preview proposed by `RefreshPlanGoal` before replacing `## Goal`.
    PlanGoalProposal { slug: String, proposal: Option<String>, pending: bool },
    /// Whether `ScanLooseThreads` is currently running for `slug`.
    PlanScanState { slug: String, pending: bool },
    /// Phase-1 (<10 ms local signals / ColdStart) or Phase-2 (Effort::Medium synthesis) result for Ideas Constellation.
    ProactiveIdeas {
        slug: String,
        mode: crate::ideas::SynthMode,
        pending: bool,
        signals: Vec<crate::ideas::ProjectSignal>,
        ideas: Option<Vec<ProactiveIdea>>,
        starters: Vec<crate::ideas::StarterSpark>,
        error: Option<String>,
    },
    /// Offer 1-click Undo in the Plan sheet after an automatic loose-thread prune.
    PlanUndo { slug: String, label: String, prev: String, revision: u64 },
    Usage { slug: String, rows: Vec<UsageRow> },
    Routing { slug: String, view: crate::routing::RoutingInspectorView },
    /// Active entries in `projects/<slug>/friction.jsonl` (count derived from `entries.len()`).
    Friction { slug: String, entries: Vec<FrictionEntry> },
    /// Per-project Lasting Principles shelf views + bounded static-prefix digest preview.
    Principles {
        slug: String,
        entries: Vec<crate::principles::PrincipleView>,
        digest_bytes: usize,
        digest_preview: String,
    },
    /// Result of `PrinciplesOp::SaveProjectDoc` so Settings only clears the typed draft on
    /// confirmed success and preserves it on refusal or error (Safeguard #18).
    PrincipleDocSaved {
        slug: String,
        ok: bool,
        error: Option<String>,
    },
    /// Offer 1-click surgical Undo toast after removing a Lasting Principle (Safeguard #9).
    PrinciplesUndo {
        slug: String,
        label: String,
        entry: Box<crate::principles::PrincipleEntry>,
        index: usize,
        doc_content: Option<String>,
    },
    /// Current per-thread post-failure / stall diagnostics (`tid -> ThreadDiagnostic`).
    Diagnostics {
        slug: String,
        by_thread: BTreeMap<String, crate::diagnostics::ThreadDiagnostic>,
    },
    /// Sent after a 1-click diagnostic fix is applied so the UI shows an atomic Undo toast.
    DiagnosticApplied {
        slug: String,
        tid: Option<String>,
        fix_id: String,
        toast: String,
        undo: crate::diagnostics::DiagnosticUndo,
        restore_friction: Option<FrictionEntry>,
        already_applied: bool,
        resumed: bool,
    },
    /// Every active project's usage totals and their sum (Loom Settings > Usage).
    UsageAll { rows: Vec<crate::usage::ProjectUsage>, total: crate::usage::Totals, windows: Vec<crate::usage::Window> },
    Review { slug: String, tid: String, diff: String, blocker: Option<String>, merge_cmd: String, modified_tests: Vec<String>, declared_writes: Vec<String>, verification: crate::artifacts::VerificationBundle },
    Toast(String),
    /// A desktop-notification candidate; the app decides by project setting and focus.
    Notify { slug: String, kind: NotifyKind, title: String, body: String },
    /// Something needs attention while the Overview may be closed (the dot).
    Attention { slug: String },
    /// Every thread of the project with a turn in flight and what it is doing (replaces the list).
    Activity { slug: String, items: Vec<crate::activity::ThreadActivity> },
    /// What the coordinator just did, as one sentence for the activity strip.
    CoordOutcome { slug: String, text: String },
    /// A named event on a thread worth showing on its strip chip ("Resumed after the limit reset").
    ThreadNote { slug: String, tid: String, text: String },
    /// One press of Open PR moved on: a step started or it ended (see [`crate::pr::PrProgress`]).
    PrProgress { slug: String, tid: String, progress: crate::pr::PrProgress },
    /// Standalone [`Command::SyncBase`] finished for a project's repository/repositories.
    BaseSynced { slug: String, results: Vec<(String, crate::git::BaseSync)> },
    /// Local base branches that are currently ahead of `origin/<base>` (empty when all caught up).
    BaseAhead { slug: String, repos: Vec<crate::git::BaseAhead> },
    /// Computed Coordinator Land Queue & file-overlap map for a project (empty when `< 2` PRs ready).
    LandQueue { slug: String, plan: crate::land_queue::LandQueuePlan },
    /// Standalone [`Command::PushBase`] finished for a project's repository/repositories.
    BasePushed { slug: String, results: Vec<(String, crate::git::PushBaseOutcome)> },
    /// `Move main to origin…` finished for one repository.
    BaseMoved { slug: String, repo: String, outcome: crate::git::MoveBaseOutcome },
    /// Persisted gated remote operations (`remote_ops.json`, D1) for a project (replaces the list).
    RemoteOps { slug: String, ops: Vec<crate::remote::RemoteOpRecord> },
    /// Persisted cross-project Coordinator queries (`project_queries.json`) for a project (replaces the list).
    ProjectQueries { slug: String, queries: Vec<crate::model::ProjectQueryRecord> },
    /// The app-wide settings, at startup and after each change.
    AppSettings(AppSettings),
    /// Messages queued behind the coordinator's current turn (replaces the list).
    CoordQueue { slug: String, items: Vec<HeldMessage> },
    /// A thread's checkpoints, oldest first. `files_note` says why file snapshots are unavailable
    /// for this thread, when they are; `turn_changes` carries the separate declared-write ledger.
    Checkpoints { slug: String, tid: String, items: Vec<crate::checkpoint::Checkpoint>, files_note: Option<String>, turn_changes: Vec<crate::checkpoint::TurnChangeRecord> },
    /// A thread's diff comments (replaces the list).
    Comments { slug: String, tid: String, items: Vec<crate::comments::DiffComment> },
    /// A revert was stopped before anything changed; `text` is the plain explanation. `changed`
    /// lists the files changed outside the thread when that is why (empty otherwise).
    RevertBlocked { slug: String, tid: String, text: String, changed: Vec<String> },
    // ----
    /// A thread's merge checks (replaces its list).
    Checks { slug: String, tid: String, items: Vec<crate::checks::Check> },
    /// A thread's latest pre-land Advisor review (running, done, or failed).
    AdvisorReview { slug: String, tid: String, record: crate::advisor::AdvisorRecord },
    /// Latest opt-in request-boundary prompt snapshot for a thread (when enabled).
    PromptSnapshot { slug: String, tid: String, snapshot: Option<crate::coordinator::prompt::PromptSnapshot> },
    /// Nothing is in flight or about to start: no coordinator turn or queued event, no thread
    /// queued, working or landing. A thread waiting on the user counts as quiet.
    Idle(bool),
    /// A state-changing command failed. `key` is the control that asked for it (see
    /// [`write_key`]); the UI shows `message` beside that control until it is tried again.
    WriteError { key: String, message: String },
    /// A state-changing command keyed by [`write_key`] went through.
    WriteOk { key: String },
    /// Another live Loom instance holds `<home>/hub.lock`; this hub refused to start so two hubs
    /// never contend on one `LOOM_HOME`. The UI must present a blocking error and quit cleanly.
    HubLocked { home: PathBuf, holder_pid: Option<u32> },
    /// A decision-gated thread resolved; `pivot_to` names a single auto-started follow-up thread
    /// to focus when the user is still viewing `from_tid`.
    DecisionResolved { slug: String, from_tid: String, pivot_to: Option<String>, spawned: Vec<String> },
    /// Full-text `⌘K` `Messages` search result (`seq` matches the UI's latest dispatched query).
    MessageSearch {
        slug: String,
        seq: u64,
        query: String,
        hits: Vec<crate::search::SearchHit>,
        fallback_note: Option<String>,
    },
    /// Per-project recurring schedules, guardrails, monthly spend, and recent digest entries.
    Schedules { slug: String, schedules: crate::schedule::ProjectSchedules },
}

impl Command {
    /// Project slug targeted by this command, if any (exhaustive so new commands cannot bypass
    /// Tour sandbox isolation).
    pub fn project_slug(&self) -> Option<&str> {
        match self {
            Self::Refresh | Self::Recheck | Self::CreateProject { .. } | Self::SaveUi(_) | Self::ReportIdle | Self::UpdateConfig(_) | Self::LoadUsageAll | Self::SystemWillSleep | Self::SystemDidWake => None,
            Self::Revoke { project, .. } => Some(project),
            Self::OpenProject { slug } | Self::Send { slug, .. } | Self::RouteChoice { slug, .. } | Self::StopCoordinator { slug } | Self::RestartCoordinator { slug }
            | Self::StartThread { slug, .. } | Self::RemoveQueued { slug, .. } | Self::SendQueuedNow { slug, .. } | Self::Comment { slug, .. } | Self::EditDiffLine { slug, .. }
            | Self::LoadCheckpoints { slug, .. } | Self::Revert { slug, .. } | Self::OpenThread { slug, .. } | Self::AnswerPermission { slug, .. } | Self::AnswerQuestion { slug, .. }
            | Self::AnswerDecision { slug, .. } | Self::Decision { slug, .. } | Self::StopThread { slug, .. } | Self::NudgeThread { slug, .. } | Self::ResolveThread { slug, .. } | Self::ReopenThread { slug, .. }
            | Self::SetThreadModel { slug, .. } | Self::ForceStopAndSwitchThreadModel { slug, .. } | Self::ForceStopAndSwitchCoordinator { slug, .. } | Self::SwitchParkedModel { slug, .. }
            | Self::SetThreadQuiet { slug, .. } | Self::SetThreadAutopilot { slug, .. } | Self::ResumeAutopilot { slug, .. } | Self::FixVerificationWithAutopilot { slug, .. } | Self::PauseAllAutopilot { slug }
            | Self::StartSuggestion { slug, .. } | Self::ApplyProposal { slug, .. } | Self::SaveInstructions { slug, .. } | Self::UpdateProject { slug, .. }
            | Self::Memory { slug, .. } | Self::Btw { slug, .. } | Self::ImprovePrompt { slug, .. } | Self::Routing { slug, .. } | Self::AddLibrary { slug, .. } | Self::RemoveLibrary { slug, .. }
            | Self::LoadReview { slug, .. } | Self::RunAdvisor { slug, .. } | Self::Merge { slug, .. } | Self::RemoveLink { slug, .. } | Self::RestoreLink { slug, .. }
            | Self::StopWaiting { slug, .. } | Self::RestoreWait { slug, .. } | Self::Pr { slug, .. } | Self::SignAndPushPr { slug, .. } | Self::SyncBase { slug, .. }
            | Self::PushBase { slug, .. } | Self::ForkThread { slug, .. } | Self::PreviewLand { slug, .. } | Self::RespondRemote { slug, .. } | Self::ProjectQuery { slug, .. }
            | Self::MoveBaseToOrigin { slug, .. } | Self::RestoreBaseBackup { slug, .. } | Self::AskRebase { slug, .. } | Self::ContinueAfterLimit { slug, .. }
            | Self::ResumeThread { slug, .. } | Self::Pause { slug } | Self::Resume { slug } | Self::Archive { slug } | Self::Unarchive { slug } | Self::Delete { slug, .. }
            | Self::Handoff { slug, .. } | Self::DismissCard { slug, .. } | Self::ContinueImport { slug, .. } | Self::AddCheck { slug, .. } | Self::UpdateCheck { slug, .. }
            | Self::DeleteCheck { slug, .. } | Self::RestoreCheck { slug, .. } | Self::CheckFromComment { slug, .. } | Self::UndoSafeguards { slug, .. }
            | Self::Friction { slug, .. } | Self::Principles { slug, .. } | Self::Diagnostic { slug, .. } | Self::Palette(PaletteOp::SearchMessages { slug, .. }) | Self::Plan { slug, .. } | Self::ProactiveIdeas { slug, .. } | Self::DismissIdea { slug, .. } | Self::Schedule { slug, .. } => Some(slug),
        }
    }

    /// The project of a command that starts or feeds a thread's work.
    fn feeds_thread(&self) -> Option<&str> {
        match self {
            Self::StartThread { slug, .. } | Self::ForkThread { slug, .. } | Self::Pr { slug, op: PrOp::Checkout { .. } }
            | Self::Send { slug, target: Target::Thread(_), .. } | Self::SendQueuedNow { slug, .. }
            | Self::Comment { slug, op: crate::comments::CommentOp::Send, .. } | Self::AnswerDecision { slug, .. }
            | Self::ContinueAfterLimit { slug, .. } | Self::ResumeThread { slug, .. }
            | Self::ForceStopAndSwitchThreadModel { slug, .. } | Self::ForceStopAndSwitchCoordinator { slug, .. } => Some(slug),
            Self::Refresh | Self::Recheck | Self::CreateProject { .. } | Self::OpenProject { .. } | Self::Send { target: Target::Coordinator, .. }
            | Self::RouteChoice { .. } | Self::StopCoordinator { .. } | Self::RestartCoordinator { .. } | Self::RemoveQueued { .. }
            | Self::Comment { op: crate::comments::CommentOp::Add { .. } | crate::comments::CommentOp::SetState { .. } | crate::comments::CommentOp::Delete { .. }, .. }
            | Self::EditDiffLine { .. } | Self::LoadCheckpoints { .. } | Self::Revert { .. } | Self::OpenThread { .. } | Self::AnswerPermission { .. }
            | Self::AnswerQuestion { .. } | Self::Decision { .. } | Self::StopThread { .. } | Self::NudgeThread { .. } | Self::ResolveThread { .. } | Self::ReopenThread { .. }
            | Self::SetThreadModel { .. } | Self::SwitchParkedModel { .. } | Self::SetThreadQuiet { .. } | Self::SetThreadAutopilot { .. }
            | Self::ResumeAutopilot { .. } | Self::FixVerificationWithAutopilot { .. } | Self::PauseAllAutopilot { .. } | Self::StartSuggestion { .. } | Self::ApplyProposal { .. }
            | Self::SaveInstructions { .. } | Self::UpdateProject { .. } | Self::Memory { .. } | Self::Btw { .. } | Self::ImprovePrompt { .. } | Self::Routing { .. }
            | Self::AddLibrary { .. } | Self::RemoveLibrary { .. } | Self::LoadReview { .. } | Self::RunAdvisor { .. } | Self::Merge { .. }
            | Self::RemoveLink { .. } | Self::RestoreLink { .. } | Self::StopWaiting { .. } | Self::RestoreWait { .. }
            | Self::Pr { op: PrOp::Open { .. } | PrOp::Refresh { .. } | PrOp::MarkReady { .. }, .. } | Self::SignAndPushPr { .. }
            | Self::SyncBase { .. } | Self::PushBase { .. } | Self::PreviewLand { .. } | Self::RespondRemote { .. } | Self::ProjectQuery { .. } | Self::MoveBaseToOrigin { .. }
            | Self::RestoreBaseBackup { .. } | Self::AskRebase { .. } | Self::Pause { .. } | Self::Resume { .. } | Self::Archive { .. } | Self::Unarchive { .. }
            | Self::Delete { .. } | Self::Handoff { .. } | Self::DismissCard { .. } | Self::ContinueImport { .. } | Self::AddCheck { .. } | Self::UpdateCheck { .. }
            | Self::DeleteCheck { .. } | Self::RestoreCheck { .. } | Self::CheckFromComment { .. } | Self::UndoSafeguards { .. } | Self::Friction { .. } | Self::Principles { .. } | Self::Diagnostic { .. }
            | Self::Palette(_) | Self::Plan { .. } | Self::ProactiveIdeas { .. } | Self::DismissIdea { .. } | Self::Revoke { .. } | Self::SaveUi(_) | Self::ReportIdle | Self::UpdateConfig(_) | Self::LoadUsageAll | Self::Schedule { .. } | Self::SystemWillSleep | Self::SystemDidWake => None,
        }
    }
}

/// The control a state-changing command comes from, as the hub reports its outcome in
/// [`UiEvent::WriteError`] / [`UiEvent::WriteOk`]. `None` for commands that are not reported.
pub fn write_key(cmd: &Command) -> Option<String> {
    match cmd {
        Command::UpdateProject { edit, .. } => Some(edit.key().to_owned()),
        Command::SaveInstructions { .. } => Some("settings-instructions".to_owned()),
        Command::Memory { op: MemoryOp::SaveFile { .. }, .. } => Some("settings-memory".to_owned()),
        Command::Routing { op: crate::routing::RoutingOp::SaveRules(_), .. } => Some("settings-routing-rules".to_owned()),
        Command::StopThread { .. } => Some("thread-stop".to_owned()),
        Command::ResolveThread { .. } => Some("thread-resolve".to_owned()),
        Command::AnswerPermission { req, .. } => Some(format!("perm:{req}")),
        Command::UpdateCheck { tid, id, .. } => Some(check_write_key(tid, *id)),
        Command::EditDiffLine { .. } => Some(review_edit::NIT_EDIT_KEY.to_owned()),
        Command::Refresh | Command::Recheck | Command::CreateProject { .. } | Command::OpenProject { .. } | Command::Send { .. }
        | Command::RouteChoice { .. } | Command::StopCoordinator { .. } | Command::RestartCoordinator { .. } | Command::StartThread { .. }
        | Command::RemoveQueued { .. } | Command::SendQueuedNow { .. } | Command::Comment { .. } | Command::LoadCheckpoints { .. }
        | Command::Revert { .. } | Command::OpenThread { .. } | Command::AnswerQuestion { .. } | Command::AnswerDecision { .. } | Command::Decision { .. }
        | Command::NudgeThread { .. } | Command::ReopenThread { .. } | Command::SetThreadModel { .. } | Command::ForceStopAndSwitchThreadModel { .. }
        | Command::ForceStopAndSwitchCoordinator { .. } | Command::SwitchParkedModel { .. } | Command::SetThreadQuiet { .. } | Command::SetThreadAutopilot { .. }
        | Command::ResumeAutopilot { .. } | Command::FixVerificationWithAutopilot { .. } | Command::PauseAllAutopilot { .. } | Command::StartSuggestion { .. } | Command::ApplyProposal { .. }
        | Command::Memory { op: MemoryOp::DeleteFile { .. } | MemoryOp::Undo, .. } | Command::Btw { .. } | Command::ImprovePrompt { .. }
        | Command::Routing { op: crate::routing::RoutingOp::SetPaused(_) | crate::routing::RoutingOp::ResetModel { .. } | crate::routing::RoutingOp::UndoRules | crate::routing::RoutingOp::UndoProposal { .. } | crate::routing::RoutingOp::ClearModelBackoff { .. }, .. }
        | Command::AddLibrary { .. } | Command::RemoveLibrary { .. } | Command::LoadReview { .. } | Command::RunAdvisor { .. } | Command::Merge { .. }
        | Command::RemoveLink { .. } | Command::RestoreLink { .. } | Command::StopWaiting { .. } | Command::RestoreWait { .. } | Command::Pr { .. }
        | Command::SignAndPushPr { .. } | Command::SyncBase { .. } | Command::PushBase { .. } | Command::ForkThread { .. } | Command::PreviewLand { .. }
        | Command::RespondRemote { .. } | Command::ProjectQuery { .. } | Command::MoveBaseToOrigin { .. } | Command::RestoreBaseBackup { .. } | Command::AskRebase { .. }
        | Command::ContinueAfterLimit { .. } | Command::ResumeThread { .. } | Command::Pause { .. } | Command::Resume { .. } | Command::Archive { .. }
        | Command::Unarchive { .. } | Command::Delete { .. } | Command::Handoff { .. } | Command::DismissCard { .. } | Command::ContinueImport { .. }
        | Command::AddCheck { .. } | Command::DeleteCheck { .. } | Command::RestoreCheck { .. } | Command::CheckFromComment { .. }
        | Command::UndoSafeguards { .. } | Command::Friction { .. } | Command::Principles { .. } | Command::Diagnostic { .. } | Command::Palette(_) | Command::Plan { .. } | Command::ProactiveIdeas { .. } | Command::DismissIdea { .. } | Command::Revoke { .. }
        | Command::SaveUi(_) | Command::ReportIdle | Command::UpdateConfig(_) | Command::LoadUsageAll | Command::SystemWillSleep | Command::SystemDidWake => None,
        Command::Schedule { .. } => Some("overview-scheduled".to_owned()),
    }
}

/// The write key of one merge check's box, so a tick shown at once can be put back when its
/// save fails ([`UiEvent::WriteError`]).
pub fn check_write_key(tid: &str, id: u64) -> String {
    format!("check:{tid}:{id}")
}

pub(crate) struct RebaseFetched {
    pub slug: String,
    pub tid: String,
    pub base: String,
    pub target: String,
    pub fetch_note: Option<String>,
    pub autopilot: bool,
    pub extra_prompt: Option<String>,
}

/// Pre-Land host-rebase phase passed into `Hub::proceed_merge`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LandRebaseState {
    /// Initial `Command::Merge`: run host-side clean rebase first if needed.
    Check,
    /// Host rebase already ran and reported `AlreadyUpToDate`: proceed straight to Land without
    /// re-spawning host rebase or force-pushing unpushed commits.
    UpToDate,
    /// Host rebase just rebased commits cleanly onto the latest base: proceed straight to Land
    /// and allow lease-pushing the newly rebased HEAD to the PR.
    Rebased,
}

/// Why a host-side clean rebase fast-path was started off the hub thread.
#[derive(Clone, Debug)]
pub(crate) enum HostRebasePurpose {
    /// Pre-Land rebase right before `Command::Merge { target }`.
    Merge(MergeTarget),
    /// Pre-Land rebase right before `Command::SignAndPushPr`.
    SignAndPushPr,
    /// Explicit `Command::AskRebase` or Auto-pilot `AskRebase` fast-path.
    AskRebase { autopilot: bool, extra_prompt: Option<String> },
}

pub(crate) struct HostRebaseDone {
    pub slug: String,
    pub tid: String,
    pub base: String,
    pub purpose: HostRebasePurpose,
    pub duration_ms: u64,
    pub outcome: crate::git::HostRebaseOutcome,
}

pub(crate) enum HubMsg {
    Cmd(Command),
    /// Stop the loop (`HubHandle::shutdown`).
    Shutdown,
    Agent { slug: String, tid: String, run: u64, ev: AgentEvent },
    Coord { slug: String, epoch: u64, ev: AgentEvent },
    CoordSpawned { slug: String, epoch: u64, cancel: Arc<dyn Cancel> },
    CoordDone { slug: String, epoch: u64, result: Result<TurnEnd, String> },
    BtwSpawned { slug: String, epoch: u64, cancel: Arc<dyn Cancel> },
    BtwEvent { slug: String, epoch: u64, ev: AgentEvent },
    BtwDone { slug: String, epoch: u64, result: Result<TurnEnd, String> },
    ImproveSpawned { slug: String, target: Target, epoch: u64, cancel: Arc<dyn Cancel> },
    ImproveEvent { slug: String, target: Target, epoch: u64, ev: AgentEvent },
    ImproveDone { slug: String, target: Target, epoch: u64, result: Result<TurnEnd, String> },
    /// Cross-project read-only oneshot spawned (`cancel` handle) / finished.
    ProjectQuerySpawned { slug: String, query_id: String, epoch: u64, cancel: Arc<dyn Cancel> },
    ProjectQueryDone { slug: String, query_id: String, epoch: u64, result: Result<TurnEnd, String> },
    /// Off-thread read-only GitHub queries for a coordinator read batch finished (`epoch` fences
    /// stopped/restarted coordinator turns).
    CoordReadBatchDone {
        slug: String,
        epoch: u64,
        results: Vec<(usize, String, String)>,
    },
    /// What preparing a thread's workspace did: the pinned base of a new worktree (the hub, not
    /// the worker thread, persists it) and whether its build folder started from a seed.
    Prepared { slug: String, tid: String, result: Result<threads::Prepared, String> },
    Merged { slug: String, tid: String, result: Result<crate::git::MergeOutcome, String>, unsigned: usize },
    /// Merge on a thread with an open PR finished on GitHub (see `crate::pr::merge_remote`).
    PrMerged { slug: String, tid: String, result: Result<crate::pr::RemoteMerge, crate::pr::MergeRemoteErr> },
    /// Merge on a thread with no open PR, pull requests on, finished: GitHub was asked about the
    /// branch first (see `crate::pr::merge_checked`).
    MergeChecked { slug: String, tid: String, result: Result<crate::pr::Checked, String> },
    /// Open PR, Sign & push PR, or a PR refresh finished (`opened`: it was a push/open/ready, not a refresh).
    PrDone { slug: String, tid: String, opened: bool, result: Result<crate::pr::OpenOutcome, crate::pr::OpenErr> },
    /// Off-actor `loom-pr-checkout` finished fetching and creating a worktree for a GitHub PR.
    PrCheckedOut {
        slug: String,
        repo_name: String,
        tid: String,
        pr_number: u64,
        prompt: Option<String>,
        result: Result<Box<pr::PrCheckoutWorkerResult>, String>,
    },
    /// An Open PR or Land/Merge step moved on (Signing, Pushing, Opening, CheckingMergeable, Merging).
    PrProgress { slug: String, tid: String, progress: crate::pr::PrProgress },
    /// Remote merge is waiting on GitHub while `mergeable == UNKNOWN`.
    PrWaiting { slug: String, tid: String, number: u64 },
    /// Pre-rebase fetch finished; deliver the rebase request to the thread.
    RebaseFetched(RebaseFetched),
    /// Host-side clean rebase fast-path finished off the hub thread.
    HostRebaseDone(HostRebaseDone),
    /// Standalone [`Command::SyncBase`] finished off the hub thread.
    BaseSynced { slug: String, results: Vec<(String, crate::git::BaseSync)> },
    /// Standalone [`Command::PushBase`] finished off the hub thread.
    BasePushed { slug: String, results: Vec<(String, crate::git::PushBaseOutcome)> },
    /// Background local-ahead base check finished off the hub thread (`seq` fences stale runs).
    BaseAhead { slug: String, seq: u64, repos: Vec<crate::git::BaseAhead> },
    /// Background Land Queue file-overlap computation finished (`seq` fences stale runs).
    LandQueueComputed { slug: String, seq: u64, plan: crate::land_queue::LandQueuePlan },
    /// `Move main to origin…` finished off the hub thread.
    BaseMoved { slug: String, repo: String, outcome: crate::git::MoveBaseOutcome },
    /// Undo of `Move main to origin…` finished off the hub thread.
    BaseRestored { slug: String, repo: String, base: String, result: Result<(), String> },
    /// Off-thread remote op preview finished.
    RemotePreview { slug: String, result: Result<Box<crate::remote::RemoteOpRecord>, String>, post_card: bool },
    /// Off-thread approved remote op execution finished.
    RemoteDone { slug: String, op_id: String, outcome: remote::RemoteExecOutcome },
    /// Background memory curation finished.
    Curated {
        slug: String,
        inbox_taken: usize,
        candidate_titles: HashSet<String>,
        result: Result<TurnEnd, String>,
    },
    /// Off-actor deterministic lint finished for `emit_memory` / `open_project`.
    MemoryLintReady {
        slug: String,
        seq: u64,
        lint: Vec<crate::memory::MemoryLintFinding>,
    },
    /// The handoff summary one-shot answered; `n` is the handoff item it belongs to.
    HandoffSummary { slug: String, tid: String, n: u64, result: Result<TurnEnd, String> },
    /// The `RefreshPlanGoal` one-shot answered with a proposed Goal paragraph.
    PlanGoalRefreshed { slug: String, result: Result<TurnEnd, String> },
    /// The `ScanLooseThreads` one-shot answered with recalled loose ideas.
    PlanLooseScanned { slug: String, result: Result<TurnEnd, String> },
    /// The manual `ProactiveIdeas` Effort::Medium one-shot answered.
    ProactiveIdeasDone {
        slug: String,
        seq: u64,
        mode: crate::ideas::SynthMode,
        signals: Vec<crate::ideas::ProjectSignal>,
        result: Result<TurnEnd, String>,
    },
    /// The optional 1-shot AI post-failure diagnostic answered.
    DiagnosticAiDone {
        slug: String,
        tid: String,
        seq: u64,
        failure_sig: String,
        elapsed_ms: u64,
        result: Result<TurnEnd, String>,
    },
    /// An async pre-land Advisor review one-shot finished (`seq` fences cancelled runs).
    AdvisorDone {
        slug: String,
        tid: String,
        seq: u64,
        base_oid: Option<String>,
        patch_id: Option<String>,
        /// Repository rule files the packet carried.
        rules: Vec<String>,
        result: Result<TurnEnd, String>,
    },
    /// A Layer 2 tool-free permission reviewer one-shot finished (`seq` fences stale runs).
    PermReviewDone { slug: String, tid: String, req: String, seq: u64, duration_ms: u64, result: Result<TurnEnd, String> },
    // ----
    /// The hourly build-folder sweep finished off the hub thread (`crate::builds::sweep`).
    BuildsSwept(crate::builds::SweepReport),
    /// Background CLI probing (`gh`, `pi`) finished off the hub thread.
    ProbesDone {
        gh_found: Option<Result<PathBuf, String>>,
        providers: Vec<(String, Arc<dyn Provider>)>,
        probes: Vec<Probe>,
        emit_settings: bool,
    },
    /// Off-actor `Hub::load_review` git computation finished (`seq` fences superseded requests).
    ReviewLoaded { slug: String, tid: String, seq: u64, orig_base_oid: Option<String>, data: maint::ReviewData },
    /// Off-actor `⌘K` `Messages` search finished (`job_seq` fences superseded queries).
    SearchMessagesDone {
        slug: String,
        ui_seq: u64,
        job_seq: u64,
        query: String,
        result: crate::search::SearchResult,
    },
    /// Off-actor 1-line inline nit edit finished writing to the thread's worktree.
    DiffLineEdited { slug: String, tid: String, path: String, line: u32, result: Result<(), String> },
    /// One or more off-actor turn checkpoints finished on `loom-checkpoint` and are ready to drain.
    CheckpointReady,
    /// Off-actor `Hub::delete` finished tearing down and removing worktrees and project files.
    ProjectDeleted { slug: String, toasts: Vec<String> },
    /// The `teardown_cmd`s of a delete that removes worktrees finished: `failures` are
    /// (thread title, error excerpt); `dirty` are the threads whose worktrees held changes before.
    TeardownChecked { slug: String, failures: Vec<(String, String)>, left: HashMap<String, String> },
    SessionClosed { pgid: i32 },
    SystemWillSleep(Option<Sender<()>>),
    SystemDidWake,
    Tick,
    QueryBackgroundWork(Sender<bool>),
}

pub type Sink = Box<dyn Fn(UiEvent) + Send>;

pub struct HubOptions {
    pub home: PathBuf,
    pub sink: Sink,
    /// Wall + monotonic clock; defaults to [`SystemClock`]. Tests inject [`ManualClock`].
    pub clock: Option<Arc<dyn Clock>>,
    /// Store filesystem backend; defaults to [`OsFs`]. Tests inject [`FaultFs`] for EIO faults.
    pub fs: Option<Arc<dyn StoreFs>>,
    /// Providers to use instead of resolving the real CLIs (tests).
    pub providers: Option<Vec<Arc<dyn Provider>>>,
    /// Ticker period. 100 ms in the app; [`Duration::ZERO`] disables the background ticker thread
    /// so tests can drive [`HubHandle::tick`] deterministically.
    pub tick: Duration,
    /// Seconds since the person's last input (the app passes [`system_idle`]). Without it nobody
    /// is ever away and thread results are never held.
    pub idle: Option<IdleProbe>,
    /// Acquire `<home>/hub.lock` exclusively before starting, polling up to `lock_wait` while a
    /// previous instance finishes shutting down, and refusing via `UiEvent::HubLocked` if another
    /// live Loom still owns the store. False in isolated multi-hub tests.
    pub exclusive: bool,
    /// How long an exclusive hub polls `<home>/hub.lock` before refusing startup.
    pub lock_wait: Duration,
    /// Override for the `gh` binary used by Open PR / Refresh PR (tests). Avoids mutating
    /// process-wide `LOOM_GH_BIN` across concurrent tests.
    pub gh_bin: Option<PathBuf>,
    /// Override for `/usr/bin/caffeinate` used by keep-awake (tests).
    pub caffeinate_bin: Option<PathBuf>,
    /// How long a thread result waits for others before the coordinator gets it. 2 s in the app;
    /// driven tests shorten it.
    pub report_debounce: Duration,
    /// Timeout for bounded `git fetch` operations (`prepare`, `AskRebase`, `SyncBase`).
    pub fetch_timeout: Duration,
    /// Backoff delays between `gh pr view` polls when GitHub reports `mergeable = UNKNOWN`.
    pub mergeable_poll_delays: Vec<Duration>,
    /// Register an OS IOKit sleep/wake observer (real desktop launches only; false in tests).
    pub power_monitor: bool,
    /// Delay after `SystemDidWake` before resuming paused sessions so Wi-Fi/TLS can reconnect.
    pub wake_backoff: Duration,
}

impl HubOptions {
    pub fn new(home: impl Into<PathBuf>, sink: Sink) -> HubOptions {
        HubOptions {
            home: home.into(),
            sink,
            clock: None,
            fs: None,
            providers: None,
            tick: Duration::from_millis(100),
            idle: None,
            exclusive: true,
            lock_wait: Duration::from_secs(5),
            gh_bin: None,
            caffeinate_bin: None,
            report_debounce: Duration::from_secs(2),
            fetch_timeout: crate::git::FETCH_TIMEOUT,
            mergeable_poll_delays: crate::pr::MERGEABLE_POLL_DELAYS.to_vec(),
            power_monitor: false,
            wake_backoff: Duration::ZERO,
        }
    }
}

#[derive(Clone)]
pub struct HubHandle {
    tx: Sender<HubMsg>,
    join: Arc<Mutex<Option<std::thread::JoinHandle<()>>>>,
}

impl HubHandle {
    pub fn send(&self, cmd: Command) {
        let _ = self.tx.send(HubMsg::Cmd(cmd));
    }
    /// [`Self::send`], saying when the hub is gone and the command went nowhere.
    pub fn try_send(&self, cmd: Command) -> Result<(), String> {
        self.tx.send(HubMsg::Cmd(cmd)).map_err(|_| "Loom's background process has stopped, so this was not saved. Quit and reopen Loom.".to_owned())
    }
    /// Enqueue one `Hub::tick` on the actor's FIFO channel (for deterministic timer tests).
    pub fn tick(&self) {
        let _ = self.tx.send(HubMsg::Tick);
    }
    /// Query whether off-actor background work is in flight on the hub actor (deterministic tests).
    pub fn has_background_work(&self) -> bool {
        let (tx, rx) = mpsc::channel();
        self.tx.send(HubMsg::QueryBackgroundWork(tx)).is_ok() && rx.recv().unwrap_or(false)
    }
    /// A handle whose hub has already gone: every send fails (tests).
    pub fn detached() -> HubHandle {
        let (tx, _) = mpsc::channel::<HubMsg>();
        HubHandle { tx, join: Arc::new(Mutex::new(None)) }
    }
    /// Stop every child process and wait for the hub thread to finish.
    pub fn shutdown(&self) {
        let _ = self.tx.send(HubMsg::Shutdown);
        if let Some(j) = self.join.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = j.join();
        }
    }
}

pub fn spawn(opts: HubOptions) -> HubHandle {
    let (tx, rx) = mpsc::channel::<HubMsg>();
    let period = opts.tick;
    if !period.is_zero() {
        let tick_tx = tx.clone();
        if let Err(e) = std::thread::Builder::new().name("loom-tick".into()).spawn(move || {
            while tick_tx.send(HubMsg::Tick).is_ok() {
                std::thread::sleep(period);
            }
        }) {
            eprintln!("loom-hub: failed to spawn ticker thread: {e}");
        }
    }
    let hub_tx = tx.clone();
    let join = std::thread::Builder::new()
        .name("loom-hub".into())
        .spawn(move || {
            let _lock = if opts.exclusive {
                match crate::store::HubLock::acquire_briefly(&opts.home, opts.lock_wait) {
                    crate::store::HubLockAcquire::Acquired(lock) => Some(lock),
                    crate::store::HubLockAcquire::Held(holder) => {
                        (opts.sink)(UiEvent::HubLocked {
                            home: opts.home.clone(),
                            holder_pid: holder,
                        });
                        return;
                    }
                    crate::store::HubLockAcquire::Unavailable => None,
                }
            } else {
                None
            };
            let mut hub = Hub::new(opts, hub_tx);
            hub.startup();
            hub.run(rx);
        })
        .inspect_err(|e| eprintln!("loom-hub: failed to spawn hub thread: {e}"))
        .ok();
    HubHandle { tx, join: Arc::new(Mutex::new(join)) }
}

/// Throttled assistant text stream buffer for a live worker.
pub(crate) struct StreamBuf {
    pub text: String,
    pub dirty: bool,
    pub last_emit: MonoInstant,
}

impl StreamBuf {
    pub fn new(now: MonoInstant) -> Self {
        Self { text: String::new(), dirty: false, last_emit: now }
    }
}

/// A running (or being-prepared) worker process for one thread.
pub(crate) struct Live {
    pub session: Option<Box<dyn Session>>,
    pub run: u64,
    pub pgid: i32,
    pub in_turn: bool,
    pub idle_since: Option<MonoInstant>,
    /// Assistant text of the message being streamed.
    pub stream: StreamBuf,
    /// Open permission requests by request id: the tool asked for.
    pub rules: HashMap<String, String>,
    /// Where each open permission request reaches (the static scope guard), by request id.
    pub scopes: HashMap<String, crate::scope::ScopeReach>,
    pub stderr_tail: VecDeque<String>,
    /// The worktree is still being created; messages wait in `ThreadRt::outbox`.
    pub preparing: bool,
    /// Turns the process still owes: +1 per delivered message, -1 per ended turn. claude runs a
    /// message that arrives mid-turn as its own turn afterwards, so the first `TurnEnded` is not
    /// the end of the work and the worker slot is held until this reaches zero.
    pub pending_turns: u32,
    /// When the last turn ended with turns still owed (a bounded wait for the next to start).
    pub gap_since: Option<MonoInstant>,
    /// Transcript numbers of messages written mid-turn that the provider has not taken yet.
    pub steering: VecDeque<u64>,
    /// The current action in plain words, when it became current, when the turn started and when
    /// the last event of any kind arrived (unix seconds): the activity strip's source.
    pub action: String,
    pub action_since: i64,
    pub turn_started: i64,
    /// Monotonic start timestamp of the active turn for `UsageRow.duration_ms`.
    pub turn_started_mono: Option<MonoInstant>,
    pub last_event: i64,
    /// Set when Stop sent the protocol interrupt. A turn still running after this is past is
    /// ended by killing the process group: a worker hung in a tool call may never answer.
    pub stop_deadline: Option<MonoInstant>,
    /// Last forward-progress timestamp (unix seconds); API retries and Raw events do not move it.
    pub progress_at: i64,
    /// Active upstream API retry status (`status` is `None` when the CLI named none), cleared on progress.
    pub api_retry: Option<crate::stall::ApiRetry>,
    /// In-flight shell calls (for wait-command heuristics so deliberate waits aren't called stalls).
    pub running: Vec<crate::stall::RunningCall>,
    /// Explicit planned wait announced via ```` ```loom-wait ```` (cleared on new message or turn end).
    pub planned_wait: Option<crate::stall::PlannedWait>,
    /// Extra directories this thread may read without prompting (library, memory, attachments,
    /// other project repos).
    pub read_roots: Vec<PathBuf>,
    /// Extra directories this thread may write without prompting (its own `outbox/`).
    pub write_roots: Vec<PathBuf>,
    /// Thinking level last requested for this live Pi session, to detect Pi clamping it.
    pub requested_effort: Option<String>,
    /// USD this process has spent, summed from usage deltas: what the pi worker extension counts
    /// against `LOOM_MAX_BUDGET_USD` (it restarts at zero with each process).
    pub session_cost_usd: f64,
    /// Monotonic start timestamps of in-flight tool calls (by tool call id) for `ToolCall.duration_ms`.
    pub tool_started_at: HashMap<String, MonoInstant>,
    /// Stops a worker repeating one tool call; cleared at each turn start and end.
    pub loop_guard: crate::autopilot::LoopGuard,
    /// Tool calls denied in the current turn; three of them trip Auto-pilot (`Hub::note_denial`).
    pub denials: crate::autopilot::DenialBreaker,
    /// In-flight `Write`/`Edit` tool calls mapped by tool call id to normalized relative paths.
    pub pending_writes: HashMap<String, String>,
    /// Deduplicated normalized paths of succeeded `Write`/`Edit` tool calls in the active turn.
    pub turn_declared_writes: Vec<String>,
    /// Count of unique declared writes beyond [`crate::checkpoint::MAX_DECLARED_WRITES_PER_TURN`].
    pub turn_declared_omitted: u32,
    /// In-flight Layer 2 AI permission reviews by request id.
    pub perm_reviews: HashMap<String, threads::PendingPermReview>,
    pub perm_review_seq: u64,
}

/// How long a worker has to end its turn after a Stop before Loom kills its process group.
pub(crate) const STOP_GRACE: Duration = Duration::from_secs(5);

impl Live {
    pub fn active_perm_review(&self) -> Option<(i64, String)> {
        self.perm_reviews.values().min_by_key(|r| r.started_unix).map(|r| (r.started_unix, r.label.clone()))
    }
    pub fn cancel_perm_reviews(&mut self) {
        for (_, r) in self.perm_reviews.drain() {
            r.cancel();
        }
    }
    /// Name the current action; the time only moves when the words change.
    pub fn set_action(&mut self, action: &str, now: i64) {
        if self.action != action {
            self.action = action.to_owned();
            self.action_since = now;
        }
    }
    /// Does this thread occupy one of the worker slots?
    pub fn holds_slot(&self) -> bool {
        self.in_turn || self.preparing || self.pending_turns > 0
    }
}

/// Where a coordinator event came from. It is inherited by repair and digest hops, and decides
/// whether a `start_thread` may run without the user's go-ahead (bounded starts).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    User,
    /// Thread reports, first-run exploration: the app, not the user, asked for this turn.
    App,
}

/// Whether a thread's transcript JSONL has been loaded into memory.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum TranscriptLoad {
    #[default]
    Unloaded,
    Loaded,
}

/// Per-turn pipeline telemetry staged before sending a prompt and consumed when the turn ends.
#[derive(Clone, Debug, Default)]
pub(crate) struct TurnTelemetry {
    pub phase: Option<TurnPhase>,
    pub trigger: Option<String>,
    pub findings_before: Option<u32>,
    pub last_duration_ms: u64,
    pub last_cost_usd: Option<f64>,
    pub budget_parked: Option<(f64, f64)>,
    /// Incremental USD already booked into `ProjectSchedules` from mid-turn `CostProgress` events
    /// (keeps `t.cost_checkpoint_usd` untouched until `TurnEnded` so `usage.jsonl` logs full turn cost once).
    pub mid_turn_cost_booked: f64,
}

/// How a loaded thread's `transcript.jsonl` differs from its items.
#[derive(Default)]
pub(crate) struct TranscriptFile {
    /// The file misses something `items` has: a write failed. The next edit writes it whole.
    pub unsaved: bool,
    /// Bytes of replacement rows appended since the file was last written whole.
    pub superseding: u64,
    /// Size of the file when it was last written whole (0: not since it was loaded).
    pub whole_len: u64,
}

/// Per-thread runtime state that is not persisted in `thread.json`.
#[derive(Default)]
pub(crate) struct ThreadRt {
    pub items: Vec<TranscriptItem>,
    pub load_state: TranscriptLoad,
    pub file: TranscriptFile,
    /// Messages accepted (and persisted as `pending`) but not yet delivered: `(transcript n, text)`.
    pub outbox: VecDeque<(u64, String)>,
    /// Messages queued by the user until the current turn ends (persisted as `queued`).
    pub held: VecDeque<(u64, String)>,
    /// The turn in flight was interrupted to send what is in the outbox.
    pub after_interrupt: bool,
    /// How deep in a thread-to-thread chain the latest message to this thread was: 0 when the
    /// user or the coordinator sent it. Caps ping-pong between threads (not persisted).
    pub peer_hops: u8,
    /// The coordinator's last message to this thread, until the turn that answers it ends.
    pub coord_message: Option<String>,
    /// The last turn ended with a question for the user (`needs_input`): the thread keeps its
    /// worker slot while it waits, so the answer resumes it at once. Not persisted: after a
    /// restart an old question holds no slot (see `Hub::awaits_answer`).
    pub awaiting_answer: bool,
    /// Pipeline phase/trigger/findings telemetry for the active or next worker turn.
    pub telemetry: TurnTelemetry,
}

impl ThreadRt {
    pub fn is_loaded(&self) -> bool {
        self.load_state == TranscriptLoad::Loaded
    }
}

pub(crate) struct QueuedEvent {
    pub seq: u64,
    pub event: Event,
    /// Stable id for idempotency keys: the user message id, or `r-<seq>` for app-generated events.
    pub id: String,
    pub hop: u8,
    pub attempt: u8,
    pub origin: Origin,
    /// Memory candidates this event carries from the inbox; dropped from it once the turn succeeds.
    pub inbox_taken: usize,
    /// Leading inbox rows owned by an in-flight dreaming snapshot when this event peeked urgent
    /// candidates; decremented if the dreaming pass commits and drops its prefix first.
    pub inbox_skip: usize,
    /// Pending friction entries this catch-up carries; removed by value from
    /// `CheckIn::pending_friction` once the turn succeeds (immune to cap front-trims).
    pub friction_taken: Vec<FrictionEntry>,
    /// Failure signatures carried by this report turn; stamped into `CheckIn::told` only on success.
    pub told_taken: Vec<String>,
    /// Optional repair hint attached when retrying a non-UserMessage event after `BadEnvelope`.
    pub repair_note: Option<String>,
    /// Set when a cancelled turn is re-queued by `force_stop_and_switch_coordinator` so `pump`
    /// runs it immediately ahead of waiting queue/held events.
    pub immediate: bool,
    /// True when this event is (or descends via read hops from) an `Event::ProjectQueryDone` turn.
    pub from_project_query: bool,
}

pub(crate) struct CoordRun {
    pub epoch: u64,
    pub turn: u64,
    pub q: QueuedEvent,
    pub cancel: Option<Arc<dyn Cancel>>,
    pub partial: String,
    pub text: String,
    pub started_mono: MonoInstant,
    pub last_emit: MonoInstant,
    pub dirty: bool,
    pub prompt: String,
    pub provider: String,
    pub model: String,
    pub effort: String,
    /// Quiet notes prepended to this turn's prompt; drained from `CheckIn::quiet` only on success.
    pub quiet_notes_taken: usize,
    /// `PlanMeta.revision` observed when this coordinator turn started (guards `update_plan`).
    pub plan_revision: u64,
    /// Landed thread IDs auto-pruned from `plan.md` while this turn ran (re-applied if `update_plan` saves).
    pub pruned_tids: Vec<String>,
}

/// An isolated, read-only Coordinator `/btw` side question in flight.
pub(crate) struct BtwRun {
    pub epoch: u64,
    pub question: String,
    pub cancel: Option<Arc<dyn Cancel>>,
    pub partial: String,
    pub text: String,
    pub started_mono: MonoInstant,
    pub last_emit: MonoInstant,
    pub dirty: bool,
    pub provider: String,
    pub model: String,
    pub effort: String,
}

/// An isolated, read-only prompt-improvement ("Depth Slip") run in flight for one composer target.
pub(crate) struct ImproveRun {
    pub epoch: u64,
    pub original: String,
    pub cancel: Option<Arc<dyn Cancel>>,
    pub started_mono: MonoInstant,
    pub last_emit: MonoInstant,
    pub last_elapsed: u64,
    pub dirty: bool,
    pub writing: bool,
    pub tool_count: usize,
    pub receipts: Vec<crate::improve::ToolReceipt>,
    pub provider: String,
    pub model: String,
    pub effort: String,
}

/// An isolated, read-only cross-project Coordinator lookup in flight.
pub(crate) struct ProjectQueryRun {
    pub epoch: u64,
    pub to_name: String,
    pub cancel: Option<Arc<dyn Cancel>>,
    pub started_mono: MonoInstant,
    pub provider: String,
    pub model: String,
    pub effort: String,
    /// Set when stopped mid-lookup so late completions still bill requester usage without overwriting status.
    pub cancelled: bool,
}

/// When anything last happened in a project: its newest conversation entry or thread change,
/// or its creation when it has neither (`UiEvent::Projects::activity`).
fn last_activity(p: &Proj) -> i64 {
    let conv = p.conv.last().map_or(0, |e| e.ts);
    let threads = p.threads.values().map(|t| t.updated).max().unwrap_or(0);
    p.meta.created.max(conv).max(threads)
}

#[derive(Clone)]
pub(crate) struct ReadBatchInFlight {
    pub epoch: u64,
    pub event_id: String,
    pub hop: u8,
    pub origin: Origin,
    pub original: String,
    /// Original event & hop that launched this batch (re-queued cleanly if preempted).
    pub source_event: crate::coordinator::prompt::Event,
    pub source_hop: u8,
    /// Sync digests already collected (plus completed async digests), ordered by action slot.
    pub completed: BTreeMap<usize, crate::coordinator::prompt::ReadDigestItem>,
    /// Scopes of pending async GitHub queries by slot (used if cancelled before completion).
    pub pending_github_scopes: Vec<(usize, String)>,
    /// Live working status shown in the UI while the off-thread lookups run.
    pub status: String,
    /// Preserves cross-project reply provenance across follow-up read hops.
    pub from_project_query: bool,
}

/// Coalescing flight state for off-actor `emit_memory` lint snapshots.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum MemoryEmitState {
    #[default]
    Idle,
    InFlight,
    InFlightDirty,
}

pub(crate) struct Proj {
    pub meta: Project,
    pub conv: Vec<ConvEntry>,
    pub threads: BTreeMap<String, ThreadMeta>,
    pub rt: HashMap<String, ThreadRt>,
    pub live: HashMap<String, Live>,
    pub queue: Vec<QueuedEvent>,
    pub coord: Option<CoordRun>,
    /// Isolated read-only `/btw` side question in flight (never preempts or writes to `coord`).
    pub btw: Option<BtwRun>,
    pub btw_epoch: u64,
    /// Isolated read-only prompt-improvement runs in flight per composer target.
    pub improves: HashMap<Target, ImproveRun>,
    pub improve_epoch: u64,
    /// Isolated read-only cross-project Coordinator queries in flight (keyed by `query_id`).
    pub project_queries: HashMap<String, ProjectQueryRun>,
    pub project_query_epoch: u64,
    /// Metadata for an in-flight off-thread coordinator read batch (one or more `read_github` calls).
    pub read_batch_in_flight: Option<ReadBatchInFlight>,
    pub epoch: u64,
    pub seq: u64,
    pub turn_seq: u64,
    pub checkin: away::CheckIn,
    pub stuck: Option<String>,
    /// A memory-tidying one-shot is running (at most one at a time).
    pub curating: bool,
    /// A manual `ProactiveIdeas` one-shot is running (at most one active generation).
    pub proactive_ideas_pending: bool,
    /// Monotonic generation fencing superseded Constellation requests so stale results drop cleanly.
    pub proactive_ideas_gen: u64,
    /// Recently shown Constellation idea titles mapped to their `(lens, signal_kinds)` lineage so
    /// subsequent `DismissIdea` / `StartThread` commands record exact outcome telemetry.
    pub shown_idea_lineage: HashMap<String, crate::ideas::IdeaLineage>,
    /// Monotonic start timestamp of the active curation pass for `UsageRow.duration_ms`.
    pub curating_started: Option<MonoInstant>,
    /// Monotonic sequence for off-actor `emit_memory` lint snapshots (drops stale completions).
    pub memory_seq: u64,
    /// Flight and dirty-coalescing state for off-actor `emit_memory` snapshot/lint runs.
    pub memory_emit: MemoryEmitState,
    /// Leading `inbox.jsonl` rows snapshotted by the currently running dreaming pass (0 when idle).
    pub curating_inbox: usize,
    /// Deferred dreaming trigger waiting for an in-flight `inbox_taken > 0` coordinator turn to finish.
    pub dream_retry: Option<maint::DreamTrigger>,
    pub last_curated: i64,
    /// The activity list last handed to the UI.
    pub activity_sent: Vec<crate::activity::ThreadActivity>,
    pub stalls: watchdog::Stalls,
    /// User messages queued behind the coordinator's current turn (`coordinator/held.json`).
    pub held: Vec<HeldMessage>,
    /// Handoffs whose summary is being written, by thread.
    pub handoffs: HashMap<String, handoff::HandoffRun>,
    /// Async pre-land Advisor reviews currently running, by thread.
    pub advisors: HashMap<String, advisor::AdvisorRun>,
    pub advisor_seq: u64,
    /// Closed threads observed since the last pure-Rust routing calibration harvest.
    pub routing_closed_since_harvest: u32,
    /// Cached `<routing_calibration>` block kept stable between calibration windows.
    pub routing_calibration: String,
    /// User-approved durable routing rules (`projects/<slug>/routing/rules.md`).
    pub routing_rules: String,
    /// In-memory index of `dispatch.jsonl` keys (lazy-loaded once per project).
    pub dispatched_keys: Option<HashSet<String>>,
    /// Cached `collect_failures` results keyed by thread ID + `(transcript, checks)` metadata stamp.
    pub verification_cache: HashMap<String, (crate::artifacts::FailureStamp, Vec<crate::artifacts::TestFailure>)>,
    /// Latest computed Land Queue & file-overlap map for this project.
    pub land_queue: crate::land_queue::LandQueuePlan,
    /// Per-project recurring schedules, guardrails, monthly spend, and recent digest entries.
    pub schedules: crate::schedule::ProjectSchedules,
    /// Latest computed per-thread post-failure / stall diagnostics.
    pub diagnostics: BTreeMap<String, crate::diagnostics::ThreadDiagnostic>,
    /// Per-thread AI diagnostic results (or pending state) fenced by `failure_sig`.
    pub ai_diagnostics: HashMap<String, crate::diagnostics::ThreadDiagnostic>,
    /// Per-thread dismissed `failure_sig` so dismissed cards stay quiet until a new failure.
    pub dismissed_diagnostics: HashMap<String, String>,
    /// Per-thread monotonic sequence fencing superseded 1-shot AI diagnostic runs.
    pub diagnostic_ai_seq: HashMap<String, u64>,
    // ----
}

/// Cache key `(repo_path, GIT_CONFIG_* env pairs)` for resolved host git identity.
pub(crate) type GitIdentityKey = (PathBuf, Vec<(String, String)>);

/// Startup and retry probing state for CLI discovery.
pub(crate) struct ProbeState {
    /// Whether Recheck may run real CLI probes (false when providers are injected by tests).
    pub real: bool,
    /// True once initial CLI probing has finished (always true when providers are injected by
    /// tests). No coordinator or worker launch may start before this.
    pub ready: bool,
    /// True while a background `loom-probe` thread is running; prevents overlapping probes.
    pub in_flight: Cell<bool>,
}

pub(crate) struct Hub {
    pub store: Store,
    pub cfg: Config,
    pub tx: Sender<HubMsg>,
    pub sink: Sink,
    pub clock: Arc<dyn Clock>,
    pub providers: HashMap<String, Arc<dyn Provider>>,
    pub probes: Vec<Probe>,
    pub(crate) probe_state: ProbeState,
    pub projects: HashMap<String, Proj>,
    pub caffeinate: Option<std::process::Child>,
    pub last_sweep: i64,
    /// When the hub last ran the hourly offline memory dreaming sweep.
    pub last_dream_sweep: i64,
    /// When the hub last ran the hourly pure-Rust routing calibration sweep.
    pub last_routing_sweep: i64,
    /// When the hub last resumed a thread automatically after a usage limit (staggers resumes).
    pub last_limit_resume: i64,
    pub stopping: bool,
    /// Worktree preparations still running on their own thread, by (slug, tid). A pause drops
    /// the thread's `Live` but not the preparation; a resume re-adopts it instead of starting a
    /// second one (which ran the setup command twice, at once, in the same worktree).
    pub prep_inflight: HashSet<(String, String)>,
    /// Whether the person is at the Mac (hold-while-away).
    pub presence: away::Presence,
    /// Threads (slug, tid) with an Open PR push in flight; a second press is ignored until it ends.
    pub pr_in_flight: HashSet<(String, String)>,
    /// In-flight off-actor PR checkouts keyed by `(slug, repo_name, pr_number)`.
    pub pr_checkouts_in_flight: HashSet<(String, String, u64)>,
    /// Projects with a standalone `SyncBase` in flight; a second press is ignored until it ends.
    pub sync_base_in_flight: HashSet<String>,
    /// Projects with a `PushBase` in flight; a second press is ignored until it ends.
    pub push_base_in_flight: HashSet<String>,
    /// Repositories `(slug, repo)` with an approved remote op currently executing.
    pub remote_in_flight: HashSet<(String, String)>,
    /// Monotonic counter so concurrent remote op previews in the same second never collide on ID.
    pub remote_op_seq: u64,
    /// Monotonic sequence per project fencing background `BaseAhead` checks against out-of-order delivery.
    pub base_ahead_seq: HashMap<String, u64>,
    /// Monotonic sequence per project fencing background `LandQueue` overlap computations.
    pub land_queue_seq: HashMap<String, u64>,
    /// Threads (slug, tid) fetching `origin/<base>` before delivering `AskRebase` or running a
    /// host-side clean rebase fast-path.
    pub rebase_fetching: HashSet<(String, String)>,
    /// Start timestamp and trigger of an in-flight Open/Sign&Push PR push for `pipeline.jsonl`.
    pub pr_started_mono: HashMap<(String, String), (MonoInstant, &'static str)>,
    /// Threads `(slug, tid)` that already completed a rebase before landing (detects `superseded`).
    pub rebased_threads: HashSet<(String, String)>,
    /// Merge jobs currently running off the hub thread, keyed by `(slug, tid)` and storing the
    /// canonicalized repository checkout path so two merges never run on the same thread or mutate
    /// the same repository checkout concurrently.
    pub merges_in_flight: HashMap<(String, String), PathBuf>,
    /// Optional explicit `gh` binary path injected via `HubOptions` (tests).
    pub gh_bin: Option<PathBuf>,
    /// Optional explicit `caffeinate` binary path injected via `HubOptions` (tests).
    pub caffeinate_bin: Option<PathBuf>,
    /// Where `gh` was found at the last probe (Loom Settings > Agents). `None`: not probed.
    pub gh_found: Option<Result<PathBuf, String>>,
    /// The hourly build-folder sweep is running on its own thread (one at a time).
    pub builds_sweeping: bool,
    /// In-flight off-actor `loom-delete` threads, joined on shutdown so quitting mid-delete never
    /// leaves a partial project deletion.
    pub delete_handles: Vec<std::thread::JoinHandle<()>>,
    /// Per project whose delete a failed `teardown_cmd` holds: the threads whose worktrees were
    /// dirty before the teardowns ran (read by Delete Anyway).
    pub teardown_left: HashMap<String, HashMap<String, String>>,
    /// The seed notes the last build sweep reported, so a lasting one is logged once.
    pub build_notes: Vec<(String, String, String)>,
    /// How long a queued thread report waits for others before the coordinator gets it.
    pub report_debounce: Duration,
    /// Timeout for bounded `git fetch` operations.
    pub fetch_timeout: Duration,
    /// Backoff delays when polling GitHub for `mergeable = UNKNOWN`.
    pub mergeable_poll_delays: Vec<Duration>,
    /// Cached resolved host git identity populated off-actor by `prepare()` so `start_thread`
    /// avoids blocking `git config` calls on the Hub loop.
    pub(crate) git_identity_cache: HashMap<GitIdentityKey, crate::git::GitIdentity>,
    /// Monotonic sequence for off-actor `Hub::load_review` requests.
    pub review_seq: u64,
    /// Latest in-flight `load_review` sequence per `(slug, tid)` to fence stale completions.
    pub review_inflight: HashMap<(String, String), u64>,
    /// Dedicated bounded worker thread for off-actor `Hub::load_review` git queries.
    pub review_worker: Option<maint::ReviewWorker>,
    /// Monotonic sequence for off-actor `⌘K` `Messages` search requests.
    pub search_seq: u64,
    /// Dedicated bounded worker thread for off-actor `⌘K` `Messages` transcript search.
    pub search_worker: Option<maint::SearchWorker>,
    /// Dedicated FIFO background worker for off-actor turn-end `Snapshots::snapshot` calls.
    pub checkpoint_worker: Option<checkpoints::CheckpointWorker>,
    /// Count of queued/running background checkpoint jobs per `(slug, tid)`.
    pub checkpoints_pending: HashMap<(String, String), usize>,
    /// Next reserved checkpoint id per `(slug, tid)` while background checkpoint jobs are pending.
    pub checkpoint_next_id: HashMap<(String, String), u64>,
    /// Persisted per-model provider-error exponential backoff state (`LOOM_HOME/model_backoff.json`).
    pub(crate) model_backoff: crate::transient::ModelBackoffState,
    /// Threads `(slug, tid)` with an off-actor inline nit edit currently writing to their worktree.
    pub review_edit_inflight: HashSet<(String, String)>,
    /// macOS IOKit sleep/wake observer (only active for real desktop app launches).
    pub power_monitor: Option<power::PowerMonitor>,
    /// Persisted checkpoint of sessions gracefully interrupted before macOS sleep.
    pub sleep_checkpoint: Option<crate::schedule::SleepCheckpoint>,
    /// Monotonic instant when post-wake resume nudges may fire (network recovery backoff).
    pub wake_resume_at: Option<MonoInstant>,
    /// Configured backoff delay after `SystemDidWake` before sending resume nudges.
    pub wake_backoff: Duration,
}

/// Seconds between two automatic resumes after a usage limit, across the hub. Threads parked on
/// one limit reset together; resuming them all at once can hit the limit again at once.
pub const LIMIT_RESUME_GAP_SECS: i64 = 10;

/// The real pi CLI, honouring the configured binary.
fn real_provider(cfg: &Config) -> Arc<dyn Provider> {
    let bin = cfg.pi_bin.as_deref().filter(|b| !b.is_empty()).map(std::path::Path::new);
    Arc::new(loom_engine::pi::Pi::resolve_with_config(bin))
}

impl Hub {
    /// A project's settings with the Loom defaults filled in where it does not override them.
    pub(crate) fn eff(&self, p: &Project) -> Settings {
        p.effective(&self.cfg.project_defaults())
    }

    /// [`Hub::eff`] by slug.
    pub(crate) fn eff_of(&self, slug: &str) -> Option<Settings> {
        self.projects.get(slug).map(|p| self.eff(&p.meta))
    }

    fn new(opts: HubOptions, tx: Sender<HubMsg>) -> Hub {
        let store = Store::with_fs(opts.home, opts.fs.unwrap_or_else(|| Arc::new(OsFs)));
        let _ = store.fs().create_dir_all(&store.projects_dir());
        let cfg = store.load_config();
        let model_backoff = store.load_model_backoff();
        let real_probes = opts.providers.is_none();
        let mut providers: HashMap<String, Arc<dyn Provider>> = HashMap::new();
        match opts.providers {
            Some(list) => list.into_iter().for_each(|p| { providers.insert(p.id().to_owned(), p); }),
            None => { providers.insert("pi".to_owned(), real_provider(&cfg)); }
        }
        let clock = opts.clock.unwrap_or_else(|| Arc::new(SystemClock::new()));
        let probe_state = ProbeState { real: real_probes, ready: !real_probes, in_flight: Cell::new(false) };
        let power_monitor = opts.power_monitor.then(|| power::PowerMonitor::spawn(tx.clone())).flatten();
        Hub {
            store, cfg, tx, sink: opts.sink, clock, providers, probes: Vec::new(), probe_state,
            projects: HashMap::new(), caffeinate: None, last_sweep: 0, last_dream_sweep: 0, last_routing_sweep: 0,
            last_limit_resume: 0, stopping: false, prep_inflight: HashSet::new(), presence: away::Presence::new(opts.idle),
            pr_in_flight: HashSet::new(), pr_checkouts_in_flight: HashSet::new(), sync_base_in_flight: HashSet::new(),
            push_base_in_flight: HashSet::new(), remote_in_flight: HashSet::new(), remote_op_seq: 0,
            base_ahead_seq: HashMap::new(), land_queue_seq: HashMap::new(), rebase_fetching: HashSet::new(), pr_started_mono: HashMap::new(),
            rebased_threads: HashSet::new(), merges_in_flight: HashMap::new(),
            gh_found: None, gh_bin: opts.gh_bin, caffeinate_bin: opts.caffeinate_bin, builds_sweeping: false,
            delete_handles: Vec::new(), teardown_left: HashMap::new(), build_notes: Vec::new(),
            report_debounce: opts.report_debounce, fetch_timeout: opts.fetch_timeout,
            mergeable_poll_delays: opts.mergeable_poll_delays, git_identity_cache: HashMap::new(),
            review_seq: 0, review_inflight: HashMap::new(), review_worker: None, search_seq: 0, search_worker: None,
            checkpoint_worker: None, checkpoints_pending: HashMap::new(), checkpoint_next_id: HashMap::new(),
            model_backoff, review_edit_inflight: HashSet::new(),
            power_monitor,
            sleep_checkpoint: None,
            wake_resume_at: None,
            wake_backoff: opts.wake_backoff,
        }
    }

    pub(crate) fn save_model_backoff(&self) {
        let _ = self.store.save_model_backoff(&self.model_backoff);
    }

    pub(crate) fn clear_model_backoff(&mut self, model: &str) -> bool {
        if self.model_backoff.clear(model) {
            self.save_model_backoff();
            true
        } else {
            false
        }
    }

    pub(crate) fn now(&self) -> i64 {
        self.clock.now_unix()
    }

    pub(crate) fn mono_now(&self) -> MonoInstant {
        self.clock.monotonic()
    }

    pub(crate) fn mono_elapsed(&self, earlier: MonoInstant) -> Duration {
        self.clock.elapsed(earlier)
    }

    pub(crate) fn emit(&self, ev: UiEvent) {
        (self.sink)(ev);
    }

    pub(crate) fn toast(&self, msg: impl Into<String>) {
        self.emit(UiEvent::Toast(msg.into()));
    }

    /// Stage pipeline telemetry (`phase`, `trigger`, optional `findings_before`) on `ThreadRt` so
    /// the next worker turn tags both `UsageRow.phase` and `<project>/pipeline.jsonl`.
    pub(crate) fn stage_turn_telemetry(
        &mut self,
        slug: &str,
        tid: &str,
        phase: TurnPhase,
        trigger: &str,
        findings_before: Option<u32>,
    ) {
        if let Some(p) = self.projects.get_mut(slug) {
            let rt = p.rt.entry(tid.to_owned()).or_default();
            rt.telemetry.phase = Some(phase);
            rt.telemetry.trigger = Some(trigger.to_owned());
            rt.telemetry.findings_before = findings_before;
        }
    }

    /// Append one lightweight [`PipelineEvent`] to `<project>/pipeline.jsonl`, stamping `ts` if 0.
    pub(crate) fn record_pipeline(&self, slug: &str, mut ev: PipelineEvent) {
        if ev.ts == 0 {
            ev.ts = self.now();
        }
        let _ = self.store.append_pipeline(slug, &ev);
    }

    /// Append one lightweight [`GenUiEvent`] to `<project>/genui_health.jsonl` for a completed
    /// coordinator or worker reply. Never records prompt or reply text.
    pub(crate) fn record_genui_health(&self, slug: &str, source: &str, thread: Option<&str>, turn: u64, reply: &str) {
        if reply.trim().is_empty() {
            return;
        }
        let ev = GenUiEvent::from_reply(self.now(), source, thread, turn, reply);
        let _ = self.store.append_genui_health(slug, &ev);
    }

    /// Probe every registered provider and keep `self.probes` sorted.
    pub(crate) fn refresh_probes(&mut self) {
        self.probes = self.providers.values().map(|p| p.probe()).collect();
        self.probes.sort_by(|a, b| a.provider.cmp(&b.provider));
        self.sync_routing_catalog();
    }

    /// Run real CLI probes (`gh`, `pi`) off the hub actor thread so startup and
    /// Recheck never block UI events or command handling.
    fn spawn_probes(&self, emit_settings: bool) {
        if self.probe_state.in_flight.replace(true) {
            return;
        }
        let tx = self.tx.clone();
        let cfg = self.cfg.clone();
        if std::thread::Builder::new()
            .name("loom-probe".into())
            .spawn(move || {
                let (gh_found, pi) = std::thread::scope(|s| {
                    let gh = s.spawn(|| crate::pr::find_gh().map_err(|e| format!("{e:#}")));
                    let pi = real_provider(&cfg);
                    (gh.join().ok(), pi)
                });
                let probes = vec![pi.probe()];
                let _ = tx.send(HubMsg::ProbesDone {
                    gh_found,
                    providers: vec![("pi".to_owned(), pi)],
                    probes,
                    emit_settings,
                });
            })
            .is_err()
        {
            self.probe_state.in_flight.set(false);
        }
    }

    fn on_probes_done(
        &mut self,
        gh_found: Option<Result<PathBuf, String>>,
        providers: Vec<(String, Arc<dyn Provider>)>,
        probes: Vec<Probe>,
        emit_settings: bool,
    ) {
        self.probe_state.in_flight.set(false);
        let first_ready = !self.probe_state.ready;
        self.probe_state.ready = true;
        if let Some(gh) = gh_found {
            self.gh_found = Some(gh);
        }
        for (id, p) in providers {
            self.providers.insert(id, p);
        }
        self.probes = probes;
        self.sync_routing_catalog();
        self.emit(UiEvent::Providers(self.probes.clone()));
        if emit_settings {
            self.emit_app_settings();
        }
        if first_ready {
            let slugs: Vec<String> = self.projects.keys().cloned().collect();
            for slug in slugs {
                self.pump(&slug);
            }
            self.start_queued();
        }
    }

    /// The provider `id`. Fails closed until startup probing has settled `providers`.
    pub(crate) fn provider_for(&self, id: &str) -> Result<Arc<dyn Provider>, String> {
        if !self.probe_state.ready {
            return Err("Still checking the CLI setup; try again in a moment.".to_owned());
        }
        self.providers.get(id).cloned().ok_or_else(|| format!("The `{id}` CLI is not available."))
    }

    fn run(&mut self, rx: Receiver<HubMsg>) {
        while let Ok(msg) = rx.recv() {
            if matches!(msg, HubMsg::Shutdown) {
                break;
            }
            self.handle_msg(msg);
        }
        self.stop_everything();
    }

    fn on_coord_spawned(&mut self, slug: &str, epoch: u64, cancel: Arc<dyn Cancel>) {
        if let Some(run) = self.projects.get_mut(slug).and_then(|p| p.coord.as_mut()).filter(|r| r.epoch == epoch) {
            run.cancel = Some(cancel);
        } else {
            cancel.cancel();
        }
    }

    fn on_btw_spawned(&mut self, slug: &str, epoch: u64, cancel: Arc<dyn Cancel>) {
        if let Some(run) = self.projects.get_mut(slug).and_then(|p| p.btw.as_mut()).filter(|r| r.epoch == epoch) {
            run.cancel = Some(cancel);
        } else {
            cancel.cancel();
        }
    }

    fn on_improve_spawned(&mut self, slug: &str, target: &Target, epoch: u64, cancel: Arc<dyn Cancel>) {
        if let Some(run) = self.projects.get_mut(slug).and_then(|p| p.improves.get_mut(target)).filter(|r| r.epoch == epoch) {
            run.cancel = Some(cancel);
        } else {
            cancel.cancel();
        }
    }

    fn on_project_query_spawned(&mut self, slug: &str, query_id: &str, epoch: u64, cancel: Arc<dyn Cancel>) {
        if let Some(run) = self.projects.get_mut(slug).and_then(|p| p.project_queries.get_mut(query_id)).filter(|r| r.epoch == epoch) {
            run.cancel = Some(cancel);
        } else {
            cancel.cancel();
        }
    }

    fn handle_msg(&mut self, msg: HubMsg) {
        match msg {
            HubMsg::Shutdown => {}
            HubMsg::Cmd(cmd) => self.command(cmd),
            HubMsg::Agent { slug, tid, run, ev } => self.on_agent(&slug, &tid, run, ev),
            HubMsg::Coord { slug, epoch, ev } => self.on_coord_event(&slug, epoch, ev),
            HubMsg::CoordSpawned { slug, epoch, cancel } => self.on_coord_spawned(&slug, epoch, cancel),
            HubMsg::CoordDone { slug, epoch, result } => self.on_coord_done(&slug, epoch, result),
            HubMsg::BtwSpawned { slug, epoch, cancel } => self.on_btw_spawned(&slug, epoch, cancel),
            HubMsg::BtwEvent { slug, epoch, ev } => self.on_btw_event(&slug, epoch, ev),
            HubMsg::BtwDone { slug, epoch, result } => self.on_btw_done(&slug, epoch, result),
            HubMsg::ImproveSpawned { slug, target, epoch, cancel } => self.on_improve_spawned(&slug, &target, epoch, cancel),
            HubMsg::ImproveEvent { slug, target, epoch, ev } => self.on_improve_event(&slug, &target, epoch, ev),
            HubMsg::ImproveDone { slug, target, epoch, result } => self.on_improve_done(&slug, &target, epoch, result),
            HubMsg::ProjectQuerySpawned { slug, query_id, epoch, cancel } => self.on_project_query_spawned(&slug, &query_id, epoch, cancel),
            HubMsg::ProjectQueryDone { slug, query_id, epoch, result } => self.on_project_query_done(&slug, &query_id, epoch, result),
            HubMsg::CoordReadBatchDone { slug, epoch, results } => self.on_coord_read_batch_done(&slug, epoch, results),
            HubMsg::Prepared { slug, tid, result } => self.on_prepared(&slug, &tid, result),
            HubMsg::Merged { slug, tid, result, unsigned } => self.on_merged(&slug, &tid, result, unsigned),
            HubMsg::PrMerged { slug, tid, result } => self.on_pr_merged(&slug, &tid, result),
            HubMsg::MergeChecked { slug, tid, result } => self.on_merge_checked(&slug, &tid, result),
            HubMsg::PrDone { slug, tid, opened, result } => self.on_pr_done(&slug, &tid, opened, result),
            HubMsg::PrCheckedOut { slug, repo_name, tid, pr_number, prompt, result } => self.on_pr_checked_out(&slug, &repo_name, &tid, pr_number, prompt, result.map(|r| *r)),
            HubMsg::PrProgress { slug, tid, progress } => {
                if let crate::pr::PrProgress::Signing { count } = progress {
                    self.emit_pr_note(&slug, &tid, &format!("Signing {} — approve Touch ID or signing prompt if shown…", crate::words::plural(count, "commit")));
                }
                self.emit_pr_progress(&slug, &tid, progress);
            }
            HubMsg::PrWaiting { slug, tid, number } => self.emit_pr_note(&slug, &tid, &format!("Waiting for GitHub to check pull request #{number}…")),
            m @ (HubMsg::RebaseFetched(_) | HubMsg::HostRebaseDone(_) | HubMsg::BaseSynced { .. } | HubMsg::BasePushed { .. } | HubMsg::BaseAhead { .. }
            | HubMsg::LandQueueComputed { .. }
            | HubMsg::BaseMoved { .. } | HubMsg::BaseRestored { .. } | HubMsg::RemotePreview { .. } | HubMsg::RemoteDone { .. }
            | HubMsg::Curated { .. } | HubMsg::MemoryLintReady { .. } | HubMsg::HandoffSummary { .. } | HubMsg::PlanGoalRefreshed { .. }
            | HubMsg::PlanLooseScanned { .. } | HubMsg::ProactiveIdeasDone { .. } | HubMsg::DiagnosticAiDone { .. } | HubMsg::AdvisorDone { .. } | HubMsg::PermReviewDone { .. } | HubMsg::BuildsSwept(_) | HubMsg::ProbesDone { .. }
            | HubMsg::ReviewLoaded { .. } | HubMsg::SearchMessagesDone { .. } | HubMsg::DiffLineEdited { .. } | HubMsg::CheckpointReady
            | HubMsg::ProjectDeleted { .. } | HubMsg::TeardownChecked { .. } | HubMsg::SessionClosed { .. }
            | HubMsg::SystemWillSleep(_) | HubMsg::SystemDidWake | HubMsg::Tick
            | HubMsg::QueryBackgroundWork(_)) => self.handle_misc_msg(m),
        }
    }

    fn handle_misc_msg(&mut self, msg: HubMsg) {
        match msg {
            HubMsg::RebaseFetched(msg) => self.on_rebase_fetched(msg),
            HubMsg::HostRebaseDone(msg) => self.on_host_rebase_done(msg),
            HubMsg::BaseSynced { slug, results } => self.on_base_synced(&slug, results),
            HubMsg::BasePushed { slug, results } => self.on_base_pushed(&slug, results),
            HubMsg::BaseAhead { slug, seq, repos } => self.on_base_ahead(&slug, seq, repos),
            HubMsg::LandQueueComputed { slug, seq, plan } => self.on_land_queue_computed(&slug, seq, plan),
            HubMsg::BaseMoved { slug, repo, outcome } => self.on_base_moved(&slug, &repo, outcome),
            HubMsg::BaseRestored { slug, repo, base, result } => self.on_base_restored(&slug, &repo, &base, result),
            HubMsg::RemotePreview { slug, result, post_card } => self.on_remote_preview(&slug, result.map(|r| *r), post_card),
            HubMsg::RemoteDone { slug, op_id, outcome } => self.on_remote_done(&slug, &op_id, outcome),
            HubMsg::Curated { slug, inbox_taken, candidate_titles, result } => self.on_curated(&slug, inbox_taken, &candidate_titles, result),
            HubMsg::MemoryLintReady { slug, seq, lint } => self.on_memory_lint_ready(&slug, seq, lint),
            HubMsg::HandoffSummary { slug, tid, n, result } => self.on_handoff_summary(&slug, &tid, n, result),
            HubMsg::PlanGoalRefreshed { slug, result } => self.on_plan_goal_refreshed(&slug, result),
            HubMsg::PlanLooseScanned { slug, result } => self.on_plan_loose_scanned(&slug, result),
            HubMsg::ProactiveIdeasDone { slug, seq, mode, signals, result } => self.on_proactive_ideas_done(&slug, seq, mode, signals, result),
            HubMsg::DiagnosticAiDone { slug, tid, seq, failure_sig, elapsed_ms, result } => self.on_diagnostic_ai_done(&slug, &tid, seq, failure_sig, elapsed_ms, result),
            HubMsg::AdvisorDone { slug, tid, seq, base_oid, patch_id, rules, result } => self.on_advisor_done(&slug, &tid, seq, (base_oid, patch_id, rules), result),
            HubMsg::PermReviewDone { slug, tid, req, seq, duration_ms, result } => self.on_perm_review_done(&slug, &tid, &req, seq, duration_ms, result),
            HubMsg::BuildsSwept(report) => self.on_builds_swept(report),
            HubMsg::ProbesDone { gh_found, providers, probes, emit_settings } => self.on_probes_done(gh_found, providers, probes, emit_settings),
            HubMsg::ReviewLoaded { slug, tid, seq, orig_base_oid, data } => self.on_review_loaded(&slug, &tid, seq, orig_base_oid, data),
            HubMsg::SearchMessagesDone { slug, ui_seq, job_seq, query, result } => self.on_search_messages_done(slug, ui_seq, job_seq, query, result),
            HubMsg::DiffLineEdited { slug, tid, path, line, result } => self.on_diff_line_edited(&slug, &tid, path, line, result),
            HubMsg::CheckpointReady => self.drain_completed_checkpoints(),
            HubMsg::ProjectDeleted { slug, toasts } => self.on_project_deleted(&slug, toasts),
            HubMsg::TeardownChecked { slug, failures, left } => self.on_teardown_checked(&slug, failures, left),
            HubMsg::SessionClosed { pgid } => self.unregister_child(pgid),
            HubMsg::SystemWillSleep(ack) => self.on_system_will_sleep(ack),
            HubMsg::SystemDidWake => self.on_system_did_wake(),
            HubMsg::Tick => self.tick(),
            HubMsg::QueryBackgroundWork(reply) => { let _ = reply.send(self.has_background_work()); }
            HubMsg::Shutdown | HubMsg::Cmd(_) | HubMsg::Agent { .. } | HubMsg::Coord { .. } | HubMsg::CoordSpawned { .. }
            | HubMsg::CoordDone { .. } | HubMsg::BtwSpawned { .. } | HubMsg::BtwEvent { .. } | HubMsg::BtwDone { .. }
            | HubMsg::ImproveSpawned { .. } | HubMsg::ImproveEvent { .. } | HubMsg::ImproveDone { .. }
            | HubMsg::ProjectQuerySpawned { .. } | HubMsg::ProjectQueryDone { .. }
            | HubMsg::CoordReadBatchDone { .. } | HubMsg::Prepared { .. } | HubMsg::Merged { .. } | HubMsg::PrMerged { .. }
            | HubMsg::MergeChecked { .. } | HubMsg::PrDone { .. } | HubMsg::PrCheckedOut { .. } | HubMsg::PrProgress { .. }
            | HubMsg::PrWaiting { .. } => eprintln!("loom-hub: misrouted message in handle_misc_msg"),
        }
    }

    fn startup(&mut self) {
        self.reap_stale_children();
        let mut startup_checks: HashMap<String, Vec<(String, Vec<crate::checks::Check>)>> = HashMap::new();
        for p in self.store.list_projects() {
            let slug = p.slug.clone();
            let checks = self.load_project_inner(&slug, Some(p), true);
            startup_checks.insert(slug, checks);
        }
        self.reconcile_sleep_checkpoint_on_startup();
        if let Ok(prefs) = self.store.read_json::<UiPrefs>(&self.store.home.join("state.json")) {
            self.emit(UiEvent::UiPrefs(prefs));
        }
        self.emit_projects();
        // Every project's threads and safeguards, so a sidebar row says its live status (and
        // can sort by it) from launch, not only once the project is opened or a thread changes.
        let slugs: Vec<String> = self.projects.keys().cloned().collect();
        for slug in &slugs {
            self.emit_threads(slug);
            self.emit_schedules(slug);
            if let Some(list) = startup_checks.remove(slug) {
                for (tid, items) in list {
                    self.emit(UiEvent::Checks { slug: slug.clone(), tid, items });
                }
            } else {
                self.emit_all_checks(slug);
            }
        }
        self.emit_app_settings();
        if self.probe_state.real {
            self.spawn_probes(true);
        } else {
            self.refresh_probes();
            self.emit(UiEvent::Providers(self.probes.clone()));
        }
    }

    pub(crate) fn emit_projects(&self) {
        let mut active: Vec<Project> = self.projects.values().map(|p| p.meta.clone()).collect();
        active.sort_by(|a, b| b.created.cmp(&a.created).then(a.slug.cmp(&b.slug)));
        let activity = self.projects.iter().map(|(slug, p)| (slug.clone(), last_activity(p))).collect();
        let flags = self.projects.iter().map(|(slug, p)| (slug.clone(), crate::model::ConvFlags::of(&p.conv))).collect();
        self.emit(UiEvent::Projects { active, archived: self.store.list_archived(), activity, flags });
    }

    /// Load a project from disk into memory and reconcile anything a crash left uncertain.
    fn load_project(&mut self, slug: &str) {
        let _ = self.load_project_inner(slug, None, false);
    }

    fn load_project_inner(&mut self, slug: &str, preloaded: Option<Project>, collect_checks: bool) -> Vec<(String, Vec<crate::checks::Check>)> {
        let Some(meta) = preloaded.or_else(|| self.store.load_project(slug).ok()) else { return Vec::new() };
        let scan = scan_project_disk(&self.store, slug, self.mono_now(), collect_checks);
        let mut threads: BTreeMap<String, ThreadMeta> = BTreeMap::new();
        let (mut jobs, mut scanned) = (Vec::with_capacity(scan.loaded.len()), Vec::with_capacity(scan.loaded.len()));
        let (mut persisted_heads, mut candidates, mut resolved, mut checks_out) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());

        for item in scan.loaded {
            let t = item.meta;
            let kind = t.state.kind();
            jobs.push(maint::RecoveryJob { tid: t.id.clone(), state: kind, pending_prompt: t.pending_prompt, waiting_legacy: t.read_only() && (kind == StateKind::Queued || t.state.retry().is_some()) });
            scanned.push(item.scan);
            if let Some(h) = item.persisted_head { persisted_heads.push((t.id.clone(), h, item.save_err)); }
            if let Some(live) = item.deferred_head {
                candidates.push((t.id.clone(), t.cwd.clone(), t.git.head.clone()));
                resolved.push(live);
            }
            if !item.checks.is_empty() { checks_out.push((t.id.clone(), item.checks)); }
            threads.insert(t.id.clone(), t);
        }

        let proj = Proj {
            meta, conv: scan.conv, threads, rt: HashMap::new(), live: HashMap::new(), queue: Vec::new(),
            coord: None, btw: None, btw_epoch: 0, improves: HashMap::new(), improve_epoch: 0, project_queries: HashMap::new(), project_query_epoch: 0, read_batch_in_flight: None, epoch: 0, seq: 0,
            turn_seq: scan.turn_seq, checkin: scan.checkin, stuck: None, curating: false, proactive_ideas_pending: false, proactive_ideas_gen: 0, shown_idea_lineage: HashMap::new(), curating_started: None,
            memory_seq: 0, memory_emit: MemoryEmitState::Idle, curating_inbox: 0, dream_retry: None, last_curated: 0,
            activity_sent: Vec::new(), stalls: Default::default(), held: scan.held, handoffs: HashMap::new(),
            advisors: HashMap::new(), advisor_seq: 0, routing_closed_since_harvest: 0,
            routing_calibration: self.store.routing_stats(slug).cached_brief,
            routing_rules: self.store.routing_rules(slug),
            dispatched_keys: None,
            verification_cache: HashMap::new(),
            land_queue: crate::land_queue::LandQueuePlan::default(),
            schedules: self.store.load_schedules(slug),
            diagnostics: BTreeMap::new(),
            ai_diagnostics: HashMap::new(),
            dismissed_diagnostics: HashMap::new(),
            diagnostic_ai_seq: HashMap::new(),
        };
        self.projects.insert(slug.to_owned(), proj);
        self.apply_recovery(slug, jobs, scanned, scan.running_turns, scan.uncertain);
        for (tid, h, err) in persisted_heads {
            if let Some(t) = self.thread_mut(slug, &tid) {
                t.git.head = Some(h);
            }
            if let Some(e) = err {
                self.toast(format!("Could not save thread \"{}\": {e}", self.title_of(slug, &tid)));
            }
        }
        if !candidates.is_empty() {
            self.apply_synced_heads(slug, candidates, resolved);
        }
        let landed_tids: Vec<String> = self.projects.get(slug).map(|p| {
            p.threads.values().filter(|t| t.state.kind() == StateKind::Resolved && (t.git.landed || t.pr.as_ref().is_some_and(|pr| pr.state == crate::pr::PrState::Merged))).map(|t| t.id.clone()).collect()
        }).unwrap_or_default();
        for tid in landed_tids {
            self.prune_plan_for_thread(slug, &tid);
        }
        self.reconcile_schedules_on_load(slug);
        checks_out
    }

    pub(crate) fn save_project(&self, slug: &str) {
        if let Err(e) = self.try_save_project(slug) {
            self.toast(e);
        }
    }

    /// Save a project's settings, saying in words what went wrong.
    pub(crate) fn try_save_project(&self, slug: &str) -> Result<(), String> {
        let p = self.projects.get(slug).ok_or_else(|| "This project is not available.".to_owned())?;
        self.store.save_project(&p.meta).map_err(|e| format!("Could not save project: {e}"))
    }

    /// Tell the UI how a keyed state-changing command ended.
    pub(crate) fn report_write(&self, key: Option<String>, result: Result<(), String>) {
        let Some(key) = key else { return };
        self.emit(match result {
            Ok(()) => UiEvent::WriteOk { key },
            Err(message) => UiEvent::WriteError { key, message },
        });
    }

    pub(crate) fn memory(&self, slug: &str) -> Memory {
        Memory::new(self.store.memory_dir(slug))
    }
    pub(crate) fn library(&self, slug: &str) -> Library {
        Library::new(self.store.library_dir(slug))
    }

    /// Append a conversation entry: disk first, then memory, then the UI.
    pub(crate) fn conv_push(&mut self, slug: &str, body: ConvBody) -> u64 {
        let now = self.now();
        self.conv_push_at(slug, now, body)
    }

    /// [`Hub::conv_push`] with the entry's own time (a held message keeps its send time).
    pub(crate) fn conv_push_at(&mut self, slug: &str, ts: i64, body: ConvBody) -> u64 {
        let Some(p) = self.projects.get_mut(slug) else { return 0 };
        let n = p.conv.iter().map(|e| e.n).max().map_or(1, |n| n + 1);
        let entry = ConvEntry { n, ts, body };
        if let Err(e) = self.store.append_jsonl(&self.store.conversation_path(slug), &entry) {
            self.emit(UiEvent::Toast(format!("Could not save the conversation: {e}")));
        }
        let Some(p) = self.projects.get_mut(slug) else { return n };
        p.conv.push(entry.clone());
        self.emit(UiEvent::ConvEntry { slug: slug.to_owned(), entry });
        n
    }

    pub(crate) fn note(&mut self, slug: &str, text: impl Into<String>) {
        self.conv_push(slug, ConvBody::System { text: text.into(), interrupted: None, memory_diff: None });
    }

    /// Change an existing conversation entry and rewrite the file atomically.
    pub(crate) fn conv_update(&mut self, slug: &str, n: u64, f: impl FnOnce(&mut ConvBody)) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        let Some(e) = p.conv.iter_mut().find(|e| e.n == n) else { return };
        f(&mut e.body);
        let entry = e.clone();
        let _ = self.store.write_rows(&self.store.conversation_path(slug), &p.conv);
        self.emit(UiEvent::ConvEntry { slug: slug.to_owned(), entry });
    }

    /// Move a card with a lifecycle to `status`.
    pub(crate) fn set_card(&mut self, slug: &str, n: u64, status: CardStatus) {
        self.conv_update(slug, n, |b| {
            if let Some(s) = b.card_status_mut() {
                *s = status;
            }
        });
    }

    pub(crate) fn emit_threads(&self, slug: &str) {
        if let Some(p) = self.projects.get(slug) {
            self.emit(UiEvent::Threads { slug: slug.to_owned(), threads: p.threads.values().cloned().collect() });
        }
    }

    pub(crate) fn emit_memory(&mut self, slug: &str) {
        if !self.projects.contains_key(slug) {
            return;
        }
        // Emit fresh index/files/history immediately on the actor so the UI never stalls during
        // bursts and never receives an older file snapshot from a background thread.
        let mem = self.memory(slug);
        let files = mem.all_editable_files();
        let index = mem.index();
        let history = mem.history_len();
        self.emit(UiEvent::Memory { slug: slug.to_owned(), index, files, history, lint: None });
        self.schedule_memory_lint(slug);
    }

    pub(crate) fn schedule_memory_lint(&mut self, slug: &str) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        p.memory_seq = p.memory_seq.wrapping_add(1);
        match p.memory_emit {
            MemoryEmitState::InFlight | MemoryEmitState::InFlightDirty => {
                p.memory_emit = MemoryEmitState::InFlightDirty;
                return;
            }
            MemoryEmitState::Idle => {
                p.memory_emit = MemoryEmitState::InFlight;
            }
        }
        let seq = p.memory_seq;
        let repo_roots: Vec<PathBuf> = p.meta.repos.iter().map(|r| PathBuf::from(&r.path)).collect();
        let resolved_threads: HashSet<String> = p
            .threads
            .values()
            .filter(|t| t.state.kind() == StateKind::Resolved)
            .map(|t| t.id.clone())
            .collect();
        let mem = self.memory(slug);
        let tx = self.tx.clone();
        let slug = slug.to_owned();
        std::thread::spawn(move || {
            let lint = mem.lint_repos(&repo_roots, &resolved_threads);
            let _ = tx.send(HubMsg::MemoryLintReady { slug, seq, lint });
        });
    }

    pub(crate) fn on_memory_lint_ready(&mut self, slug: &str, seq: u64, lint: Vec<crate::memory::MemoryLintFinding>) {
        let (is_current, rerun) = if let Some(p) = self.projects.get_mut(slug) {
            let dirty = matches!(p.memory_emit, MemoryEmitState::InFlightDirty);
            p.memory_emit = MemoryEmitState::Idle;
            (!dirty && p.memory_seq == seq, dirty)
        } else {
            (false, false)
        };
        if is_current {
            let mem = self.memory(slug);
            let files = mem.all_editable_files();
            let index = mem.index();
            let history = mem.history_len();
            self.emit(UiEvent::Memory { slug: slug.to_owned(), index, files, history, lint: Some(lint) });
        }
        if rerun {
            self.schedule_memory_lint(slug);
        }
    }

    pub(crate) fn emit_library(&self, slug: &str, clashes: Vec<String>) {
        self.emit(UiEvent::Library { slug: slug.to_owned(), items: self.library(slug).items(), clashes });
    }

    pub(crate) fn emit_usage(&self, slug: &str) {
        self.emit(UiEvent::Usage { slug: slug.to_owned(), rows: self.store.usage(slug) });
    }

    pub(crate) fn emit_friction(&self, slug: &str, entries: Vec<FrictionEntry>) {
        self.emit(UiEvent::Friction { slug: slug.to_owned(), entries });
    }

    pub(crate) fn emit_coord(&self, slug: &str) {
        if let Some(p) = self.projects.get(slug) {
            let (busy, stream, running, status) = match &p.coord {
                Some(r) => {
                    let src = if r.partial.is_empty() { &r.text } else { &r.partial };
                    let stream = crate::coordinator::envelope::partial_say(src).unwrap_or_default();
                    let status = if stream.trim().is_empty() { r.q.event.lookup_status() } else { None };
                    (
                        true,
                        stream,
                        Some(AgentChoice { provider: r.provider.clone(), model: r.model.clone(), effort: r.effort.clone() }),
                        status,
                    )
                }
                None => match &p.read_batch_in_flight {
                    Some(batch) => (true, String::new(), None, Some(batch.status.clone())),
                    None => match p.project_queries.values().filter(|r| !r.cancelled).min_by_key(|r| r.epoch) {
                        Some(qrun) => (true, String::new(), None, Some(format!("Asking {}…", qrun.to_name))),
                        None => (
                            !p.queue.is_empty(),
                            String::new(),
                            None,
                            p.queue.iter().find_map(|q| q.event.lookup_status()),
                        ),
                    },
                },
            };
            self.emit(UiEvent::CoordState { slug: slug.to_owned(), busy, stream, stuck: p.stuck.clone(), running, status });
        }
    }

    /// A thread waiting on a decision card shows that card in the conversation, so its transcript
    /// has to be in the view after a restart even if the thread is never opened. Only WaitingOnYou
    /// threads are loaded here so Idle/Resolved history stays lazily unloaded.
    fn emit_open_decisions(&mut self, slug: &str) {
        let waiting: Vec<String> = self.projects.get(slug).map(|p| p.threads.values().filter(|t| t.state.kind() == StateKind::WaitingOnYou).map(|t| t.id.clone()).collect()).unwrap_or_default();
        for tid in waiting {
            let Some(rt) = self.rt(slug, &tid) else { continue };
            if crate::model::open_decision(&rt.items).is_some() {
                let items = rt.items.clone();
                self.emit(UiEvent::Transcript { slug: slug.to_owned(), tid, items });
            }
        }
    }

    fn open_project(&mut self, slug: &str) {
        let Some(p) = self.projects.get(slug) else {
            self.toast(format!("Project {slug} not found"));
            return;
        };
        self.emit(UiEvent::Project(p.meta.clone()));
        self.emit(UiEvent::Conversation { slug: slug.to_owned(), entries: p.conv.clone() });
        self.settle_waits(slug);

        let candidates = self.head_sync_candidates(slug);
        let (all_tids, board_tids, running_advisors) = self.projects.get(slug).map(|p| {
            let all: Vec<String> = p.threads.keys().cloned().collect();
            let board: Vec<String> = p.threads.values().filter(|t| crate::readiness::on_board(t)).map(|t| t.id.clone()).collect();
            let running: HashMap<String, crate::advisor::AdvisorRecord> = p.advisors.iter().map(|(tid, run)| (tid.clone(), advisor::running_record(run))).collect();
            (all, board, running)
        }).unwrap_or_default();
        let mem = self.memory(slug);
        let lib = self.library(slug);
        let Some(loaded) = load_open_project_disk(&OpenProjectInputs {
            store: &self.store, slug, mem: &mem, lib: &lib, candidates: &candidates,
            all_tids: &all_tids, board_tids: &board_tids, running_advisors: &running_advisors,
        }) else { return };

        let moved_tids = self.apply_synced_heads(slug, candidates, loaded.resolved);
        self.emit_threads(slug);
        self.emit_open_decisions(slug);
        self.emit_coord(slug);
        self.emit_coord_queue(slug);
        self.emit_btw(slug);
        self.emit_improves(slug);
        self.emit(UiEvent::Instructions { slug: slug.to_owned(), text: loaded.instructions });
        self.emit(UiEvent::Plan { slug: slug.to_owned(), text: loaded.plan.0, meta: loaded.plan.1, applied_op: None });
        self.emit(UiEvent::Memory { slug: slug.to_owned(), index: loaded.mem.0, files: loaded.mem.1, history: loaded.mem.2, lint: None });
        self.schedule_memory_lint(slug);
        self.emit(UiEvent::Library { slug: slug.to_owned(), items: loaded.lib_items, clashes: Vec::new() });
        self.emit(UiEvent::Usage { slug: slug.to_owned(), rows: loaded.usage });
        self.emit_routing(slug);
        self.emit(UiEvent::Friction { slug: slug.to_owned(), entries: loaded.friction });
        self.emit_principles(slug);
        self.recompute_diagnostics(slug);
        for (tid, items) in loaded.checks {
            self.emit(UiEvent::Checks { slug: slug.to_owned(), tid, items });
        }
        for (tid, record) in loaded.advisors {
            self.emit_advisor(slug, &tid, record);
        }
        for tid in moved_tids {
            self.repin_moved_thread_on_open(slug, &tid);
        }
        for (tid, items) in loaded.board_comments {
            self.emit(UiEvent::Comments { slug: slug.to_owned(), tid, items });
        }
        self.recover_remote_ops(slug); self.emit_remote_ops(slug);
        self.recover_project_queries(slug); self.emit_project_queries(slug);
        self.emit_base_ahead(slug);
        self.refresh_land_queue(slug);
        self.emit_schedules(slug);
        self.emit(UiEvent::ProjectOpened { slug: slug.to_owned() });
    }

    fn repin_moved_thread_on_open(&mut self, slug: &str, tid: &str) {
        let new_base = self.projects.get(slug).and_then(|p| p.threads.get(tid)).and_then(|t| {
            let old_base = t.base_oid()?;
            let eff = crate::git::effective_base(std::path::Path::new(&t.cwd), old_base, t.base()?);
            (eff != old_base).then_some(eff)
        });
        if let Some(oid) = new_base {
            if let Some(t) = self.thread_mut(slug, tid)
                && let Workspace::Worktree { base_oid, .. } = &mut t.workspace
            {
                *base_oid = Some(oid);
            }
            self.save_thread(slug, tid);
            self.emit_threads(slug);
        }
        self.carry_forward_on_clean_rebase(slug, tid);
    }

    fn create_project(&mut self, name: String, goal: String, repos: Vec<PathBuf>, files: Vec<PathBuf>, explore: bool) {
        let name = name.trim().to_owned();
        if name.is_empty() {
            self.toast("A project needs a name");
            return;
        }
        let slug = self.store.free_slug(&name);
        let now = self.now();
        let mut repo_list = Vec::new();
        for path in repos {
            match crate::git::toplevel(&path) {
                Ok(top) => {
                    let base = crate::git::current_branch(&top).unwrap_or_default();
                    let mut rname = slugify(&top.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| "repo".into()), 30);
                    while repo_list.iter().any(|r: &Repo| r.name == rname) {
                        rname.push_str("-2");
                    }
                    repo_list.push(Repo { name: rname, path: top.to_string_lossy().into_owned(), base, use_worktree: true, setup_cmd: String::new(), teardown_cmd: String::new() });
                }
                Err(e) => self.toast(format!("{} was not added: {e}", path.display())),
            }
        }
        let meta = Project {
            id: uuid::Uuid::new_v4().to_string(),
            slug: slug.clone(),
            name,
            goal: goal.trim().to_owned(),
            created: now,
            // A new project overrides nothing: it uses the Loom defaults (Loom Settings) live.
            repos: repo_list,
            ..Project::default()
        };
        let setup = || -> anyhow::Result<()> {
            self.store.save_project(&meta)?;
            self.store.save_instructions(&slug, "")?;
            self.memory(&slug).ensure()?;
            self.library(&slug).ensure()?;
            Ok(())
        };
        if let Err(e) = setup() {
            self.toast(format!("Could not create the project: {e}"));
            return;
        }
        let has_repo = !meta.repos.is_empty();
        self.load_project(&slug);
        if !files.is_empty() {
            match self.library(&slug).add_paths(&files, true, now) {
                Ok(out) if !out.skipped.is_empty() => self.toast(format!("Skipped {} item(s) while adding context", out.skipped.len())),
                Ok(_) => {}
                Err(e) => self.toast(format!("Could not add context: {e}")),
            }
        }
        self.emit_projects();
        self.open_project(&slug);
        // First-turn exploration is propose-only and opt-in (plan R17): never a surprise spend.
        if explore && has_repo {
            self.enqueue(&slug, Event::ProjectCreated, None, 0, 0);
        }
    }

    /// True when `slug` refers to the disposable Tour sandbox (keyed on `is_tour`, never blocking a
    /// real pre-existing project with `is_tour: false`).
    fn is_tour_project(&self, slug: &str) -> bool {
        self.projects.get(slug).map_or(slug == crate::tour::TOUR_SLUG, |p| p.meta.is_tour)
    }

    fn command(&mut self, cmd: Command) {
        if cmd.project_slug().is_some_and(|slug| self.is_tour_project(slug)) {
            return;
        }
        if cmd.feeds_thread().is_some_and(|slug| !self.accepting(slug)) {
            return;
        }
        let key = write_key(&cmd);
        match cmd {
            Command::Refresh | Command::Recheck | Command::CreateProject { .. } | Command::OpenProject { .. }
            | Command::SaveInstructions { .. } | Command::UpdateProject { .. } | Command::Revoke { .. }
            | Command::Memory { .. } | Command::Btw { .. } | Command::ImprovePrompt { .. } | Command::Routing { .. } | Command::AddLibrary { .. }
            | Command::RemoveLibrary { .. } | Command::Pause { .. } | Command::Resume { .. } | Command::Archive { .. }
            | Command::Unarchive { .. } | Command::Delete { .. } | Command::Friction { .. } | Command::Principles { .. } | Command::Diagnostic { .. } | Command::Palette(_)
            | Command::Plan { .. } | Command::ProactiveIdeas { .. } | Command::DismissIdea { .. } | Command::SaveUi(_) | Command::ReportIdle | Command::UpdateConfig(_) | Command::LoadUsageAll | Command::Schedule { .. } | Command::SystemWillSleep | Command::SystemDidWake => {
                self.cmd_project_and_app(cmd, key);
            }
            Command::RouteChoice { .. } | Command::StopCoordinator { .. } | Command::RestartCoordinator { .. }
            | Command::StartThread { .. } | Command::Send { .. } | Command::RemoveQueued { .. } | Command::SendQueuedNow { .. }
            | Command::OpenThread { .. } | Command::AnswerPermission { .. } | Command::AnswerQuestion { .. }
            | Command::AnswerDecision { .. } | Command::Decision { .. } | Command::StopThread { .. } | Command::NudgeThread { .. }
            | Command::ResolveThread { .. } | Command::ReopenThread { .. } | Command::SetThreadModel { .. }
            | Command::ForceStopAndSwitchThreadModel { .. } | Command::ForceStopAndSwitchCoordinator { .. }
            | Command::SwitchParkedModel { .. } | Command::SetThreadQuiet { .. } | Command::SetThreadAutopilot { .. }
            | Command::ResumeAutopilot { .. } | Command::FixVerificationWithAutopilot { .. } | Command::PauseAllAutopilot { .. } | Command::StartSuggestion { .. }
            | Command::ApplyProposal { .. } | Command::ContinueAfterLimit { .. } | Command::ResumeThread { .. }
            | Command::Handoff { .. } | Command::DismissCard { .. } | Command::ContinueImport { .. } => {
                self.cmd_thread_and_coord(cmd, key);
            }
            Command::Comment { .. } | Command::EditDiffLine { .. } | Command::LoadCheckpoints { .. } | Command::Revert { .. }
            | Command::LoadReview { .. } | Command::RunAdvisor { .. } | Command::Merge { .. } | Command::RemoveLink { .. }
            | Command::RestoreLink { .. } | Command::StopWaiting { .. } | Command::RestoreWait { .. } | Command::Pr { .. }
            | Command::SignAndPushPr { .. } | Command::SyncBase { .. } | Command::PushBase { .. } | Command::ForkThread { .. }
            | Command::PreviewLand { .. } | Command::RespondRemote { .. } | Command::ProjectQuery { .. } | Command::MoveBaseToOrigin { .. }
            | Command::RestoreBaseBackup { .. } | Command::AskRebase { .. } | Command::AddCheck { .. }
            | Command::UpdateCheck { .. } | Command::DeleteCheck { .. } | Command::RestoreCheck { .. }
            | Command::CheckFromComment { .. } | Command::UndoSafeguards { .. } => {
                self.cmd_git_review_and_checks(cmd, key);
            }
        }
    }

    fn cmd_project_and_app(&mut self, cmd: Command, key: Option<String>) {
        match cmd {
            Command::Refresh => { self.emit_projects(); self.emit(UiEvent::Providers(self.probes.clone())); }
            Command::Recheck => {
                if self.probe_state.real { self.spawn_probes(true); } else {
                    self.refresh_probes();
                    self.emit(UiEvent::Providers(self.probes.clone()));
                    self.emit_app_settings();
                }
            }
            Command::CreateProject { name, goal, repos, files, explore } => self.create_project(name, goal, repos, files, explore),
            Command::OpenProject { slug } => self.open_project(&slug),
            Command::SaveInstructions { slug, text } => {
                let r = self.store.save_instructions(&slug, &text).map_err(|e| format!("Could not save the instructions: {e}"));
                match &r { Ok(()) => self.emit(UiEvent::Instructions { slug, text }), Err(e) => self.toast(e.clone()) }
                self.report_write(key, r);
            }
            Command::UpdateProject { slug, edit } => { let r = self.update_project(&slug, edit); self.report_write(key, r); }
            Command::Revoke { project, what } => self.revoke(&project, &what),
            Command::Memory { slug, op } => self.cmd_memory(&slug, op, key),
            Command::Btw { slug, op } => match op { BtwOp::Ask(q) => self.run_btw(&slug, q), BtwOp::Cancel => self.cancel_btw(&slug, true) },
            Command::ImprovePrompt { slug, op } => match op {
                ImproveOp::Run { target, draft } => self.run_improve(&slug, target, draft),
                ImproveOp::Cancel { target } => self.cancel_improve(&slug, &target, true),
            },
            Command::Routing { slug, op } => self.handle_routing_op(&slug, op, key),
            Command::AddLibrary { slug, paths, replace } => self.cmd_add_library(&slug, paths, replace),
            Command::RemoveLibrary { slug, id } => { let _ = self.library(&slug).remove(&id); self.emit_library(&slug, Vec::new()); }
            Command::Pause { slug } => self.pause(&slug),
            Command::Resume { slug } => self.resume(&slug),
            Command::Archive { slug } => self.archive(&slug),
            Command::Unarchive { slug } => self.unarchive(&slug),
            Command::Delete { slug, remove_worktrees, skip_teardown } => {
                let wt = match (remove_worktrees, skip_teardown) { (false, _) => maint::DeleteWorktrees::Keep, (true, false) => maint::DeleteWorktrees::Remove, (true, true) => maint::DeleteWorktrees::RemoveWithoutTeardown };
                self.delete(&slug, wt);
            }
            Command::Friction { slug, op } => match op { FrictionOp::Dismiss(e) => self.dismiss_friction(&slug, &e), FrictionOp::DismissAll => self.dismiss_all_friction(&slug), FrictionOp::Restore(es) => self.restore_friction(&slug, &es) },
            Command::Principles { slug, op } => self.handle_principles_op(&slug, op),
            Command::Diagnostic { slug, op } => self.handle_diagnostic_op(&slug, op),
            Command::Palette(PaletteOp::SearchMessages { slug, seq, query }) => self.search_messages(&slug, seq, query),
            Command::Plan { slug, op_id, op } => self.handle_plan_op(&slug, op_id, op),
            Command::ProactiveIdeas { slug, mode } => self.proactive_ideas(&slug, mode),
            Command::DismissIdea { slug, title, undo } => self.dismiss_idea(&slug, &title, undo),
            Command::SaveUi(prefs) => { let _ = self.store.write_json(&self.store.home.join("state.json"), &*prefs); }
            Command::ReportIdle => self.emit(UiEvent::Idle(self.is_idle())),
            Command::UpdateConfig(edit) => self.update_config(edit),
            Command::LoadUsageAll => { let (rows, total, windows) = self.store.usage_all(self.now()); self.emit(UiEvent::UsageAll { rows, total, windows }); }
            Command::Schedule { slug, op } => self.cmd_schedule(&slug, op, key.as_deref()),
            Command::SystemWillSleep => self.on_system_will_sleep(None),
            Command::SystemDidWake => self.on_system_did_wake(),
            Command::RouteChoice { .. } | Command::StopCoordinator { .. } | Command::RestartCoordinator { .. } | Command::StartThread { .. } | Command::Send { .. } | Command::RemoveQueued { .. } | Command::SendQueuedNow { .. } | Command::Comment { .. } | Command::EditDiffLine { .. } | Command::LoadCheckpoints { .. } | Command::Revert { .. } | Command::OpenThread { .. } | Command::AnswerPermission { .. } | Command::AnswerQuestion { .. } | Command::AnswerDecision { .. } | Command::Decision { .. } | Command::StopThread { .. } | Command::NudgeThread { .. } | Command::ResolveThread { .. } | Command::ReopenThread { .. } | Command::SetThreadModel { .. } | Command::ForceStopAndSwitchThreadModel { .. } | Command::ForceStopAndSwitchCoordinator { .. } | Command::SwitchParkedModel { .. } | Command::SetThreadQuiet { .. } | Command::SetThreadAutopilot { .. } | Command::ResumeAutopilot { .. } | Command::FixVerificationWithAutopilot { .. } | Command::PauseAllAutopilot { .. } | Command::StartSuggestion { .. } | Command::ApplyProposal { .. } | Command::LoadReview { .. } | Command::RunAdvisor { .. } | Command::Merge { .. } | Command::RemoveLink { .. } | Command::RestoreLink { .. } | Command::StopWaiting { .. } | Command::RestoreWait { .. } | Command::Pr { .. } | Command::SignAndPushPr { .. } | Command::SyncBase { .. } | Command::PushBase { .. } | Command::ForkThread { .. } | Command::PreviewLand { .. } | Command::RespondRemote { .. } | Command::ProjectQuery { .. } | Command::MoveBaseToOrigin { .. } | Command::RestoreBaseBackup { .. } | Command::AskRebase { .. } | Command::ContinueAfterLimit { .. } | Command::ResumeThread { .. } | Command::Handoff { .. } | Command::DismissCard { .. } | Command::ContinueImport { .. } | Command::AddCheck { .. } | Command::UpdateCheck { .. } | Command::DeleteCheck { .. } | Command::RestoreCheck { .. } | Command::CheckFromComment { .. } | Command::UndoSafeguards { .. } => eprintln!("loom-hub: misrouted command in cmd_project_and_app"),
        }
    }

    fn cmd_add_library(&mut self, slug: &str, paths: Vec<PathBuf>, replace: bool) {
        let now = self.now();
        match self.library(slug).add_paths(&paths, replace, now) {
            Ok(out) => {
                if !out.skipped.is_empty() {
                    self.toast(format!("Skipped {} item(s): {}", out.skipped.len(), clip(&out.skipped.join(", "), 160)));
                }
                self.emit_library(slug, out.clashes);
            }
            Err(e) => self.toast(format!("Could not add context: {e}")),
        }
    }

    fn cmd_memory(&mut self, slug: &str, op: MemoryOp, key: Option<String>) {
        match op {
            MemoryOp::SaveFile { file, text } => {
                let now = self.now();
                let r = self.memory(slug).write_file(&file, &text, now).map_err(|e| format!("Could not save memory: {e}"));
                self.emit_memory(slug);
                self.report_write(key, r);
            }
            MemoryOp::DeleteFile { file } => {
                let now = self.now();
                let _ = self.memory(slug).delete_file(&file, now);
                self.emit_memory(slug);
            }
            MemoryOp::Undo => {
                match self.memory(slug).undo() {
                    Ok(Some(f)) => self.toast(format!("Restored {f}")),
                    Ok(None) => self.toast("Nothing to undo"),
                    Err(e) => self.toast(format!("Undo failed: {e}")),
                }
                self.emit_memory(slug);
            }
        }
    }

    fn cmd_thread_and_coord(&mut self, cmd: Command, key: Option<String>) {
        match cmd {
            Command::RouteChoice { slug, entry, choice } => self.route_choice(&slug, entry, choice),
            Command::StopCoordinator { slug } => self.stop_coordinator(&slug, "Stopped."),
            Command::RestartCoordinator { slug } => self.restart_coordinator(&slug),
            Command::StartThread { slug, title, prompt, repo } => { self.start_thread(&slug, NewThread { repo: repo.as_deref(), ..NewThread::new(&title, &prompt, ThreadOrigin::User) }); }
            Command::Send { slug, target: Target::Coordinator, text, mode } => self.send_user(&slug, text, mode),
            Command::Send { slug, target: Target::Thread(tid), text, mode } => {
                if mode == SendMode::Interrupt || !self.awaits_answer(&slug, &tid) {
                    self.pause_thread_autopilot_by_user(&slug, &tid);
                }
                if mode != SendMode::Interrupt {
                    self.mark_user_driven(&slug, &tid);
                }
                self.send_thread_with(&slug, &tid, &text, mode);
            }
            Command::RemoveQueued { slug, target: Target::Thread(tid), id } => self.remove_queued(&slug, &tid, id),
            Command::RemoveQueued { slug, target: Target::Coordinator, id } => self.remove_held(&slug, id),
            Command::SendQueuedNow { slug, tid, id } => self.send_queued_now(&slug, &tid, id),
            Command::OpenThread { slug, tid } => self.open_thread(&slug, &tid),
            Command::AnswerPermission { slug, tid, req, choice } => {
                let r = self.answer_permission(&slug, &tid, &req, choice);
                if let Err(e) = &r { self.toast(e.clone()); }
                self.report_write(key, r);
            }
            Command::AnswerQuestion { slug, tid, req, answers } => self.answer_question(&slug, &tid, &req, answers),
            Command::AnswerDecision { slug, tid, n, pick } => self.answer_decision(&slug, &tid, n, pick),
            Command::Decision { slug, tid, n, op } => self.handle_decision(&slug, &tid, n, op),
            Command::StopThread { slug, tid } => { self.pause_thread_autopilot_by_user(&slug, &tid); let r = self.stop_thread(&slug, &tid); self.report_write(key, r); }
            Command::NudgeThread { slug, tid } => self.nudge_thread(&slug, &tid),
            Command::ResolveThread { slug, tid } => { let r = self.resolve_thread(&slug, &tid); self.report_write(key, r); }
            Command::ReopenThread { slug, tid } => self.set_state(&slug, &tid, &crate::thread_fsm::Ev::Reopen),
            Command::SetThreadModel { slug, tid, model, effort } => self.set_thread_model(&slug, &tid, model, effort),
            Command::ForceStopAndSwitchThreadModel { slug, tid, model, effort } => self.force_stop_and_switch_thread_model(&slug, &tid, model, effort),
            Command::ForceStopAndSwitchCoordinator { slug, choice } => self.force_stop_and_switch_coordinator(&slug, choice),
            Command::SwitchParkedModel { slug, tid, model, effort } => self.switch_parked_model(&slug, &tid, model, effort),
            Command::SetThreadQuiet { slug, tid, quiet } => { if let Some(t) = self.thread_mut(&slug, &tid) { t.quiet = quiet; } self.save_thread(&slug, &tid); self.emit_threads(&slug); }
            Command::SetThreadAutopilot { slug, tid, autopilot } => self.set_thread_autopilot(&slug, &tid, autopilot),
            Command::ResumeAutopilot { slug, tid, mode } => self.resume_thread_autopilot(&slug, &tid, mode),
            Command::FixVerificationWithAutopilot { slug, tid } => self.fix_verification_with_autopilot(&slug, &tid),
            Command::PauseAllAutopilot { slug } => self.pause_all_autopilot(&slug),
            Command::StartSuggestion { slug, entry, index } => self.start_suggestion(&slug, entry, index),
            Command::ApplyProposal { slug, entry, apply } => self.apply_proposal(&slug, entry, apply),
            Command::ContinueAfterLimit { slug, tid } => self.resume_from_park(&slug, &tid, false, None),
            Command::ResumeThread { slug, tid } => self.resume_thread(&slug, &tid),
            Command::Handoff { slug, tid, to } => self.start_handoff(&slug, &tid, to),
            Command::DismissCard { slug, entry } => self.dismiss_card(&slug, entry),
            Command::ContinueImport { slug, tid } => self.continue_import(&slug, &tid),
            Command::Refresh | Command::Recheck | Command::CreateProject { .. } | Command::OpenProject { .. } | Command::Comment { .. } | Command::EditDiffLine { .. } | Command::LoadCheckpoints { .. } | Command::Revert { .. } | Command::SaveInstructions { .. } | Command::UpdateProject { .. } | Command::Revoke { .. } | Command::Memory { .. } | Command::Btw { .. } | Command::ImprovePrompt { .. } | Command::Routing { .. } | Command::AddLibrary { .. } | Command::RemoveLibrary { .. } | Command::LoadReview { .. } | Command::RunAdvisor { .. } | Command::Merge { .. } | Command::RemoveLink { .. } | Command::RestoreLink { .. } | Command::StopWaiting { .. } | Command::RestoreWait { .. } | Command::Pr { .. } | Command::SignAndPushPr { .. } | Command::SyncBase { .. } | Command::PushBase { .. } | Command::ForkThread { .. } | Command::PreviewLand { .. } | Command::RespondRemote { .. } | Command::ProjectQuery { .. } | Command::MoveBaseToOrigin { .. } | Command::RestoreBaseBackup { .. } | Command::AskRebase { .. } | Command::Pause { .. } | Command::Resume { .. } | Command::Archive { .. } | Command::Unarchive { .. } | Command::Delete { .. } | Command::AddCheck { .. } | Command::UpdateCheck { .. } | Command::DeleteCheck { .. } | Command::RestoreCheck { .. } | Command::CheckFromComment { .. } | Command::UndoSafeguards { .. } | Command::Friction { .. } | Command::Principles { .. } | Command::Diagnostic { .. } | Command::Palette(_) | Command::Plan { .. } | Command::ProactiveIdeas { .. } | Command::DismissIdea { .. } | Command::SaveUi(_) | Command::ReportIdle | Command::UpdateConfig(_) | Command::LoadUsageAll | Command::Schedule { .. } | Command::SystemWillSleep | Command::SystemDidWake => eprintln!("loom-hub: misrouted command in cmd_threads_and_coord"),
        }
    }

    fn cmd_git_review_and_checks(&mut self, cmd: Command, key: Option<String>) {
        match cmd {
            Command::Comment { slug, tid, op } => match op {
                crate::comments::CommentOp::Add { path, side, line, end_line, line_text, text } => self.add_comment(&slug, &tid, path, side, line, end_line, line_text, text),
                crate::comments::CommentOp::SetState { id, resolved } => self.set_comment_state(&slug, &tid, id, resolved),
                crate::comments::CommentOp::Delete { id } => self.delete_comment(&slug, &tid, id),
                crate::comments::CommentOp::Send => self.send_comments(&slug, &tid),
            },
            Command::EditDiffLine { slug, tid, path, line, expected, replacement } => self.edit_diff_line(&slug, &tid, path, line, expected, replacement),
            Command::LoadCheckpoints { slug, tid } => { self.drain_completed_checkpoints(); self.emit_checkpoints(&slug, &tid); }
            Command::Revert { slug, tid, id, what } => self.revert(&slug, &tid, id, what),
            Command::LoadReview { slug, tid } => self.load_review(&slug, &tid),
            Command::RunAdvisor { slug, tid } => self.run_advisor(&slug, &tid),
            Command::Merge { slug, tid, target } => self.merge(&slug, &tid, target),
            Command::RemoveLink { slug, tid, on } => { self.remove_link(&slug, &tid, &on); }
            Command::RestoreLink { slug, tid, link } => self.restore_link(&slug, &tid, link),
            Command::StopWaiting { slug, tid, on } => { self.stop_waiting(&slug, &tid, &on); }
            Command::RestoreWait { slug, tid, wait } => self.restore_wait(&slug, &tid, wait),
            Command::Pr { slug, op } => match op {
                PrOp::Open { tid } => self.open_pr(&slug, &tid),
                PrOp::Refresh { tid } => self.refresh_pr(&slug, &tid),
                PrOp::MarkReady { tid } => self.mark_pr_ready(&slug, &tid),
                PrOp::Checkout { repo, pr_ref, prompt } => self.checkout_pr(&slug, repo.as_deref(), &pr_ref, prompt.as_deref()),
            },
            Command::SignAndPushPr { slug, tid } => self.sign_and_push_pr(&slug, &tid),
            Command::SyncBase { slug, repo } => self.sync_base(&slug, repo.as_deref()),
            Command::PushBase { slug, repo } => self.push_base(&slug, repo.as_deref()),
            Command::ForkThread { slug, tid, prompt } => { let _ = self.fork_thread(&slug, &tid, prompt.as_deref()); }
            Command::PreviewLand { slug, tid } => self.preview_land(&slug, &tid),
            Command::RespondRemote { slug, op_id, approve } => self.respond_remote(&slug, &op_id, approve),
            Command::ProjectQuery { slug, op } => match op {
                ProjectQueryOp::Respond { query_id, approve, trust_pair } => self.respond_project_query(&slug, &query_id, approve.then_some(trust_pair)),
                ProjectQueryOp::FollowUp { target, question, reply_to, quote } => { let _ = self.follow_up_project_query(&slug, &target, &question, reply_to, quote); }
            },
            Command::MoveBaseToOrigin { slug, repo, expected_local, expected_remote } => self.move_base_to_origin(&slug, &repo, &expected_local, &expected_remote),
            Command::RestoreBaseBackup { slug, repo, base, backup_ref, expected_current } => self.restore_base_backup(&slug, &repo, &base, &backup_ref, &expected_current),
            Command::AskRebase { slug, tid } => self.ask_rebase(&slug, &tid),
            Command::AddCheck { slug, tid, text } => { self.add_check(&slug, &tid, &text); }
            Command::UpdateCheck { slug, tid, id, patch } => { let r = self.update_check(&slug, &tid, id, patch); self.report_write(key, r); }
            Command::DeleteCheck { slug, tid, id } => self.delete_check(&slug, &tid, id),
            Command::RestoreCheck { slug, tid, check } => self.restore_check(&slug, &tid, *check),
            Command::CheckFromComment { slug, tid, comment } => self.check_from_comment(&slug, &tid, comment),
            Command::UndoSafeguards { slug, entry } => self.undo_safeguards(&slug, entry),
            Command::Refresh | Command::Recheck | Command::CreateProject { .. } | Command::OpenProject { .. } | Command::RouteChoice { .. }
            | Command::StopCoordinator { .. } | Command::RestartCoordinator { .. } | Command::StartThread { .. } | Command::Send { .. }
            | Command::RemoveQueued { .. } | Command::SendQueuedNow { .. } | Command::OpenThread { .. } | Command::AnswerPermission { .. }
            | Command::AnswerQuestion { .. } | Command::AnswerDecision { .. } | Command::Decision { .. } | Command::StopThread { .. } | Command::NudgeThread { .. }
            | Command::ResolveThread { .. } | Command::ReopenThread { .. } | Command::SetThreadModel { .. } | Command::ForceStopAndSwitchThreadModel { .. }
            | Command::ForceStopAndSwitchCoordinator { .. } | Command::SwitchParkedModel { .. } | Command::SetThreadQuiet { .. }
            | Command::SetThreadAutopilot { .. } | Command::ResumeAutopilot { .. } | Command::FixVerificationWithAutopilot { .. } | Command::PauseAllAutopilot { .. } | Command::StartSuggestion { .. }
            | Command::ApplyProposal { .. } | Command::SaveInstructions { .. } | Command::UpdateProject { .. } | Command::Revoke { .. }
            | Command::Memory { .. } | Command::Btw { .. } | Command::ImprovePrompt { .. } | Command::Routing { .. } | Command::AddLibrary { .. } | Command::RemoveLibrary { .. }
            | Command::ContinueAfterLimit { .. } | Command::ResumeThread { .. } | Command::Pause { .. } | Command::Resume { .. }
            | Command::Archive { .. } | Command::Unarchive { .. } | Command::Delete { .. } | Command::Handoff { .. } | Command::DismissCard { .. }
            | Command::ContinueImport { .. } | Command::Friction { .. } | Command::Principles { .. } | Command::Diagnostic { .. } | Command::Palette(_) | Command::Plan { .. } | Command::ProactiveIdeas { .. } | Command::DismissIdea { .. } | Command::SaveUi(_)
            | Command::ReportIdle | Command::UpdateConfig(_) | Command::LoadUsageAll | Command::Schedule { .. } | Command::SystemWillSleep | Command::SystemDidWake => eprintln!("loom-hub: misrouted command in cmd_git_review_and_checks"),
        }
    }

    /// Is the project accepting new work? Paused and archived projects refuse, with a reason.
    pub(crate) fn accepting(&self, slug: &str) -> bool {
        match self.projects.get(slug).map(|p| p.meta.status) {
            Some(ProjectStatus::Active) => true,
            Some(ProjectStatus::Paused) => {
                self.toast("This project is paused. Resume it to send messages.");
                false
            }
            _ => {
                self.toast("This project is not available.");
                false
            }
        }
    }

    /// Revoke a project grant: an outside grant by id, or an always-allowed tool. Saved and shown
    /// at once; a request already allowed by it stays allowed.
    fn revoke(&mut self, slug: &str, what: &Revoke) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        let before = (p.meta.outside_grants.len(), p.meta.always_allow_tools.len(), p.meta.permission_policy.rules.len());
        match what {
            Revoke::Grant(id) => p.meta.outside_grants.retain(|g| g.id != *id),
            Revoke::AlwaysAllow(tool) => p.meta.always_allow_tools.retain(|x| x != tool),
            Revoke::PermissionRule(id) => { p.meta.permission_policy.revoke_rule(id); }
        }
        if before == (p.meta.outside_grants.len(), p.meta.always_allow_tools.len(), p.meta.permission_policy.rules.len()) {
            self.toast("That grant was already revoked.");
            return;
        }
        let meta = p.meta.clone();
        self.save_project(slug);
        self.emit(UiEvent::Project(meta));
    }

    fn update_project(&mut self, slug: &str, edit: ProjectEdit) -> Result<(), String> {
        let Some(prev_eff) = self.eff_of(slug) else { return Err("This project is not available.".into()) };
        let Some(p) = self.projects.get_mut(slug) else { return Err("This project is not available.".into()) };
        let m = &mut p.meta;
        let choice = |v: AgentChoice| Some(AgentChoice { provider: crate::model::valid_provider(&v.provider), ..v });
        // Setting a value makes it this project's override, even when it equals the Loom default.
        match edit {
            ProjectEdit::Name(v) => {
                if !v.trim().is_empty() {
                    m.name = v.trim().to_owned();
                }
            }
            // Only an icon from the built-in set is stored; anything else means the default.
            ProjectEdit::Icon(v) => m.icon = crate::icons::validate(&v),
            ProjectEdit::Goal(v) => m.goal = v,
            ProjectEdit::Reset(fields) => fields.into_iter().for_each(|f| m.clear_override(f)),
            ProjectEdit::Coordinator(v) => m.coordinator = choice(v),
            ProjectEdit::Threads(v) => m.threads = choice(v),
            ProjectEdit::Advisor(v) => m.advisor = choice(v),
            ProjectEdit::AdvisorReview(v) => m.advisor_review = Some(v),
            ProjectEdit::PermissionMode(v) => m.permission_mode = Some(v),
            ProjectEdit::PermissionPolicy(v) => m.permission_policy = v,
            ProjectEdit::AddPermissionRule(r) => m.permission_policy.upsert_rule(r),
            ProjectEdit::MaxParallelThreads(v) => m.max_parallel_threads = Some(v.clamp(1, HARD_MAX_PARALLEL)),
            ProjectEdit::RequireGoAhead(v) => m.require_go_ahead = Some(v),
            ProjectEdit::AutoContinueOnLimit(v) => m.auto_continue_on_limit = Some(v),
            ProjectEdit::MemoryEnabled(v) => m.memory_enabled = Some(v),
            ProjectEdit::Notifications(v) => m.notifications = Some(v),
            ProjectEdit::PullRequests(v) => m.pull_requests = Some(v),
            ProjectEdit::PrLandingMode(v) => m.pr_landing_mode = Some(v),
            ProjectEdit::SafeguardNudge(v) => m.safeguard_nudge = Some(v),
            ProjectEdit::Autopilot(v) => m.autopilot = Some(v),
            ProjectEdit::AutopilotAdvisorThreshold(v) => m.autopilot_advisor_threshold = Some(v),
            ProjectEdit::AutopilotMaxLoops(v) => m.autopilot_max_loops = Some(crate::autopilot::clamp_max_loops(v)),
            ProjectEdit::AutopilotFixVerification(v) => m.autopilot_fix_verification = Some(v),
            ProjectEdit::AutopilotRebasePolicy(v) => m.autopilot_rebase_policy = Some(v),
            ProjectEdit::Repos(v) => m.repos = v,
            ProjectEdit::Env(v) => m.env = v,
            ProjectEdit::PreTool(v) => {
                // A policy script that cannot run is refused before anything changes.
                let v = v.trim();
                if !v.is_empty() {
                    crate::model::check_pre_tool(v)?;
                }
                m.pre_tool = (!v.is_empty()).then(|| v.to_owned());
            }
            ProjectEdit::WorktreeRoot(v) => m.worktree_root = v.map(|r| r.trim().to_owned()).filter(|r| !r.is_empty()),
            ProjectEdit::FreezeNewThreads(v) => m.freeze_new_threads = v,
            ProjectEdit::PromptSnapshots(v) => m.prompt_snapshots = v,
            ProjectEdit::LandInOrder(v) => m.land_in_order = v,
            ProjectEdit::CrossProjectPolicy(v) => m.cross_project_policy = Some(v),
            ProjectEdit::TrustedQueryPairs(v) => m.trusted_query_pairs = v,
        }
        let meta = m.clone();
        // What is on screen follows what is in memory either way; a failed save says so beside
        // the control instead of passing for saved.
        let saved = self.try_save_project(slug);
        let new_eff = self.eff(&meta);
        self.emit(UiEvent::Project(meta));
        self.emit_projects();
        self.on_project_autopilot_changed(slug, &prev_eff, &new_eff);
        self.on_project_routing_changed(slug, &prev_eff, &new_eff);
        self.start_queued();
        saved
    }
}

/// Test and tooling support: a sink that collects events for inspection.
pub fn channel_sink() -> (Sink, Receiver<UiEvent>) {
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    (Box::new(move |ev| drop(tx.lock().unwrap_or_else(|e| e.into_inner()).send(ev))), rx)
}

struct LoadedThread {
    meta: ThreadMeta,
    scan: maint::TranscriptScan,
    persisted_head: Option<String>,
    save_err: Option<String>,
    deferred_head: Option<anyhow::Result<String>>,
    checks: Vec<crate::checks::Check>,
}

struct ProjectDiskScan {
    turn_seq: u64,
    loaded: Vec<LoadedThread>,
    conv: Vec<ConvEntry>,
    running_turns: Vec<(PathBuf, serde_json::Value)>,
    uncertain: Vec<String>,
    checkin: away::CheckIn,
    held: Vec<HeldMessage>,
}

enum LoadWork {
    Thread(usize),
    Turns(usize, usize),
    Conv,
    Misc,
}

fn build_load_work(n_threads: usize, n_turns: usize) -> Vec<LoadWork> {
    const TURN_CHUNK: usize = 16;
    let mut work = Vec::with_capacity(n_threads + n_turns.div_ceil(TURN_CHUNK) + 2);
    work.push(LoadWork::Conv);
    work.push(LoadWork::Misc);
    let (mut ti, mut ui) = (0usize, 0usize);
    while ti < n_threads || ui < n_turns {
        if ui < n_turns {
            let end = (ui + TURN_CHUNK).min(n_turns);
            work.push(LoadWork::Turns(ui, end));
            ui = end;
        }
        for _ in 0..4 {
            if ti < n_threads {
                work.push(LoadWork::Thread(ti));
                ti += 1;
            }
        }
    }
    work
}

fn load_one_thread_disk(
    store: &Store,
    slug: &str,
    td: &std::path::Path,
    resolver: &crate::git::HeadResolver,
    collect_checks: bool,
    bufs: &mut (Vec<u8>, Vec<u8>, PathBuf),
) -> Option<LoadedThread> {
    let (small_buf, tr_buf, pbuf) = bufs;
    pbuf.clear();
    pbuf.push(td);
    pbuf.push("thread.json");
    let bytes = maint::read_file_reusing(pbuf, small_buf)?;
    let meta = serde_json::from_slice::<ThreadMeta>(bytes).ok()?;
    let kind = meta.state.kind();
    pbuf.set_file_name("transcript.jsonl");
    let scan = maint::scan_transcript_into(pbuf, kind, tr_buf);
    let live_head = meta.branch().map(|_| resolver.resolve(std::path::Path::new(&meta.cwd)));
    let waiting_legacy = meta.read_only() && (kind == StateKind::Queued || meta.state.retry().is_some());
    let quiet_meta = !waiting_legacy
        && matches!(scan, maint::TranscriptScan::Quiet { .. })
        && !matches!(kind, StateKind::Working | StateKind::Landing | StateKind::Queued | StateKind::WaitingOnYou);
    let (mut persisted_head, mut save_err, mut deferred_head) = (None, None, None);
    if let Some(live) = live_head {
        if quiet_meta {
            if let Ok(h) = live
                && meta.git.head.as_deref() != Some(h.as_str())
            {
                let mut updated = meta.clone();
                updated.git.head = Some(h.clone());
                if let Err(e) = store.save_thread_cached_head(slug, &updated) {
                    save_err = Some(e.to_string());
                }
                persisted_head = Some(h);
            }
        } else {
            deferred_head = Some(live);
        }
    }
    let checks = if collect_checks {
        pbuf.set_file_name("checks.json");
        maint::read_file_reusing(pbuf, small_buf).and_then(|b| serde_json::from_slice(b).ok()).unwrap_or_default()
    } else {
        Vec::new()
    };
    Some(LoadedThread { meta, scan, persisted_head, save_err, deferred_head, checks })
}

fn scan_project_disk(store: &Store, slug: &str, mono_now: MonoInstant, collect_checks: bool) -> ProjectDiskScan {
    let proj_dir = store.project_dir(slug);
    let turns_dir = proj_dir.join("coordinator/turns");
    let ledger = proj_dir.join("dispatch.jsonl");
    let held_path = proj_dir.join("coordinator/held.json");
    let thread_dirs: Vec<PathBuf> = std::fs::read_dir(proj_dir.join("threads")).map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    let (turn_seq, turn_names): (u64, Vec<std::ffi::OsString>) = std::fs::read_dir(&turns_dir).map(|rd| {
        let (mut count, mut names) = (0u64, Vec::new());
        for entry in rd {
            count += 1;
            if let Ok(e) = entry { names.push(e.file_name()); }
        }
        (count, names)
    }).unwrap_or_default();
    #[cfg(unix)]
    let turn_dirfd = (!turn_names.is_empty()).then(|| maint::TurnDirFd::open(&turns_dir)).flatten();
    let work = build_load_work(thread_dirs.len(), turn_names.len());
    let head_resolver = crate::git::HeadResolver::new();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).min(6).min(work.len().max(1));
    let loaded_threads: Mutex<Vec<LoadedThread>> = Mutex::new(Vec::with_capacity(thread_dirs.len()));
    let running_turns: Mutex<Vec<(PathBuf, serde_json::Value)>> = Mutex::new(Vec::new());
    let conv_out: Mutex<Vec<ConvEntry>> = Mutex::new(Vec::new());
    let misc_out: Mutex<Option<LoadMisc>> = Mutex::new(None);
    let run_worker = || {
        let (mut local_threads, mut local_turns) = (Vec::new(), Vec::new());
        let mut bufs = (vec![0u8; 8 * 1024], vec![0u8; 64 * 1024], PathBuf::with_capacity(256));
        while let Some(task) = work.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
            match *task {
                LoadWork::Thread(i) => {
                    if let Some(t) = load_one_thread_disk(store, slug, &thread_dirs[i], &head_resolver, collect_checks, &mut bufs) {
                        local_threads.push(t);
                    }
                }
                LoadWork::Turns(a, b) => {
                    for name in &turn_names[a..b] {
                        #[cfg(unix)]
                        let hit = maint::check_turn_entry(&turns_dir, turn_dirfd.as_ref(), name);
                        #[cfg(not(unix))]
                        let hit = maint::check_turn_entry(&turns_dir, name);
                        if let Some(found) = hit { local_turns.push(found); }
                    }
                }
                LoadWork::Conv => *conv_out.lock().unwrap_or_else(|e| e.into_inner()) = store.read_rows(&store.conversation_path(slug)),
                LoadWork::Misc => *misc_out.lock().unwrap_or_else(|e| e.into_inner()) = Some(LoadMisc {
                    uncertain: maint::scan_uncertain_dispatches(&ledger),
                    checkin: away::CheckIn::load(store, slug, mono_now),
                    held: store.read_json(&held_path).unwrap_or_default(),
                }),
            }
        }
        if !local_threads.is_empty() { loaded_threads.lock().unwrap_or_else(|e| e.into_inner()).extend(local_threads); }
        if !local_turns.is_empty() { running_turns.lock().unwrap_or_else(|e| e.into_inner()).extend(local_turns); }
    };
    run_scoped_workers(workers, run_worker);
    let mut loaded = loaded_threads.into_inner().unwrap_or_else(|e| e.into_inner());
    loaded.sort_by(|a, b| a.meta.id.cmp(&b.meta.id));
    let LoadMisc { uncertain, checkin, held } = misc_out.into_inner().unwrap_or_else(|e| e.into_inner()).unwrap_or(LoadMisc { uncertain: Vec::new(), checkin: away::CheckIn::default(), held: Vec::new() });
    ProjectDiskScan { turn_seq, loaded, conv: conv_out.into_inner().unwrap_or_else(|e| e.into_inner()), running_turns: running_turns.into_inner().unwrap_or_else(|e| e.into_inner()), uncertain, checkin, held }
}

struct LoadMisc {
    uncertain: Vec<String>,
    checkin: away::CheckIn,
    held: Vec<HeldMessage>,
}

fn run_scoped_workers<F: Fn() + Sync>(workers: usize, work_fn: F) {
    if workers <= 1 {
        work_fn();
    } else {
        std::thread::scope(|s| {
            let handles: Vec<_> = (0..workers - 1).map(|_| s.spawn(&work_fn)).collect();
            work_fn();
            for h in handles {
                if h.join().is_err() {
                    eprintln!("loom-hub: project worker thread panicked");
                }
            }
        });
    }
}

struct OpenProjectInputs<'a> {
    store: &'a Store,
    slug: &'a str,
    mem: &'a Memory,
    lib: &'a crate::library::Library,
    candidates: &'a [(String, String, Option<String>)],
    all_tids: &'a [String],
    board_tids: &'a [String],
    running_advisors: &'a HashMap<String, crate::advisor::AdvisorRecord>,
}

type ThreadChecks = (String, Vec<crate::checks::Check>);
type ThreadAdvisor = (String, crate::advisor::AdvisorRecord);

struct OpenProjectDisk {
    resolved: Vec<anyhow::Result<String>>,
    checks: Vec<ThreadChecks>,
    advisors: Vec<ThreadAdvisor>,
    usage: Vec<UsageRow>,
    board_comments: Vec<(String, Vec<crate::comments::DiffComment>)>,
    instructions: String,
    plan: (String, crate::plan::PlanMeta),
    mem: (String, Vec<(String, String)>, usize),
    lib_items: Vec<crate::model::LibItem>,
    friction: Vec<FrictionEntry>,
}

enum OpenTask {
    Git(usize, usize),
    Checks(usize, usize),
    Usage,
    Comments,
    Misc,
}

fn load_open_checks_chunk(
    inp: &OpenProjectInputs<'_>,
    tids: &[String],
    check_buf: &mut Vec<u8>,
) -> (Vec<ThreadChecks>, Vec<ThreadAdvisor>) {
    let (mut chk, mut adv) = (Vec::new(), Vec::new());
    for tid in tids {
        let items: Vec<crate::checks::Check> = maint::read_file_reusing(&inp.store.checks_path(inp.slug, tid), check_buf)
            .and_then(|b| serde_json::from_slice(b).ok())
            .unwrap_or_default();
        if !items.is_empty() {
            chk.push((tid.clone(), items));
        }
        if let Some(rec) = inp.running_advisors.get(tid) {
            adv.push((tid.clone(), rec.clone()));
        } else if let Some(rec) = maint::read_file_reusing(&inp.store.advisor_path(inp.slug, tid), check_buf)
            .and_then(|b| serde_json::from_slice::<crate::advisor::AdvisorRecord>(b).ok())
        {
            adv.push((tid.clone(), rec));
        }
    }
    (chk, adv)
}

fn flatten_sorted_parts<T>(parts: Mutex<Vec<(usize, Vec<T>)>>) -> Vec<T> {
    let mut p = parts.into_inner().unwrap_or_else(|e| e.into_inner());
    p.sort_by_key(|(a, _)| *a);
    p.into_iter().flat_map(|(_, v)| v).collect()
}

fn load_open_project_disk(inp: &OpenProjectInputs<'_>) -> Option<OpenProjectDisk> {
    let resolver = crate::git::HeadResolver::new();
    let mut tasks = vec![OpenTask::Misc, OpenTask::Usage, OpenTask::Comments];
    for start in (0..inp.candidates.len()).step_by(12) { tasks.push(OpenTask::Git(start, (start + 12).min(inp.candidates.len()))); }
    for start in (0..inp.all_tids.len()).step_by(32) { tasks.push(OpenTask::Checks(start, (start + 32).min(inp.all_tids.len()))); }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).min(4).min(tasks.len().max(1));
    let git_parts: Mutex<Vec<(usize, Vec<anyhow::Result<String>>)>> = Mutex::new(Vec::new());
    let check_parts: Mutex<Vec<(usize, Vec<ThreadChecks>)>> = Mutex::new(Vec::new());
    let advisor_parts: Mutex<Vec<(usize, Vec<ThreadAdvisor>)>> = Mutex::new(Vec::new());
    let usage_out: Mutex<Vec<UsageRow>> = Mutex::new(Vec::new());
    let comments_out: Mutex<Vec<(String, Vec<crate::comments::DiffComment>)>> = Mutex::new(Vec::new());
    let misc_out: Mutex<Option<_>> = Mutex::new(None);
    run_scoped_workers(workers, || {
        let mut check_buf = vec![0u8; 8 * 1024];
        while let Some(task) = tasks.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
            match *task {
                OpenTask::Git(a, b) => {
                    let res = inp.candidates[a..b].iter().map(|(_, cwd, _)| resolver.resolve(std::path::Path::new(cwd.as_str()))).collect();
                    git_parts.lock().unwrap_or_else(|e| e.into_inner()).push((a, res));
                }
                OpenTask::Checks(a, b) => {
                    let (chk, adv) = load_open_checks_chunk(inp, &inp.all_tids[a..b], &mut check_buf);
                    if !chk.is_empty() { check_parts.lock().unwrap_or_else(|e| e.into_inner()).push((a, chk)); }
                    if !adv.is_empty() { advisor_parts.lock().unwrap_or_else(|e| e.into_inner()).push((a, adv)); }
                }
                OpenTask::Usage => *usage_out.lock().unwrap_or_else(|e| e.into_inner()) = inp.store.read_jsonl(&inp.store.project_dir(inp.slug).join("usage.jsonl")),
                OpenTask::Comments => {
                    let res = inp.board_tids.iter().filter_map(|tid| {
                        let items: Vec<crate::comments::DiffComment> = inp.store.read_json(&inp.store.thread_dir(inp.slug, tid).join("comments.json")).unwrap_or_default();
                        (!items.is_empty()).then(|| (tid.clone(), items))
                    }).collect();
                    *comments_out.lock().unwrap_or_else(|e| e.into_inner()) = res;
                }
                OpenTask::Misc => *misc_out.lock().unwrap_or_else(|e| e.into_inner()) = Some((
                    inp.store.instructions(inp.slug),
                    inp.store.plan(inp.slug),
                    (inp.mem.index(), inp.mem.all_editable_files(), inp.mem.history_len()),
                    inp.lib.items(),
                    inp.store.friction(inp.slug),
                )),
            }
        }
    });
    let (instructions, plan, mem, lib_items, friction) = misc_out.into_inner().unwrap_or_else(|e| e.into_inner())?;
    Some(OpenProjectDisk {
        resolved: flatten_sorted_parts(git_parts),
        checks: flatten_sorted_parts(check_parts),
        advisors: flatten_sorted_parts(advisor_parts),
        usage: usage_out.into_inner().unwrap_or_else(|e| e.into_inner()),
        board_comments: comments_out.into_inner().unwrap_or_else(|e| e.into_inner()),
        instructions, plan, mem, lib_items, friction,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    struct StubProvider {
        id: &'static str,
        bin: PathBuf,
        starts: Arc<AtomicUsize>,
        launched_bins: Arc<Mutex<Vec<PathBuf>>>,
    }

    impl Provider for StubProvider {
        fn id(&self) -> &'static str {
            self.id
        }
        fn probe(&self) -> Probe {
            Probe::default()
        }
        fn oneshot(
            &self,
            _req: &loom_engine::Oneshot,
            _on_event: &mut dyn FnMut(loom_engine::AgentEvent),
            _on_cancel: &mut dyn FnMut(Arc<dyn loom_engine::Cancel>),
        ) -> anyhow::Result<loom_engine::TurnEnd> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            self.launched_bins.lock().unwrap_or_else(|e| e.into_inner()).push(self.bin.clone());
            anyhow::bail!("stub oneshot recorded (bin={})", self.bin.display())
        }
        fn open(
            &self,
            _spec: &loom_engine::SessionSpec,
            _on_event: Box<dyn FnMut(loom_engine::AgentEvent) + Send>,
        ) -> anyhow::Result<Box<dyn Session>> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            self.launched_bins.lock().unwrap_or_else(|e| e.into_inner()).push(self.bin.clone());
            anyhow::bail!("stub open recorded (bin={})", self.bin.display())
        }
    }

    #[test]
    fn send_right_after_startup_waits_for_probes_done() {
        let dir = std::env::temp_dir().join(format!("loom-probes-gate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let starts = Arc::new(AtomicUsize::new(0));
        let launched_bins = Arc::new(Mutex::new(Vec::new()));
        let stub: Arc<dyn Provider> = Arc::new(StubProvider { id: "pi", bin: PathBuf::from("/plain/pi"), starts: Arc::clone(&starts), launched_bins: Arc::clone(&launched_bins) });
        let (sink, _rx) = channel_sink();
        let mut opts = HubOptions::new(&dir, sink);
        opts.providers = Some(vec![Arc::clone(&stub)]);
        let (tx, _rx_hub) = mpsc::channel();
        let mut hub = Hub::new(opts, tx);
        hub.probe_state.ready = false;
        hub.create_project("Demo".into(), String::new(), Vec::new(), Vec::new(), false);
        let slug = hub.projects.keys().next().unwrap().clone();

        assert!(hub.provider_for("pi").is_err(), "provider_for must fail closed before ProbesDone");
        hub.send_user(&slug, "hello".into(), SendMode::Now);
        assert_eq!((starts.load(Ordering::SeqCst), hub.projects[&slug].coord.is_none(), hub.projects[&slug].queue.len()), (0, true, 1));

        let tid = hub.start_thread(&slug, NewThread::new("T1", "work", ThreadOrigin::User)).expect("thread created");
        assert_eq!(hub.projects[&slug].threads[&tid].state.kind(), StateKind::Queued);
        assert!(!hub.projects[&slug].live.contains_key(&tid) && starts.load(Ordering::SeqCst) == 0);

        hub.on_probes_done(None, vec![("pi".to_owned(), Arc::clone(&stub))], Vec::new(), false);
        assert!(hub.probe_state.ready && hub.provider_for("pi").is_ok());
        assert!(hub.projects[&slug].queue.is_empty() && hub.projects[&slug].coord.is_some() && hub.projects[&slug].live.contains_key(&tid));

        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && launched_bins.lock().unwrap().is_empty() {
            std::thread::sleep(Duration::from_millis(5));
        }
        let bins = launched_bins.lock().unwrap().clone();
        assert!(!bins.is_empty() && bins.iter().all(|b| b == std::path::Path::new("/plain/pi")), "got: {bins:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Stub worker session whose `interrupt()` succeeds without emitting `TurnEnded`, simulating
    /// a worker hung inside a tool call so stop-grace escalation can be tested deterministically.
    struct HungSession {
        interrupted: Arc<AtomicUsize>,
        closed: Arc<AtomicUsize>,
    }

    impl Session for HungSession {
        fn send(&mut self, _text: &str, _mode: loom_engine::Delivery) -> anyhow::Result<loom_engine::Sent> {
            Ok(loom_engine::Sent::Started)
        }
        fn answer_permission(&mut self, _req: &str, _decision: Decision) -> anyhow::Result<()> {
            Ok(())
        }
        fn interrupt(&mut self) -> anyhow::Result<()> {
            self.interrupted.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn close(&mut self) {
            self.closed.fetch_add(1, Ordering::SeqCst);
        }
        fn pgid(&self) -> i32 {
            0
        }
        fn is_alive(&mut self) -> bool {
            false
        }
    }

    fn make_direct_hub(tag: &str, clock: Arc<ManualClock>, fs: Option<Arc<dyn StoreFs>>, idle: Option<IdleProbe>) -> (PathBuf, Hub, Receiver<UiEvent>) {
        let dir = crate::store::temp_home(tag);
        let (sink, rx) = channel_sink();
        let mut opts = HubOptions::new(&dir, sink);
        opts.clock = Some(clock);
        opts.fs = fs;
        opts.idle = idle;
        opts.providers = Some(Vec::new());
        opts.exclusive = false;
        opts.tick = Duration::ZERO;
        let (tx, _rx_hub) = mpsc::channel();
        let mut hub = Hub::new(opts, tx);
        hub.create_project("Demo".into(), String::new(), Vec::new(), Vec::new(), false);
        while rx.try_recv().is_ok() {}
        (dir, hub, rx)
    }

    fn seed_working_thread(hub: &mut Hub, slug: &str, tid: &str, started: i64, session: Option<Box<dyn Session>>) {
        let mono_now = hub.mono_now();
        let meta = ThreadMeta {
            id: tid.to_owned(),
            title: format!("Thread {tid}"),
            state: ThreadState::Working,
            created: started,
            updated: started,
            turns: 1,
            provider: "pi".into(),
            model: "haiku".into(),
            ..Default::default()
        };
        let p = hub.projects.get_mut(slug).unwrap();
        p.threads.insert(tid.to_owned(), meta.clone());
        let live = Live {
            session,
            run: 1,
            pgid: 0,
            in_turn: true,
            idle_since: None,
            stream: StreamBuf::new(mono_now),
            rules: HashMap::new(),
            scopes: HashMap::new(),
            stderr_tail: VecDeque::new(),
            preparing: false,
            pending_turns: 0,
            gap_since: None,
            steering: VecDeque::new(),
            action: "Working".into(),
            action_since: started,
            turn_started: started,
            turn_started_mono: None,
            last_event: started,
            stop_deadline: None,
            progress_at: started,
            api_retry: None,
            running: Vec::new(),
            planned_wait: None,
            read_roots: Vec::new(),
            write_roots: Vec::new(),
            requested_effort: None,
            session_cost_usd: 0.0,
            tool_started_at: HashMap::new(),
            loop_guard: Default::default(),
            denials: Default::default(),
            pending_writes: HashMap::new(),
            turn_declared_writes: Vec::new(),
            turn_declared_omitted: 0,
            perm_reviews: HashMap::new(),
            perm_review_seq: 0,
        };
        p.live.insert(tid.to_owned(), live);
        let _ = hub.store.save_thread(slug, &meta);
    }

    #[test]
    fn manual_clock_drives_stop_grace_without_wall_clock_sleep() {
        let clock = Arc::new(ManualClock::new(1_800_000_000));
        let (dir, mut hub, _rx) = make_direct_hub("det-stop-grace", clock.clone(), None, None);
        let slug = hub.projects.keys().next().unwrap().clone();

        let interrupted = Arc::new(AtomicUsize::new(0));
        let closed = Arc::new(AtomicUsize::new(0));
        seed_working_thread(
            &mut hub,
            &slug,
            "t-0001",
            clock.now_unix(),
            Some(Box::new(HungSession { interrupted: interrupted.clone(), closed: closed.clone() })),
        );

        // First Stop sends protocol interrupt and arms STOP_GRACE (5 s) on monotonic clock.
        hub.stop_thread(&slug, "t-0001").unwrap();
        assert_eq!(interrupted.load(Ordering::SeqCst), 1);
        assert_eq!(hub.projects[&slug].threads["t-0001"].state.kind(), StateKind::Working);
        assert!(hub.projects[&slug].live["t-0001"].stop_deadline.is_some());

        // 1 ms before deadline: tick does NOT force-stop.
        clock.advance(STOP_GRACE.saturating_sub(Duration::from_millis(1)));
        hub.tick();
        assert_eq!(hub.projects[&slug].threads["t-0001"].state.kind(), StateKind::Working);

        // At deadline (5000 ms): tick escalates to force_stop immediately (zero real sleep).
        clock.advance(Duration::from_millis(1));
        hub.tick();
        assert_eq!(hub.projects[&slug].threads["t-0001"].state.kind(), StateKind::Stopped);
        assert!(!hub.projects[&slug].live.contains_key("t-0001"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn manual_clock_drives_stall_watchdog_without_wall_clock_sleep() {
        let clock = Arc::new(ManualClock::new(1_800_000_000));
        let (dir, mut hub, rx) = make_direct_hub("det-stall", clock.clone(), None, None);
        let slug = hub.projects.keys().next().unwrap().clone();
        hub.cfg.stall_after_secs = 120;

        seed_working_thread(&mut hub, &slug, "t-0001", clock.now_unix(), None);
        hub.tick();
        assert!(hub.projects[&slug].stalls.current.is_empty());

        // 1 s before stall threshold: watchdog scans and finds no stall.
        clock.advance_secs(119);
        hub.tick();
        assert!(hub.projects[&slug].stalls.current.is_empty());

        // Cross threshold + next 60 s watchdog scan: UiEvent::Stalls and PendingReport fire once.
        clock.advance_secs(60);
        hub.tick();
        assert!(hub.projects[&slug].stalls.current.contains_key("t-0001"));
        assert_eq!(hub.projects[&slug].checkin.pending.len(), 1);
        let mut saw_stall_ev = false;
        while let Ok(ev) = rx.try_recv() {
            if let UiEvent::Stalls { items, .. } = ev
                && items.iter().any(|s| s.tid == "t-0001")
            {
                saw_stall_ev = true;
            }
        }
        assert!(saw_stall_ev, "expected UiEvent::Stalls for t-0001");

        // Subsequent scan during the same stall episode flushes the first urgent report and does
        // not re-queue a duplicate report for the same `(tid, since)` episode.
        clock.advance_secs(60);
        hub.tick();
        assert!(hub.projects[&slug].checkin.pending.is_empty());
        assert!(hub.projects[&slug].stalls.reported.contains_key("t-0001"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn manual_clock_drives_transient_retry_backoff_and_stagger() {
        let clock = Arc::new(ManualClock::new(1_800_000_000));
        let (dir, mut hub, _rx) = make_direct_hub("det-retry", clock.clone(), None, None);
        let slug = hub.projects.keys().next().unwrap().clone();

        for tid in ["t-0001", "t-0002"] {
            let meta = ThreadMeta {
                id: tid.to_owned(),
                title: format!("Worker {tid}"),
                state: ThreadState::Working,
                created: clock.now_unix(),
                updated: clock.now_unix(),
                turns: 1,
                provider: "pi".into(),
                model: "haiku".into(),
                ..Default::default()
            };
            hub.projects.get_mut(&slug).unwrap().threads.insert(tid.to_owned(), meta.clone());
            let _ = hub.store.save_thread(&slug, &meta);
        }

        // Two threads hit 529 at T0: staggered by RETRY_STAGGER_SECS (60 s and 70 s).
        assert!(hub.on_transient_error(&slug, "t-0001", "API Error: 529 overloaded", "").is_some());
        assert!(hub.on_transient_error(&slug, "t-0002", "API Error: 529 overloaded", "").is_some());
        let at1 = hub.projects[&slug].threads["t-0001"].state.retry().unwrap().at;
        let at2 = hub.projects[&slug].threads["t-0002"].state.retry().unwrap().at;
        assert_eq!(at1, 1_800_000_000 + crate::transient::RETRY_DELAY_SECS);
        assert_eq!(at2, at1 + crate::transient::RETRY_STAGGER_SECS);

        // 59 s: neither retry is due.
        clock.advance_secs(59);
        hub.tick();
        assert!(!hub.projects[&slug].threads["t-0001"].retried);
        assert!(!hub.projects[&slug].threads["t-0002"].retried);

        // +1 s (60 s): first retry fires, second still waits.
        clock.advance_secs(1);
        hub.tick();
        assert!(hub.projects[&slug].threads["t-0001"].retried);
        assert!(hub.projects[&slug].threads["t-0001"].state.retry().is_none());
        assert!(!hub.projects[&slug].threads["t-0002"].retried);

        // +10 s (70 s): second retry fires.
        clock.advance_secs(crate::transient::RETRY_STAGGER_SECS as u64);
        hub.tick();
        assert!(hub.projects[&slug].threads["t-0002"].retried);
        assert!(hub.projects[&slug].threads["t-0002"].state.retry().is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn manual_clock_drives_away_hold_and_catchup_without_wall_clock_sleep() {
        use std::sync::atomic::AtomicI64;

        let t0 = 1_800_000_000i64;
        let clock = Arc::new(ManualClock::new(t0));
        let last_input = Arc::new(AtomicI64::new(t0));
        let idle_probe: IdleProbe = {
            let c = clock.clone();
            let i = last_input.clone();
            Arc::new(move || Some((c.now_unix() - i.load(Ordering::SeqCst)).max(0) as u64))
        };
        let (dir, mut hub, _rx) = make_direct_hub("det-away", clock.clone(), None, Some(idle_probe));
        let slug = hub.projects.keys().next().unwrap().clone();
        hub.cfg.away_after_secs = 600;
        hub.report_debounce = Duration::from_secs(2);

        // Initially present; first tick arms presence probe.
        hub.tick();
        assert!(!hub.is_away());

        // Advance past away_after_secs (600 s) -> tick notices person is away.
        clock.advance_secs(900);
        hub.check_presence();
        assert!(hub.is_away());

        // Reports pushed while away are persisted to pending_reports.json and held even after debounce.
        hub.push_report(
            &slug,
            crate::checkin::PendingReport {
                tid: "t-0001".into(),
                title: "Alpha".into(),
                kind: crate::checkin::ReportKind::Done,
                line: "Thread t-0001 finished".into(),
                error: String::new(),
                at: clock.now_unix(),
            },
            false,
        );
        clock.advance_secs(30);
        assert!(!hub.reports_ready(&slug), "reports must stay held while away");
        assert!(hub.store.project_dir(&slug).join("coordinator/pending_reports.json").exists());

        // Person returns: advance past PROBE_EVERY (500 ms) so check_presence polls and arms CatchUp.
        last_input.store(clock.now_unix(), Ordering::SeqCst);
        clock.advance(Duration::from_millis(500));
        hub.check_presence();
        assert!(!hub.is_away());
        assert!(hub.reports_ready(&slug), "catch-up must become ready immediately on return");
        let ev = hub.report_event(&slug, "summary".into());
        assert!(matches!(ev, Event::CatchUp { away_secs, .. } if away_secs >= 900), "got {ev:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fault_fs_eio_on_hub_save_thread_surfaces_toast_and_keeps_disk_intact() {
        let clock = Arc::new(ManualClock::new(1_800_000_000));
        let fault = Arc::new(FaultFs::os());
        let (dir, mut hub, rx) = make_direct_hub("det-fault-hub", clock.clone(), Some(fault.clone()), None);
        let slug = hub.projects.keys().next().unwrap().clone();

        seed_working_thread(&mut hub, &slug, "t-0001", clock.now_unix(), None);
        let before = hub.store.load_thread(&slug, "t-0001").unwrap();
        assert_eq!(before.turns, 1);

        // Mutate in memory and inject EIO at SyncTmp when persisting thread.json.
        hub.projects.get_mut(&slug).unwrap().threads.get_mut("t-0001").unwrap().turns = 2;
        fault.fail_next(FsOp::SyncTmp, Some("thread.json"), FaultKind::Eio);
        hub.save_thread(&slug, "t-0001");

        // Error is surfaced to UI via Toast, and prior committed v1 thread.json stays intact on disk.
        let mut saw_toast = false;
        while let Ok(ev) = rx.try_recv() {
            if let UiEvent::Toast(msg) = ev
                && msg.contains("Could not save thread \"Thread t-0001\"")
            {
                saw_toast = true;
            }
        }
        assert!(saw_toast, "expected Toast reporting thread save failure");
        fault.clear_rules();
        let on_disk = hub.store.load_thread(&slug, "t-0001").unwrap();
        assert_eq!(on_disk.turns, 1, "SyncTmp EIO must never overwrite prior committed thread.json");

        // Once fault clears, saving persists turns=2 cleanly.
        hub.save_thread(&slug, "t-0001");
        assert_eq!(hub.store.load_thread(&slug, "t-0001").unwrap().turns, 2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_project_list_carries_each_projects_conversation_flags_from_launch() {
        let clock = Arc::new(ManualClock::new(1_800_000_000));
        let (dir, mut hub, rx) = make_direct_hub("det-conv-flags", clock, None, None);
        let slug = hub.projects.keys().next().unwrap().clone();
        let unrouted = hub.conv_push(&slug, ConvBody::RouteChoice { text: "also the dark theme".into(), attachments: Vec::new(), route: None });
        let card = hub.conv_push(&slug, ConvBody::Proposal { text: "Use tabs".into(), status: CardStatus::Open });
        hub.emit_projects();
        let flags = std::iter::from_fn(|| rx.try_recv().ok()).filter_map(|e| if let UiEvent::Projects { flags, .. } = e { Some(flags) } else { None }).last().expect("a project list");
        assert_eq!(flags[&slug], crate::model::ConvFlags { unrouted: vec![unrouted], open_cards: vec![card] });
        // A routed message and a dismissed card stop being flags the next time the list is sent.
        hub.conv_update(&slug, unrouted, |b| *b = ConvBody::RouteChoice { text: "also the dark theme".into(), attachments: Vec::new(), route: Some(crate::model::Route::AnswerHere) });
        hub.set_card(&slug, card, CardStatus::Dismissed);
        hub.emit_projects();
        let flags = std::iter::from_fn(|| rx.try_recv().ok()).filter_map(|e| if let UiEvent::Projects { flags, .. } = e { Some(flags) } else { None }).last().unwrap();
        assert_eq!(flags[&slug], crate::model::ConvFlags::default());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod bench_offload {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::path::Path;
    use std::process::Command as SysCmd;
    use std::time::Instant;

    fn git_det(dir: &Path, args: &[&str]) -> String {
        let out = SysCmd::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Bench")
            .env("GIT_AUTHOR_EMAIL", "bench@example.invalid")
            .env("GIT_COMMITTER_NAME", "Bench")
            .env("GIT_COMMITTER_EMAIL", "bench@example.invalid")
            .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
            .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
            .output()
            .expect("run git");
        assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn hex_sha256(bytes: &[u8]) -> String {
        let digest = Sha256::digest(bytes);
        digest.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn build_fixture(tag: &str) -> (PathBuf, PathBuf, PathBuf, String) {
        let root = std::env::temp_dir().join(format!("loom-bench-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repo = root.join("repo");
        let wt = root.join("wt");
        let home = root.join("home");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&home).unwrap();

        git_det(&repo, &["init", "-q", "-b", "main"]);
        for i in 0..200 {
            let sub = repo.join(format!("src/mod_{:02}", i / 20));
            std::fs::create_dir_all(&sub).unwrap();
            std::fs::write(sub.join(format!("file_{i:03}.rs")), format!("pub fn f_{i}() -> usize {{ {i} }}\n")).unwrap();
        }
        git_det(&repo, &["add", "."]);
        git_det(&repo, &["commit", "-q", "-m", "initial 200 files"]);
        let base_oid = git_det(&repo, &["rev-parse", "HEAD"]);

        git_det(&repo, &["worktree", "add", "-q", "-b", "loom/demo/t-0001", wt.to_str().unwrap(), "main"]);
        for c in 0..5 {
            for f in 0..4 {
                let idx = c * 4 + f;
                let p = wt.join(format!("src/mod_{:02}/file_{idx:03}.rs", idx / 20));
                std::fs::write(&p, format!("pub fn f_{idx}() -> usize {{ {} }}\n", idx + 1000 + c)).unwrap();
            }
            git_det(&wt, &["add", "."]);
            git_det(&wt, &["commit", "-q", "-m", &format!("work commit {c}")]);
        }
        std::fs::write(wt.join("untracked_note.txt"), "untracked bench payload\n").unwrap();
        (root, home, repo, base_oid)
    }

    fn seed_hub_store(home: &Path, repo: &Path, wt: &Path, base_oid: &str) {
        let store = Store::new(home.to_path_buf());
        let proj = Project {
            id: "bench-proj-id".into(),
            slug: "demo".into(),
            name: "Demo".into(),
            goal: "Bench".into(),
            created: 1_700_000_000,
            repos: vec![Repo { name: "demo".into(), path: repo.to_string_lossy().into_owned(), base: "main".into(), use_worktree: true, setup_cmd: String::new(), teardown_cmd: String::new() }],
            ..Project::default()
        };
        store.save_project(&proj).unwrap();
        let meta = ThreadMeta {
            id: "t-0001".into(),
            title: "Bench thread".into(),
            cwd: wt.to_string_lossy().into_owned(),
            workspace: Workspace::Worktree { repo: "demo".into(), branch: "loom/demo/t-0001".into(), base: "main".into(), base_oid: Some(base_oid.into()) },
            state: ThreadState::ReadyForReview { why: "Done".into() },
            created: 1_700_000_000,
            updated: 1_700_000_000,
            turns: 1,
            native_session_id: "bench-session".into(),
            provider: "pi".into(),
            ..ThreadMeta::default()
        };
        store.save_thread("demo", &meta).unwrap();
    }

    fn stats(samples: &mut [f64]) -> (f64, f64, f64, f64) {
        samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let n = samples.len();
        let med = samples[n / 2];
        let p95 = samples[((n as f64 * 0.95) as usize).min(n - 1)];
        (samples[0], med, p95, samples[n - 1])
    }

    fn bench_load_review_pass(home: &std::path::Path, repo: &std::path::Path) -> (Vec<f64>, Vec<f64>, String) {
        let (sink, rx) = channel_sink();
        let mut opts = HubOptions::new(home.to_path_buf(), sink);
        opts.clock = Some(Arc::new(ManualClock::new(1_700_000_000)));
        opts.providers = Some(Vec::new());
        opts.exclusive = false;
        opts.tick = Duration::from_secs(60);
        let handle = spawn(opts);
        handle.send(Command::ReportIdle);
        while !matches!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), UiEvent::Idle(_)) {}

        let (mut review_actor_ms, mut review_total_ms, mut review_sha) = (Vec::new(), Vec::new(), String::new());
        for iter in 0..16 {
            let t0 = Instant::now();
            handle.send(Command::LoadReview { slug: "demo".into(), tid: "t-0001".into() });
            handle.send(Command::ReportIdle);
            let (mut idle_ms, mut got_review) = (None, None);
            while idle_ms.is_none() || got_review.is_none() {
                let ev = rx.recv_timeout(Duration::from_secs(10)).unwrap();
                if matches!(ev, UiEvent::Idle(_)) {
                    if idle_ms.is_none() {
                        idle_ms = Some(t0.elapsed().as_secs_f64() * 1000.0);
                    }
                } else if let UiEvent::Review { diff, blocker, merge_cmd, .. } = ev {
                    got_review = Some((t0.elapsed().as_secs_f64() * 1000.0, diff, blocker, merge_cmd));
                }
            }
            let (tot_ms, diff, blocker, merge_cmd) = got_review.unwrap();
            let store = Store::new(home.to_path_buf());
            let tm: ThreadMeta = store::read_json(&store.thread_dir("demo", "t-0001").join("thread.json")).unwrap();
            let norm_cmd = merge_cmd.replace(&repo.to_string_lossy().into_owned(), "<REPO>");
            let payload = serde_json::json!({ "diff": diff, "blocker": blocker, "merge_cmd": norm_cmd, "git": tm.git });
            let sha = hex_sha256(serde_json::to_string(&payload).unwrap().as_bytes());
            if iter == 0 {
                review_sha = sha;
            } else {
                assert_eq!(review_sha, sha, "review payload drifted across iterations");
                review_actor_ms.push(idle_ms.unwrap());
                review_total_ms.push(tot_ms);
            }
        }
        handle.shutdown();
        (review_actor_ms, review_total_ms, review_sha)
    }

    fn bench_checkpoint_pass(home: &std::path::Path, wt: &std::path::Path) -> (Vec<f64>, String) {
        let (sink2, _rx2) = channel_sink();
        let mut opts2 = HubOptions::new(home.to_path_buf(), sink2);
        opts2.clock = Some(Arc::new(ManualClock::new(1_700_000_000)));
        opts2.providers = Some(Vec::new());
        opts2.exclusive = false;
        let (tx2, hub_rx2) = mpsc::channel();
        let mut hub = Hub::new(opts2, tx2);
        hub.startup();
        let (mut cp_actor_ms, mut cp_sha) = (Vec::new(), String::new());
        let snaps = crate::checkpoint::Snapshots::for_worktree(wt);
        for iter in 0..16 {
            let t0 = Instant::now();
            hub.checkpoint("demo", "t-0001", crate::checkpoint::CheckpointKind::Turn, "Bench turn summary");
            let actor_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let deadline = Instant::now() + Duration::from_secs(10);
            let row = loop {
                let rows = hub.checkpoints("demo", "t-0001");
                if rows.len() > iter {
                    break rows.last().unwrap().clone();
                }
                while let Ok(msg) = hub_rx2.try_recv() {
                    if let HubMsg::Shutdown = msg { break; }
                    hub.handle_msg(msg);
                }
                assert!(Instant::now() < deadline, "checkpoint did not settle");
                std::thread::sleep(Duration::from_millis(1));
            };
            let tree_oid = snaps.tree_of(row.oid.as_deref().unwrap()).unwrap();
            let tm = hub.projects["demo"].threads["t-0001"].clone();
            let payload = serde_json::json!({ "kind": row.kind.as_str(), "turn": row.turn, "summary": row.summary, "files_changed": row.files_changed, "transcript_n": row.transcript_n, "refname": row.refname, "tree_oid": tree_oid, "checkpoint_tree": tm.checkpoint_tree });
            let sha = hex_sha256(serde_json::to_string(&payload).unwrap().as_bytes());
            if iter == 0 { cp_sha = sha; } else { assert_eq!(cp_sha, sha); cp_actor_ms.push(actor_ms); }
        }
        hub.stop_everything();
        (cp_actor_ms, cp_sha)
    }

    #[test]
    #[ignore]
    fn bench_load_review_and_checkpoint_offload() {
        let (root, home, repo, base_oid) = build_fixture("offload");
        let wt = root.join("wt");
        seed_hub_store(&home, &repo, &wt, &base_oid);
        let (mut review_actor_ms, mut review_total_ms, review_sha) = bench_load_review_pass(&home, &repo);
        let (mut cp_actor_ms, cp_sha) = bench_checkpoint_pass(&home, &wt);
        let (r_min, r_med, r_p95, r_max) = stats(&mut review_actor_ms);
        let (rt_min, rt_med, rt_p95, rt_max) = stats(&mut review_total_ms);
        let (c_min, c_med, c_p95, c_max) = stats(&mut cp_actor_ms);
        println!("BENCH load_review actor_ms: min={r_min:.3} med={r_med:.3} p95={r_p95:.3} max={r_max:.3}");
        println!("BENCH load_review total_ms: min={rt_min:.3} med={rt_med:.3} p95={rt_p95:.3} max={rt_max:.3}");
        println!("BENCH load_review sha256:   {review_sha}");
        println!("BENCH checkpoint  actor_ms: min={c_min:.3} med={c_med:.3} p95={c_p95:.3} max={c_max:.3}");
        println!("BENCH checkpoint  sha256:   {cp_sha}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stale_review_loaded_is_fenced_out_by_seq() {
        let (root, home, repo, base_oid) = build_fixture("fence");
        let wt = root.join("wt");
        seed_hub_store(&home, &repo, &wt, &base_oid);

        let (sink, rx) = channel_sink();
        let mut opts = HubOptions::new(home.clone(), sink);
        opts.clock = Some(Arc::new(ManualClock::new(1_700_000_000)));
        opts.providers = Some(Vec::new());
        opts.exclusive = false;
        let (tx, _hub_rx) = mpsc::channel();
        let mut hub = Hub::new(opts, tx);
        hub.startup();
        while rx.try_recv().is_ok() {}

        hub.review_seq = 5;
        hub.review_inflight.insert(("demo".into(), "t-0001".into()), 5);

        // Stale seq=4 must be dropped completely.
        hub.on_review_loaded(
            "demo",
            "t-0001",
            4,
            Some(base_oid.clone()),
            maint::ReviewData {
                facts: GitFacts::default(),
                new_base: None,
                diff: "STALE DIFF".into(),
                blocker: None,
                merge_cmd: String::new(),
                modified_tests: Vec::new(),
                verification: crate::artifacts::VerificationBundle::default(),
            },
        );
        assert!(rx.try_recv().is_err(), "stale ReviewLoaded must not emit UiEvent::Review");
        assert_eq!(hub.review_inflight.get(&("demo".into(), "t-0001".into())), Some(&5));

        // Current seq=5 applies and clears review_inflight.
        hub.on_review_loaded(
            "demo",
            "t-0001",
            5,
            Some(base_oid),
            maint::ReviewData {
                facts: GitFacts::default(),
                new_base: None,
                diff: "FRESH DIFF".into(),
                blocker: None,
                merge_cmd: String::new(),
                modified_tests: Vec::new(),
                verification: crate::artifacts::VerificationBundle::default(),
            },
        );
        let mut got_fresh = false;
        while let Ok(ev) = rx.try_recv() {
            if let UiEvent::Review { diff, .. } = ev {
                assert_eq!(diff, "FRESH DIFF");
                got_fresh = true;
            }
        }
        assert!(got_fresh, "current seq ReviewLoaded must emit UiEvent::Review");
        assert!(!hub.review_inflight.contains_key(&("demo".into(), "t-0001".into())));

        hub.stop_everything();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn queued_async_checkpoints_preserve_fifo_ids_and_drain_on_shutdown() {
        let (root, home, repo, base_oid) = build_fixture("cp-fifo");
        let wt = root.join("wt");
        seed_hub_store(&home, &repo, &wt, &base_oid);

        let (sink, _rx) = channel_sink();
        let mut opts = HubOptions::new(home.clone(), sink);
        opts.clock = Some(Arc::new(ManualClock::new(1_700_000_000)));
        opts.providers = Some(Vec::new());
        opts.exclusive = false;
        let (tx, _hub_rx) = mpsc::channel();
        let mut hub = Hub::new(opts, tx);
        hub.startup();

        // Enqueue two Turn checkpoints back-to-back without pumping HubMsg in between.
        assert!(hub.checkpoint("demo", "t-0001", crate::checkpoint::CheckpointKind::Turn, "Turn 1").is_none());
        if let Some(t) = hub.thread_mut("demo", "t-0001") {
            t.turns = 2;
        }
        assert!(hub.checkpoint("demo", "t-0001", crate::checkpoint::CheckpointKind::Turn, "Turn 2").is_none());

        // Shutdown must flush and persist both checkpoints in exact FIFO order.
        hub.stop_everything();

        let rows = hub.checkpoints("demo", "t-0001");
        assert_eq!(rows.len(), 2, "both queued checkpoints must be persisted on shutdown");
        assert_eq!((rows[0].id, rows[0].turn, rows[0].summary.as_str()), (1, 1, "Turn 1"));
        assert_eq!((rows[1].id, rows[1].turn, rows[1].summary.as_str()), (2, 2, "Turn 2"));
        assert!(rows[0].oid.is_some() && rows[1].oid.is_some());
        assert_eq!(rows[1].files_changed, 0, "identical worktree across turn 1 -> 2 has 0 changed files");
        let snaps = crate::checkpoint::Snapshots::for_worktree(&wt);
        let expected_tree = snaps.tree_of(rows[1].oid.as_deref().unwrap()).unwrap();
        assert_eq!(hub.projects["demo"].threads["t-0001"].checkpoint_tree.as_deref(), Some(expected_tree.as_str()));
        assert!(hub.checkpoints_pending.is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dispatch_outbox_defers_non_blockingly_while_checkpoint_pending() {
        let (root, home, repo, base_oid) = build_fixture("outbox-defer");
        let wt = root.join("wt");
        seed_hub_store(&home, &repo, &wt, &base_oid);

        let (sink, _rx) = channel_sink();
        let mut opts = HubOptions::new(home.clone(), sink);
        opts.clock = Some(Arc::new(ManualClock::new(1_700_000_000)));
        opts.providers = Some(Vec::new());
        opts.exclusive = false;
        let (tx, _hub_rx) = mpsc::channel();
        let mut hub = Hub::new(opts, tx);
        hub.startup();

        // Queue a Turn checkpoint off-actor, then immediately try to dispatch a new turn.
        hub.checkpoint("demo", "t-0001", crate::checkpoint::CheckpointKind::Turn, "Turn 1");
        assert!(hub.checkpoint_pending("demo", "t-0001"));
        assert!(hub.has_background_work(), "pending checkpoint must report background work in flight");
        assert!(!hub.is_idle(), "pending checkpoint must not report Hub as idle");
        if let Some(rt) = hub.rt("demo", "t-0001") {
            rt.outbox.push_back((1, "follow-up".into()));
        }

        let t0 = Instant::now();
        hub.dispatch_outbox("demo", "t-0001");
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert!(elapsed_ms < 50.0, "dispatch_outbox must not block on pending checkpoint ({elapsed_ms:.2} ms)");
        assert_eq!(hub.projects["demo"].threads["t-0001"].state.kind(), StateKind::Queued);
        assert_eq!(hub.rt("demo", "t-0001").unwrap().outbox.len(), 1, "message stays queued until checkpoint finishes");

        hub.stop_everything();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn review_worker_coalesces_burst_load_review_requests() {
        let (root, home, repo, base_oid) = build_fixture("review-coalesce");
        let wt = root.join("wt");
        seed_hub_store(&home, &repo, &wt, &base_oid);

        let (sink, rx) = channel_sink();
        let mut opts = HubOptions::new(home.clone(), sink);
        opts.clock = Some(Arc::new(ManualClock::new(1_700_000_000)));
        opts.providers = Some(Vec::new());
        opts.exclusive = false;
        opts.tick = Duration::from_secs(60);
        let handle = spawn(opts);

        handle.send(Command::ReportIdle);
        loop {
            if matches!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), UiEvent::Idle(_)) {
                break;
            }
        }

        for _ in 0..8 {
            handle.send(Command::LoadReview { slug: "demo".into(), tid: "t-0001".into() });
        }
        let mut reviews = 0usize;
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(UiEvent::Review { diff, .. }) => {
                    assert!(diff.contains("file_000.rs"));
                    reviews += 1;
                }
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if reviews > 0 {
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!((1..8).contains(&reviews), "burst of 8 LoadReview calls should coalesce (got {reviews})");

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn force_stop_and_switch_coordinator_aborts_on_save_error_without_cancelling_turn() {
        let (root, home, repo, base_oid) = build_fixture("coord-switch-err");
        let wt = root.join("wt");
        seed_hub_store(&home, &repo, &wt, &base_oid);

        let (sink, rx) = channel_sink();
        let mut opts = HubOptions::new(home.clone(), sink);
        opts.clock = Some(Arc::new(ManualClock::new(1_700_000_000)));
        opts.providers = Some(Vec::new());
        opts.exclusive = false;
        let (tx, _hub_rx) = mpsc::channel();
        let mut hub = Hub::new(opts, tx);
        hub.startup();

        // Simulate an in-flight Coordinator turn on the default model.
        let prev_coord = hub.projects["demo"].meta.coordinator.clone();
        hub.projects.get_mut("demo").unwrap().coord = Some(CoordRun {
            epoch: 1, turn: 1,
            q: QueuedEvent {
                seq: 1, event: Event::UserMessage { id: "m-1".into(), text: "hello".into(), attachments: Vec::new() },
                id: "m-1".into(), hop: 0, attempt: 0, origin: Origin::User,
                inbox_taken: 0, inbox_skip: 0, friction_taken: Vec::new(), told_taken: Vec::new(), repair_note: None, immediate: false, from_project_query: false,
            },
            cancel: None,
            partial: String::new(),
            text: String::new(),
            started_mono: MonoInstant::ZERO,
            last_emit: MonoInstant::ZERO,
            dirty: false,
            prompt: String::new(),
            provider: "pi".into(),
            model: "google/gemini-4-argon".into(),
            effort: "low".into(),
            quiet_notes_taken: 0,
            plan_revision: 0,
            pruned_tids: Vec::new(),
        });

        // Break project.json write by replacing project.json with a directory so save fails.
        let proj_json = home.join("projects/demo/project.json");
        std::fs::remove_file(&proj_json).unwrap();
        std::fs::create_dir_all(&proj_json).unwrap();

        let next = AgentChoice { provider: "pi".into(), model: "anthropic/claude-opus-5-5".into(), effort: "high".into() };
        hub.force_stop_and_switch_coordinator("demo", next);

        // Running turn must NOT be cancelled, coordinator override rolls back, and a toast explains why.
        assert!(hub.projects["demo"].coord.is_some(), "in-flight coordinator turn must remain untouched on save failure");
        assert_eq!(hub.projects["demo"].meta.coordinator, prev_coord, "in-memory coordinator choice rolled back");
        assert!(!hub.projects["demo"].conv.iter().any(|e| e.text().contains("Stopped turn and switched Coordinator")));
        let mut saw_err_toast = false;
        while let Ok(ev) = rx.try_recv() {
            if let UiEvent::Toast(msg) = ev
                && msg.contains("Could not save")
            {
                saw_err_toast = true;
            }
        }
        assert!(saw_err_toast, "expected failure toast when update_project failed");

        hub.stop_everything();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn emit_memory_suppresses_stale_lint_after_later_write_and_coalesces_rerun() {
        let (root, home, repo, base_oid) = build_fixture("mem-stale-guard");
        let wt = root.join("wt");
        seed_hub_store(&home, &repo, &wt, &base_oid);

        let now = 1_700_000_000i64;
        let clock = Arc::new(ManualClock::new(now));
        let (sink, ui_rx) = channel_sink();
        let mut opts = HubOptions::new(home, sink);
        opts.clock = Some(Arc::clone(&clock) as Arc<dyn Clock>);
        opts.providers = Some(Vec::new());
        opts.exclusive = false;
        let (tx, hub_rx) = mpsc::channel();
        let mut hub = Hub::new(opts, tx);
        hub.startup();

        let mem = hub.memory("demo");
        // Write 1: oversized hook -> emits V1 immediately on actor and starts off-actor lint seq1.
        let long_hook = "x".repeat(crate::memory::HOOK_MAX_CHARS + 5);
        mem.write_file(
            "decisions.md",
            &format!("# Decisions\n\n## Entry\n<!-- loom: kind=decision; hook={long_hook} -->\n\nV1.\n"),
            now,
        )
        .unwrap();
        hub.emit_memory("demo");
        assert_eq!(hub.projects["demo"].memory_emit, MemoryEmitState::InFlight);
        let seq1 = hub.projects["demo"].memory_seq;

        // Write 2 arrives while seq1 lint is still in flight: actor emits V2 files immediately
        // and marks memory_emit dirty, bumping memory_seq.
        mem.write_file(
            "decisions.md",
            "# Decisions\n\n## Entry\n<!-- loom: kind=decision; hook=clean hook -->\n\nV2.\n",
            now + 1,
        )
        .unwrap();
        hub.emit_memory("demo");
        assert_eq!(hub.projects["demo"].memory_emit, MemoryEmitState::InFlightDirty);
        assert!(hub.projects["demo"].memory_seq > seq1);

        // Drain UI events emitted synchronously so far.
        while ui_rx.try_recv().is_ok() {}

        // Feed the V1 background lint completion to the hub: it MUST be suppressed (never emitted
        // to the UI as current) and must schedule one coalesced follow-up lint.
        let stale_msg = hub_rx.recv_timeout(Duration::from_secs(5)).expect("stale seq1 lint");
        let HubMsg::MemoryLintReady { slug, seq, lint } = stale_msg else {
            panic!("unexpected hub msg: {:?}", std::mem::discriminant(&stale_msg));
        };
        assert_eq!(seq, seq1);
        hub.on_memory_lint_ready(&slug, seq, lint);
        assert!(ui_rx.try_recv().is_err(), "stale pre-write lint must be suppressed");
        assert_eq!(hub.projects["demo"].memory_emit, MemoryEmitState::InFlight, "dirty flag must schedule coalesced rerun");

        // The coalesced rerun finishes with V2's clean lint and DOES emit to the UI.
        let fresh_msg = hub_rx.recv_timeout(Duration::from_secs(5)).expect("fresh coalesced lint");
        let HubMsg::MemoryLintReady { slug, seq, lint } = fresh_msg else {
            panic!("unexpected hub msg: {:?}", std::mem::discriminant(&fresh_msg));
        };
        assert!(lint.is_empty(), "V2 lint should be clean: {lint:?}");
        hub.on_memory_lint_ready(&slug, seq, lint);
        let ev = ui_rx.try_recv().expect("fresh V2 Memory event");
        assert!(matches!(ev, UiEvent::Memory { slug, files, lint: Some(lint), .. } if slug == "demo" && lint.is_empty() && files.iter().any(|(f, b)| f == "decisions.md" && b.contains("V2."))));

        hub.stop_everything();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn exclusive_hub_refuses_to_start_when_hub_lock_is_already_held() {
        let root = std::env::temp_dir().join(format!("loom-hub-excl-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        // First process holds hub.lock.
        let held = crate::store::HubLock::try_acquire(&root).unwrap().expect("initial lock");

        let (sink, rx) = channel_sink();
        let mut opts = HubOptions::new(&root, sink);
        opts.exclusive = true;
        opts.lock_wait = Duration::from_millis(100);
        opts.tick = Duration::ZERO;
        let handle = spawn(opts);

        // Second exclusive hub must refuse to start, emit UiEvent::HubLocked, and exit cleanly.
        let ev = rx.recv_timeout(Duration::from_secs(5)).expect("HubLocked event");
        let UiEvent::HubLocked { home, holder_pid } = ev else {
            panic!("expected HubLocked, got {ev:?}");
        };
        assert_eq!(home, root);
        assert_eq!(holder_pid, Some(std::process::id()));
        handle.shutdown();
        // Once the first lock drops, acquiring succeeds again.
        drop(held);
        assert!(crate::store::HubLock::try_acquire(&root).unwrap().is_some());
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod transcript {
    use super::*;
    mod tests;
}
