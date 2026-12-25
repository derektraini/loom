//! Pure YOLO / Auto-pilot thread-shepherding state machine and policy rules.
//!
//! Opt-in, deterministic, Hub-owned loop that shepherds active code threads through Safeguards,
//! pre-land Advisor findings (filtered by [`AutopilotAdvisorThreshold`]), base-conflict rebases,
//! and PR pushes — and stops hard at [`AutopilotStage::ReadyToSign`] before human Sign & Land.
//!
//! Non-negotiable invariants enforced by this module:
//! - Strictly opt-in (`Config.default_autopilot = false`).
//! - Zero merge decision: [`Decision`] has no merge variant; Stage 7 is always [`Decision::ReadyToSign`].
//! - Immediate halt on any `Status::NeedsYou` or `Status::Failed` safeguard.
//! - Persisted retry circuit breaker (`max_loops` cap + duplicate finding signature cap).
//! - Human-wins preemption (`ThreadAutopilot.paused_by_user`).
//! - Per-turn tool guards: [`LoopGuard`] blocks a call repeated [`MAX_IDENTICAL_CALLS`] times in a
//!   row, and [`DenialBreaker`] trips the circuit after [`MAX_TURN_DENIALS`] denied calls in a turn.

use crate::advisor::{AdvisorRecord, Finding, ReviewStatus, Severity};
use crate::artifacts::TestFailure;
use crate::checks::{Check, Status};
use crate::model::clip;
use crate::pr::{PrState, PullRequest};
use crate::words::plural;
use serde::{Deserialize, Serialize};

/// Default cap on consecutive autonomous fix/rebase/re-verify turns per thread.
pub const DEFAULT_MAX_LOOPS: u8 = 3;
/// Minimum configurable loop cap.
pub const MIN_MAX_LOOPS: u8 = 1;
/// Maximum configurable loop cap.
pub const MAX_MAX_LOOPS: u8 = 5;
/// Consecutive identical finding/action attempts allowed before tripping the circuit breaker,
/// even if `loops < max_loops`.
pub const DUPLICATE_SIGNATURE_LIMIT: u8 = 2;

/// Clamp a configured max-loops value to `1..=5`.
pub fn clamp_max_loops(n: u8) -> u8 { n.clamp(MIN_MAX_LOOPS, MAX_MAX_LOOPS) }

fn is_false(v: &bool) -> bool { !*v }

fn is_zero_u8(v: &u8) -> bool { *v == 0 }

/// Which pre-land Advisor findings Auto-pilot acts on automatically.
/// Non-matching findings remain visible in `advisor.json` and the Review receipt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutopilotAdvisorThreshold {
    /// Act only on escalated safeguards and `Severity::Blocker` findings.
    BlockersOnly,
    /// Act on escalated safeguards, `Severity::Blocker`, and `Severity::Major` findings.
    #[default]
    MajorAndAbove,
    /// Act on every finding emitted by Advisor (`Blocker`, `Major`, and `Minor`).
    AllNotes,
}

impl AutopilotAdvisorThreshold {
    pub const ALL: [Self; 3] = [Self::BlockersOnly, Self::MajorAndAbove, Self::AllNotes];

    pub fn label(self) -> &'static str {
        match self { Self::BlockersOnly => "Blockers", Self::MajorAndAbove => "Major+", Self::AllNotes => "All notes" }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::BlockersOnly => "Acts only on escalated safeguards and Blocker findings. Major and Minor notes stay advisory in Review.",
            Self::MajorAndAbove => "Acts on escalated safeguards, Blockers, and Major findings. Minor notes stay advisory in Review.",
            Self::AllNotes => "Acts on Blockers and Major findings, and folds Minor notes into fix or rebase turns without spending extra loops on Minor-only nits.",
        }
    }

    /// True when Auto-pilot must dispatch a fix turn for `finding`.
    pub fn matches(self, finding: &Finding) -> bool {
        match self {
            Self::BlockersOnly => finding.escalate || finding.severity == Severity::Blocker,
            Self::MajorAndAbove => finding.escalate || matches!(finding.severity, Severity::Blocker | Severity::Major),
            Self::AllNotes => true,
        }
    }

}

/// When Auto-pilot rebases a thread whose base branch has moved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RebasePolicy {
    /// Defer mid-flight rebases while sibling threads land; mark `base_stale` on `ReadyToSign`
    /// and run a host-side clean rebase fast-path right before Land.
    #[default]
    AtLand,
    /// Rebase immediately whenever `main` moves and conflicts with this branch.
    OnConflict,
}

impl RebasePolicy {
    pub const ALL: [RebasePolicy; 2] = [RebasePolicy::AtLand, RebasePolicy::OnConflict];

    pub fn label(self) -> &'static str {
        match self {
            Self::AtLand => "At Land",
            Self::OnConflict => "On conflict",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::AtLand => "Waits until Land, tries a local host rebase first, and only wakes the worker on conflict.",
            Self::OnConflict => "Rebases immediately whenever the base branch moves and conflicts with this thread.",
        }
    }
}

/// Which Auto-pilot retry budget a worker dispatch consumes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopBudget {
    /// Safeguard verification or Advisor fix turn (`ThreadAutopilot.loops`).
    Review,
    /// Base-conflict rebase turn (`ThreadAutopilot.rebase_loops`).
    Rebase,
}

/// True when `finding` is a non-escalated Minor nit that should never burn a standalone
/// Auto-pilot loop (it may still be folded into a substantive fix or rebase turn under `AllNotes`).
pub fn is_minor_nit(finding: &Finding) -> bool {
    !finding.escalate && finding.severity == Severity::Minor
}

/// How the user resumes a paused or circuit-tripped thread's Auto-pilot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum AutopilotResume {
    /// Clear user pause and reset loop counters to a full fresh cycle.
    Full,
    /// Grant one additional loop from a tripped circuit breaker (and clear user pause).
    RetryOne,
}

/// Deterministic 7-stage Auto-pilot shepherding stage persisted on [`crate::model::ThreadMeta`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutopilotStage {
    /// Stage 1 / 5: Verifying Open or Stale safeguards at current HEAD.
    VerifyingSafeguards,
    /// Pre-Advisor (opt-in): Bundling unresolved Verification failures into one fix turn before
    /// `VerifyingSafeguards` / `RunningAdvisor` (and whenever unresolved failures remain at HEAD).
    FixingVerification,
    /// Stage 2: Pre-land Advisor review is running off the hub thread.
    RunningAdvisor,
    /// Stage 3: Thread is addressing matched Advisor findings.
    AddressingAdvisor,
    /// Stage 4: Fetching base and asking thread to rebase after conflict.
    Rebasing,
    /// Stage 6: Pushing branch / opening or updating PR with `--force-with-lease`.
    PushingPr,
    /// Stage 7 (HARD STOP): Clean & verified; awaiting human Sign & Land.
    ReadyToSign,
    /// Immediate escalation to human (NeedsYou/Failed safeguard, dirty tree, Advisor/PR failure).
    PausedForHuman,
    /// Retry circuit breaker tripped (`max_loops` cap or repeated finding signature).
    CircuitTripped,
    /// Not actively shepherding (off, waiting for first commits, or paused by user).
    #[default]
    #[serde(other)]
    Idle,
}

impl AutopilotStage {
    /// True while Auto-pilot is mid-loop shepherding this thread.
    pub fn is_active(self) -> bool {
        matches!(self, Self::VerifyingSafeguards | Self::FixingVerification | Self::RunningAdvisor | Self::AddressingAdvisor | Self::Rebasing | Self::PushingPr)
    }

    /// True once Auto-pilot has stopped on a terminal outcome awaiting human action.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::ReadyToSign | Self::PausedForHuman | Self::CircuitTripped)
    }

    /// Plain-English stage label for transcripts, queue subtitles, and logs.
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "Off",
            Self::VerifyingSafeguards => "Verifying safeguards",
            Self::FixingVerification => "Fixing verification",
            Self::RunningAdvisor => "Advisor review",
            Self::AddressingAdvisor => "Fixing Advisor notes",
            Self::Rebasing => "Rebasing onto base",
            Self::PushingPr => "Pushing pull request",
            Self::ReadyToSign => "Ready to sign",
            Self::PausedForHuman => "Needs you",
            Self::CircuitTripped => "Circuit tripped",
        }
    }
}

/// Persisted per-thread Auto-pilot state stored on `ThreadMeta.autopilot_state`.
/// Survives Hub restarts so retry circuit breakers and human-wins pauses cannot reset on crash.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[expect(clippy::struct_excessive_bools, reason = "persisted on-disk JSON schema")]
#[serde(default)]
pub struct ThreadAutopilot {
    pub stage: AutopilotStage,
    /// Consecutive autonomous review/fix worker turns (safeguard verify, Advisor fix, host-check fix).
    #[serde(skip_serializing_if = "is_zero_u8")]
    pub loops: u8,
    /// Consecutive autonomous rebase worker turns dispatched in this cycle (separate from `loops`).
    #[serde(skip_serializing_if = "is_zero_u8")]
    pub rebase_loops: u8,
    /// Deterministic signature of the last dispatched review/fix action or finding set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_finding_sig: Option<String>,
    /// How many consecutive review/fix dispatches matched `last_finding_sig`.
    #[serde(skip_serializing_if = "is_zero_u8")]
    pub repeat_count: u8,
    /// Deterministic signature of the last dispatched rebase conflict.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_rebase_sig: Option<String>,
    /// How many consecutive rebase dispatches matched `last_rebase_sig`.
    #[serde(skip_serializing_if = "is_zero_u8")]
    pub rebase_repeat_count: u8,
    /// Human-wins preemption: set true on any direct user message to this thread.
    #[serde(skip_serializing_if = "is_false")]
    pub paused_by_user: bool,
    /// Plain-English reason when `stage` is `PausedForHuman` or `CircuitTripped`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Which budget tripped the circuit breaker when `stage == AutopilotStage::CircuitTripped`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tripped_budget: Option<LoopBudget>,
    /// Branch HEAD commit OID at which `ReadyToSign` was reached.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ready_head: Option<String>,
    /// Branch HEAD commit OID last pushed to PR by Auto-pilot (guards against stale remote OIDs).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_pushed_head: Option<String>,
    /// True when `RebasePolicy::AtLand` deferred a rebase (or base moved ahead of this thread)
    /// while `ReadyToSign`; cleared once rebased onto the latest base.
    #[serde(default, skip_serializing_if = "is_false")]
    pub base_stale: bool,
    /// True while re-verifying safeguards made stale solely by a rebase (charged to `LoopBudget::Rebase`, never `Review`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub rebase_refresh: bool,
}

impl ThreadAutopilot {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    fn bump_review(&mut self, signature: String) {
        self.loops = self.loops.saturating_add(1);
        if self.last_finding_sig.as_deref() == Some(signature.as_str()) {
            self.repeat_count = self.repeat_count.saturating_add(1);
        } else {
            self.last_finding_sig = Some(signature);
            self.repeat_count = 1;
        }
    }

    fn bump_rebase(&mut self, signature: String) {
        self.rebase_loops = self.rebase_loops.saturating_add(1);
        if self.last_rebase_sig.as_deref() == Some(signature.as_str()) {
            self.rebase_repeat_count = self.rebase_repeat_count.saturating_add(1);
        } else {
            self.last_rebase_sig = Some(signature);
            self.rebase_repeat_count = 1;
        }
    }

    fn reset_rebase_cycle(&mut self) {
        self.rebase_loops = 0;
        self.last_rebase_sig = None;
        self.rebase_repeat_count = 0;
    }

    /// Start a rebase-only refresh (resetting prior settled rebase counters when leaving `ReadyToSign`).
    pub fn begin_rebase_refresh(&mut self) {
        if self.stage == AutopilotStage::ReadyToSign { self.reset_rebase_cycle(); }
        self.rebase_refresh = true;
    }

    /// Record a worker-loop dispatch (Stages 1, 3, 4, 5), incrementing the stage's separate budget
    /// (`rebase_loops` for `Rebasing` or rebase-only refreshes, `loops` for review/fix stages) and
    /// updating duplicate-signature tracking. Persist to `thread.json` before dispatching.
    pub fn record_dispatch(&mut self, stage: AutopilotStage, signature: String) {
        let is_rebase = stage == AutopilotStage::Rebasing || signature.starts_with("rebase:");
        if is_rebase && self.stage == AutopilotStage::ReadyToSign { self.reset_rebase_cycle(); }
        self.stage = stage;
        if is_rebase {
            self.bump_rebase(signature);
            if stage == AutopilotStage::Rebasing { self.rebase_refresh = true; }
        } else {
            self.bump_review(signature);
            self.rebase_refresh = false;
        }
        self.reason = None;
        self.tripped_budget = None;
        self.ready_head = None;
        self.base_stale = false;
    }

    /// Record a batched rebase + Advisor fix worker turn, incrementing both separate budgets
    /// while executing both tasks in a single turn.
    pub fn record_batched_dispatch(&mut self, rebase_signature: String, advisor_signature: String) {
        if self.stage == AutopilotStage::ReadyToSign { self.reset_rebase_cycle(); }
        self.stage = AutopilotStage::Rebasing;
        self.bump_rebase(rebase_signature);
        self.bump_review(advisor_signature);
        self.rebase_refresh = false;
        self.reason = None;
        self.tripped_budget = None;
        self.ready_head = None;
        self.base_stale = false;
    }

    /// Record an async Hub-only step (Stage 2 Advisor or Stage 6 PR push) without burning a loop.
    pub fn enter_hub_stage(&mut self, stage: AutopilotStage) {
        self.stage = stage;
        self.reason = None;
        self.tripped_budget = None;
        self.ready_head = None;
        self.base_stale = false;
    }

    /// Human-wins preemption: pause Auto-pilot on this thread until the user resumes it.
    pub fn pause_by_user(&mut self) {
        self.paused_by_user = true;
        self.stage = AutopilotStage::Idle;
        self.reason = None;
        self.tripped_budget = None;
        self.ready_head = None;
        self.base_stale = false;
        self.rebase_refresh = false;
    }

    /// Halt Auto-pilot for human intervention (NeedsYou/Failed safeguard, dirty tree, error).
    pub fn pause_for_human(&mut self, reason: String) {
        self.stage = AutopilotStage::PausedForHuman;
        self.reason = Some(reason);
        self.tripped_budget = None;
        self.ready_head = None;
        self.base_stale = false;
        self.rebase_refresh = false;
    }

    /// Trip the persisted retry circuit breaker.
    pub fn trip_circuit(&mut self, reason: String, signature: String) {
        self.stage = AutopilotStage::CircuitTripped;
        self.reason = Some(reason);
        if signature.starts_with("conflict:") || signature.starts_with("rebase:") {
            self.tripped_budget = Some(LoopBudget::Rebase);
            self.last_rebase_sig = Some(signature);
        } else {
            self.tripped_budget = Some(LoopBudget::Review);
            self.last_finding_sig = Some(signature);
        }
        self.ready_head = None;
        self.base_stale = false;
        self.rebase_refresh = false;
    }

    /// Reach Stage 7 (`ReadyToSign` hard stop) with a clean, up-to-date base.
    pub fn mark_ready(&mut self, head: String) {
        self.mark_ready_with_stale(head, false);
    }

    /// Reach Stage 7 (`ReadyToSign` hard stop), surfacing `base_stale` when `RebasePolicy::AtLand`
    /// deferred a rebase until Land.
    pub fn mark_ready_with_stale(&mut self, head: String, base_stale: bool) {
        self.stage = AutopilotStage::ReadyToSign;
        self.reason = None;
        self.tripped_budget = None;
        self.ready_head = Some(head);
        self.base_stale = base_stale;
        self.rebase_refresh = false;
    }

    fn is_rebase_tripped(&self, cap: u8) -> bool {
        if self.stage != AutopilotStage::CircuitTripped {
            return false;
        }
        match self.tripped_budget {
            Some(LoopBudget::Rebase) => true,
            Some(LoopBudget::Review) => false,
            None => match self.reason.as_deref() {
                Some(r) if r.contains("rebase") => true,
                Some(r) if r.contains("review") => false,
                _ => self.rebase_loops >= cap && self.loops < cap,
            },
        }
    }

    /// Active loop counter and label for status displays: returns `(used, label)` where `label`
    /// is `"rebase"` when rebasing or tripped on the rebase budget, and `"loop"` otherwise.
    pub fn display_budget(&self, max_loops: u8) -> (u8, &'static str) {
        let cap = clamp_max_loops(max_loops);
        if self.stage == AutopilotStage::Rebasing || self.is_rebase_tripped(cap) {
            (self.rebase_loops, "rebase")
        } else {
            (self.loops, "loop")
        }
    }

    /// Clear user pause and reset loop budget according to `mode`.
    pub fn resume(&mut self, mode: AutopilotResume, max_loops: u8) {
        let cap = clamp_max_loops(max_loops);
        let tripped = self.tripped_budget;
        let rebase_tripped = self.is_rebase_tripped(cap);
        let review_tripped = self.loops >= cap || self.repeat_count >= DUPLICATE_SIGNATURE_LIMIT;
        self.paused_by_user = false;
        self.stage = AutopilotStage::Idle;
        self.reason = None;
        self.tripped_budget = None;
        self.ready_head = None;
        self.base_stale = false;
        self.rebase_refresh = false;
        self.last_finding_sig = None;
        self.repeat_count = 0;
        self.last_rebase_sig = None;
        self.rebase_repeat_count = 0;
        match mode {
            AutopilotResume::Full => {
                self.loops = 0;
                self.rebase_loops = 0;
            }
            AutopilotResume::RetryOne => match tripped {
                Some(LoopBudget::Rebase) => {
                    self.rebase_loops = cap.saturating_sub(1);
                }
                Some(LoopBudget::Review) => {
                    self.loops = cap.saturating_sub(1);
                }
                None => {
                    if rebase_tripped {
                        self.rebase_loops = cap.saturating_sub(1);
                    }
                    if review_tripped || !rebase_tripped {
                        self.loops = cap.saturating_sub(1);
                    }
                }
            },
        }
    }

    /// Clear active stage when Auto-pilot is turned off for this thread/project.
    pub fn deactivate(&mut self) {
        if self.stage.is_active() {
            self.stage = AutopilotStage::Idle;
        }
    }

    /// Refund a rebase loop when a host-side clean rebase succeeded with 0 worker turns.
    pub fn refund_rebase_dispatch(&mut self) {
        self.rebase_loops = self.rebase_loops.saturating_sub(1);
        if self.stage == AutopilotStage::Rebasing { self.stage = AutopilotStage::Idle; }
    }
}

/// Resolve effective Auto-pilot enablement for a thread: per-thread override wins over project.
pub fn is_effective_enabled(project_enabled: bool, thread_override: Option<bool>) -> bool {
    thread_override.unwrap_or(project_enabled)
}

/// Human-readable active pipeline steps for settings and popover previews (stops before Sign & Land).
pub fn pipeline_stages(cfg: &crate::model::Settings) -> Vec<String> {
    let mut s = Vec::with_capacity(5);
    if cfg.autopilot_fix_verification { s.push("Fix failures".into()); }
    s.extend([format!("Advisor ({})", cfg.autopilot_advisor_threshold.label()), "Safeguards".into(), format!("Rebase ({})", cfg.autopilot_rebase_policy.label())]);
    if cfg.pull_requests { s.push("PR push".into()); }
    s
}

/// Whether a thread is currently eligible for Auto-pilot evaluation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Eligibility {
    Eligible,
    Disabled,
    ProjectInactive,
    IneligibleThread,
}

/// Active work preventing Auto-pilot from starting a new stage right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvalActivity {
    Idle,
    ThreadBusy,
    RebaseInFlight,
    AdvisorInFlight,
    PrInFlight,
}

/// Pull request policy and push status for a thread under Auto-pilot.
#[derive(Clone, Copy, Debug)]
pub enum PrPolicy<'a> {
    Disabled,
    Enabled {
        pr: Option<&'a PullRequest>,
        needs_push: bool,
    },
}

/// Whether the thread's base branch moved or conflicts with its current HEAD.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum BaseStatus {
    /// Base branch is an ancestor of HEAD and no conflict is reported.
    #[default]
    Current,
    /// Base branch moved ahead of HEAD without a reported textual conflict.
    Moved,
    /// Base branch conflicts with HEAD (PR conflicting, `Wait::MergeConflict`, or local `merge-tree`),
    /// carrying a deterministic conflict signature for retry-circuit deduplication.
    Conflicting(String),
}

/// Ground-truth inputs for one pure Auto-pilot evaluation of a thread.
#[derive(Clone, Debug)]
pub struct EvalInputs<'a> {
    pub eligibility: Eligibility,
    pub activity: EvalActivity,
    /// Worktree has uncommitted changes.
    pub dirty: bool,
    /// Current branch HEAD commit OID.
    pub head: Option<&'a str>,
    /// Thread safeguards (`checks.json`).
    pub checks: &'a [Check],
    /// Opt-in: bundle unresolved Verification failures into one fix turn before Advisor.
    pub fix_verification: bool,
    /// Unresolved structured Verification failures at current HEAD.
    pub verification_failures: &'a [TestFailure],
    /// Latest persisted Advisor record (`advisor.json`), if any.
    pub advisor: Option<&'a AdvisorRecord>,
    /// Configured Advisor severity threshold.
    pub threshold: AutopilotAdvisorThreshold,
    /// Configured loop cap (clamped to `1..=5`).
    pub max_loops: u8,
    /// Pull request policy, current PR metadata, and whether HEAD needs a push.
    pub pr: PrPolicy<'a>,
    /// When Auto-pilot rebases a thread whose base branch moved (`AtLand` vs `OnConflict`).
    pub rebase_policy: RebasePolicy,
    /// Base branch freshness / conflict status relative to `head`.
    pub base_status: BaseStatus,
    /// Current persisted `ThreadAutopilot` state.
    pub state: &'a ThreadAutopilot,
}

/// Pure next-step decision returned by [`decide`].
/// Intentionally contains ZERO merge variants: Stage 7 is always [`Decision::ReadyToSign`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Nothing to do (off, paused by user, ineligible, already tripped, or already ReadyToSign at HEAD).
    Noop,
    /// An autonomous step is already in flight; wait quietly without waking Coordinator.
    Wait { stage: AutopilotStage },
    /// Stage 1 / 5: Dispatch targeted safeguard verification prompt to thread (counts as 1 loop).
    VerifySafeguards { prompt: String, signature: String },
    /// Pre-Advisor (opt-in): Dispatch bundled Verification failures prompt to thread before
    /// `VerifyingSafeguards` / `RunningAdvisor` (counts as 1 review loop).
    FixVerification { prompt: String, signature: String, failure_count: usize },
    /// Stage 2: Launch read-only pre-land Advisor review off the hub thread.
    RunAdvisor,
    /// Stage 3: Dispatch bundled Advisor findings prompt to thread (counts as 1 review loop).
    AddressAdvisor {
        prompt: String,
        signature: String,
        matched_count: usize,
        skipped_count: usize,
    },
    /// Stage 3+4 batched: Fetch base and ask thread to rebase AND address substantive Advisor
    /// findings in one turn (counts as 1 rebase loop + 1 review loop).
    RebaseAndAddressAdvisor {
        prompt: String,
        rebase_signature: String,
        advisor_signature: String,
        matched_count: usize,
        skipped_count: usize,
    },
    /// Stage 4: Fetch base and ask thread to rebase (counts as 1 rebase loop).
    /// Optionally folds in non-blocking Minor Advisor notes (`AllNotes`) at 0 extra loops.
    AskRebase {
        signature: String,
        minor_notes_prompt: Option<String>,
        minor_notes_count: usize,
    },
    /// Stage 6: Push branch / open or update PR with `--force-with-lease`.
    PushPr,
    /// Stage 7 (HARD STOP): Everything clean and verified; surface Sign & Land to human.
    /// `base_stale` is true when `RebasePolicy::AtLand` deferred a rebase until Land.
    ReadyToSign { head: String, skipped_advisory: usize, base_stale: bool },
    /// Immediate escalation to human (NeedsYou/Failed safeguard, dirty tree, Advisor/PR failure).
    PauseForHuman { reason: String },
    /// Escalation to human specifically for live PR attention reasons at the current HEAD
    /// (failing CI, requested changes, or unresolved review threads).
    PauseForPrAttention { reason: String },
    /// Escalation to human specifically because the PR reached a terminal state (merged or closed).
    PauseForPrTerminal { reason: String },
    /// Persisted retry circuit breaker tripped (`max_loops` cap or repeated finding signature).
    TripCircuit { reason: String, signature: String },
}

fn activity_wait_decision(i: &EvalInputs<'_>) -> Option<Decision> {
    match i.activity {
        EvalActivity::Idle => None,
        EvalActivity::ThreadBusy => Some(if i.state.stage.is_active() {
            Decision::Wait { stage: i.state.stage }
        } else {
            Decision::Noop
        }),
        EvalActivity::RebaseInFlight => Some(Decision::Wait { stage: AutopilotStage::Rebasing }),
        EvalActivity::AdvisorInFlight => Some(Decision::Wait { stage: AutopilotStage::RunningAdvisor }),
        EvalActivity::PrInFlight => Some(Decision::Wait { stage: AutopilotStage::PushingPr }),
    }
}

/// Return a human-escalation reason when the tracked PR is already merged or closed.
pub fn pr_terminal_reason(pr: &PrPolicy<'_>) -> Option<String> {
    let PrPolicy::Enabled { pr: Some(pr), .. } = pr else { return None };
    match pr.state {
        PrState::Merged => Some(format!("Pull request #{} is already merged on GitHub.", pr.number)),
        PrState::Closed => Some(format!("Pull request #{} was closed without merging.", pr.number)),
        PrState::Open | PrState::Draft => None,
    }
}

/// Return a human-escalation reason if blocking safeguards, a dirty worktree, or a terminal PR prevent dispatching a Verification fix turn.
pub fn fix_verification_blocker(checks: &[Check], dirty: bool, pr: &PrPolicy<'_>) -> Option<String> {
    blocking_safeguard_reason(checks)
        .or_else(|| dirty.then(|| "Worktree has uncommitted changes. Commit or discard them before Auto-pilot can continue.".into()))
        .or_else(|| pr_terminal_reason(pr))
}

fn pr_terminal_decision(pr: &PrPolicy<'_>) -> Option<Decision> { pr_terminal_reason(pr).map(|reason| Decision::PauseForPrTerminal { reason }) }

fn with_retry_note(mut prompt: String, state: &ThreadAutopilot, budget: LoopBudget, sig: &str) -> String {
    let (last, rep) = match budget {
        LoopBudget::Review => (state.last_finding_sig.as_deref(), state.repeat_count),
        LoopBudget::Rebase => (state.last_rebase_sig.as_deref(), state.rebase_repeat_count),
    };
    if last == Some(sig) && rep >= 1 { prompt.push_str("\n\nRetry note: your previous turn did not clear these exact items. Try a different approach, or explain in your report what is blocking you."); }
    prompt
}

fn append_pending_safeguards(prompt: &mut String, checks: &[Check], head: &str) {
    use std::fmt::Write;
    let pending = pending_safeguards(checks, Some(head));
    if !pending.is_empty() {
        prompt.push_str("\n\nAlso verify these open/stale safeguards on your new commit and report their status in `loom-report`:\n");
        for c in pending { let _ = writeln!(prompt, "- [{}] ({}) {}", c.id, c.state(Some(head)), c.text); }
    }
    let verified: Vec<&Check> = checks.iter().filter(|c| c.status == Status::Verified && c.settled(Some(head))).collect();
    if !verified.is_empty() {
        prompt.push_str("\nAlso re-verify these safeguards that will become Stale on your new commit (include their [id] in loom-report):\n");
        for c in verified { let _ = writeln!(prompt, "- [{}] (Verified) {}", c.id, c.text); }
    }
}

fn verify_pending_safeguards(i: &EvalInputs<'_>, head: &str, max_loops: u8) -> Option<Decision> {
    let pending = pending_safeguards(i.checks, Some(head));
    if pending.is_empty() { return None; }
    let rebase_only = i.state.rebase_refresh && pending.iter().all(|c| c.status == Status::Verified && c.stale(Some(head)));
    let (budget, sig) = if rebase_only {
        (LoopBudget::Rebase, format!("rebase:{}", safeguards_signature(&pending)))
    } else {
        (LoopBudget::Review, safeguards_signature(&pending))
    };
    if let Some(reason) = circuit_trip_reason(i.state, budget, &sig, max_loops) {
        return Some(Decision::TripCircuit { reason, signature: sig });
    }
    Some(Decision::VerifySafeguards { prompt: with_retry_note(verify_safeguards_prompt(&pending, head), i.state, budget, &sig), signature: sig })
}

fn pr_attention_decision(i: &EvalInputs<'_>, head: &str) -> Option<Decision> {
    let PrPolicy::Enabled { pr: Some(pr), .. } = i.pr else { return None };
    if !pr.is_live() || !pr.head.as_deref().is_none_or(|ph| ph == head) {
        return None;
    }
    let blocking: Vec<String> = pr
        .attention_reasons()
        .into_iter()
        .filter(|r| !matches!(r, crate::pr::PrAttentionReason::Conflicts))
        .map(|r| r.label())
        .collect();
    if blocking.is_empty() {
        return None;
    }
    Some(Decision::PauseForPrAttention {
        reason: format!("Pull request #{} needs attention: {}.", pr.number, blocking.join(" · ")),
    })
}

fn decide_after_advisor(i: &EvalInputs<'_>, head: &str, r: &AdvisorRecord, max_loops: u8) -> Decision {
    let matched = unresolved_matched_findings(&r.findings, i.threshold, i.checks, Some(head));
    let conflict = match &i.base_status {
        BaseStatus::Conflicting(s) if !s.is_empty() => Some(s.as_str()),
        BaseStatus::Current | BaseStatus::Moved | BaseStatus::Conflicting(_) => None,
    };
    let eager_rebase = i.rebase_policy == RebasePolicy::OnConflict;
    if matched.iter().any(|f| !is_minor_nit(f)) {
        let skipped = r.findings.len().saturating_sub(matched.len());
        let adv_sig = findings_signature(&matched);
        if let Some(reason) = circuit_trip_reason(i.state, LoopBudget::Review, &adv_sig, max_loops) {
            return Decision::TripCircuit { reason, signature: adv_sig };
        }
        let mut prompt = with_retry_note(address_advisor_prompt(&matched, i.threshold), i.state, LoopBudget::Review, &adv_sig);
        append_pending_safeguards(&mut prompt, i.checks, head);
        if eager_rebase && let Some(conflict_sig) = conflict {
            if let Some(reason) = circuit_trip_reason(i.state, LoopBudget::Rebase, conflict_sig, max_loops) {
                return Decision::TripCircuit { reason, signature: conflict_sig.to_owned() };
            }
            return Decision::RebaseAndAddressAdvisor {
                prompt,
                rebase_signature: conflict_sig.to_owned(),
                advisor_signature: adv_sig,
                matched_count: matched.len(),
                skipped_count: skipped,
            };
        }
        return Decision::AddressAdvisor { prompt, signature: adv_sig, matched_count: matched.len(), skipped_count: skipped };
    }
    if let Some(decision) = verify_pending_safeguards(i, head, max_loops) {
        return decision;
    }
    if eager_rebase && let Some(conflict_sig) = conflict {
        if let Some(reason) = circuit_trip_reason(i.state, LoopBudget::Rebase, conflict_sig, max_loops) {
            return Decision::TripCircuit { reason, signature: conflict_sig.to_owned() };
        }
        let (minor_notes_prompt, minor_notes_count) = if matched.is_empty() {
            (None, 0)
        } else {
            (Some(minor_notes_rebase_prompt(&matched)), matched.len())
        };
        return Decision::AskRebase { signature: conflict_sig.to_owned(), minor_notes_prompt, minor_notes_count };
    }
    if let PrPolicy::Enabled { needs_push: true, .. } = i.pr
        && i.state.last_pushed_head.as_deref() != Some(head)
    {
        return Decision::PushPr;
    }
    if let Some(decision) = pr_attention_decision(i, head) {
        return decision;
    }
    let base_stale = !eager_rebase && !matches!(i.base_status, BaseStatus::Current);
    if i.state.stage == AutopilotStage::ReadyToSign
        && i.state.ready_head.as_deref() == Some(head)
        && i.state.base_stale == base_stale
    {
        return Decision::Noop;
    }
    Decision::ReadyToSign { head: head.to_owned(), skipped_advisory: r.findings.len(), base_stale }
}

pub fn fix_verification_decision(failures: &[TestFailure], checks: &[Check], head: Option<&str>, state: &ThreadAutopilot, max_loops: u8) -> Option<Decision> {
    let unresolved = unresolved_verification_failures(failures);
    if unresolved.is_empty() { return None; }
    let sig = verification_signature(&unresolved);
    if let Some(reason) = circuit_trip_reason(state, LoopBudget::Review, &sig, max_loops) {
        return Some(Decision::TripCircuit { reason, signature: sig });
    }
    let mut prompt = with_retry_note(fix_verification_prompt(&unresolved, head), state, LoopBudget::Review, &sig);
    if let Some(h) = head.filter(|h| !h.is_empty()) { append_pending_safeguards(&mut prompt, checks, h); }
    Some(Decision::FixVerification { prompt, signature: sig, failure_count: unresolved.len() })
}

/// Pure deterministic Auto-pilot decision function.
pub fn decide(i: &EvalInputs<'_>) -> Decision {
    if i.eligibility != Eligibility::Eligible || i.state.paused_by_user || i.state.stage == AutopilotStage::CircuitTripped {
        return Decision::Noop;
    }
    if let Some(wait) = activity_wait_decision(i) {
        return wait;
    }
    let Some(head) = i.head.filter(|h| !h.is_empty()) else {
        return Decision::Noop;
    };
    if let Some(reason) = blocking_safeguard_reason(i.checks) {
        return Decision::PauseForHuman { reason };
    }
    if i.dirty {
        return Decision::PauseForHuman {
            reason: "Worktree has uncommitted changes. Commit or discard them before Auto-pilot can continue.".into(),
        };
    }
    if let Some(decision) = pr_terminal_decision(&i.pr) {
        return decision;
    }
    let max_loops = clamp_max_loops(i.max_loops);
    if i.advisor.filter(|r| r.head == head).is_some_and(|r| r.status == ReviewStatus::Running) {
        return Decision::Wait { stage: AutopilotStage::RunningAdvisor };
    }
    if i.fix_verification && let Some(decision) = fix_verification_decision(i.verification_failures, i.checks, Some(head), i.state, max_loops) {
        return decision;
    }
    match i.advisor.filter(|r| r.head == head) {
        Some(r) if r.status == ReviewStatus::Failed => {
            let detail = r.error.as_deref().unwrap_or("unknown error");
            Decision::PauseForHuman { reason: format!("Advisor review did not finish: {detail}") }
        }
        None => Decision::RunAdvisor,
        Some(r) => decide_after_advisor(i, head, r, max_loops),
    }
}

/// Check if dispatching `sig` on `budget` would trip either the duplicate-signature cap or `max_loops`.
pub fn circuit_trip_reason(
    state: &ThreadAutopilot,
    budget: LoopBudget,
    sig: &str,
    max_loops: u8,
) -> Option<String> {
    // A settled `ReadyToSign` thread encountering new external base movement starts a fresh rebase
    // cycle instead of tripping on rebase churn from earlier completed cycles.
    if budget == LoopBudget::Rebase && state.stage == AutopilotStage::ReadyToSign {
        return None;
    }
    let cap = clamp_max_loops(max_loops);
    let (used, last_sig, repeats, kind) = match budget {
        LoopBudget::Review => (
            state.loops,
            state.last_finding_sig.as_deref(),
            state.repeat_count,
            "review",
        ),
        LoopBudget::Rebase => (
            state.rebase_loops,
            state.last_rebase_sig.as_deref(),
            state.rebase_repeat_count,
            "rebase",
        ),
    };
    if last_sig == Some(sig) && repeats >= DUPLICATE_SIGNATURE_LIMIT {
        return Some(format!(
            "Auto-pilot stopped: the same {kind} issue repeated {repeats} times without clearing."
        ));
    }
    if used >= cap {
        return Some(format!(
            "Auto-pilot stopped after reaching the {kind} retry limit ({used}/{cap} {kind} loops)."
        ));
    }
    None
}

/// Plain-English halt reason when any safeguard is `NeedsYou` or `Failed`.
pub fn blocking_safeguard_reason(checks: &[Check]) -> Option<String> {
    let failed: Vec<&Check> = checks
        .iter()
        .filter(|c| c.status == Status::Failed)
        .collect();
    let needs_you: Vec<&Check> = checks.iter().filter(|c| c.status == Status::NeedsYou).collect();
    if failed.is_empty() && needs_you.is_empty() {
        return None;
    }
    let names = |list: &[&Check]| -> String {
        list.iter().map(|c| format!("\"{}\"", clip(&c.text, 80))).collect::<Vec<_>>().join(", ")
    };
    let mut parts = Vec::new();
    if !failed.is_empty() {
        parts.push(format!("{} failed: {}", plural(failed.len(), "safeguard"), names(&failed)));
    }
    if !needs_you.is_empty() {
        parts.push(format!("{} needs you: {}", plural(needs_you.len(), "safeguard"), names(&needs_you)));
    }
    Some(format!("Auto-pilot paused — {}.", parts.join("; ")))
}

/// Safeguards that are Open or Stale at `head` (never includes `NeedsYou`, `Failed`, or settled).
pub fn pending_safeguards<'a>(checks: &'a [Check], head: Option<&str>) -> Vec<&'a Check> {
    checks
        .iter()
        .filter(|c| c.status == Status::Open || c.stale(head))
        .collect()
}

/// Findings matching `threshold` that are not already resolved by a settled or dismissed linked safeguard.
fn unresolved_matched_findings<'a>(
    findings: &'a [Finding],
    threshold: AutopilotAdvisorThreshold,
    checks: &[Check],
    head: Option<&str>,
) -> Vec<&'a Finding> {
    findings.iter().filter(|f| {
        if !threshold.matches(f) { return false; }
        if let Some(id) = f.check_id {
            match checks.iter().find(|c| c.id == id) {
                Some(c) if c.settled(head) => return false,
                None => return false,
                Some(_) => {}
            }
        }
        true
    }).collect()
}

fn normalize_key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Stable deterministic signature for a set of matched Advisor findings.
pub fn findings_signature(findings: &[&Finding]) -> String {
    let mut keys: Vec<String> = findings
        .iter()
        .map(|f| {
            format!(
                "{}:{}:{}",
                crate::model::word(&f.severity),
                normalize_key(&f.location),
                normalize_key(&f.title)
            )
        })
        .collect();
    keys.sort();
    keys.dedup();
    format!("advisor:{}", keys.join("|"))
}

/// Stable deterministic signature for a set of pending (Open/Stale) safeguards.
pub fn safeguards_signature(checks: &[&Check]) -> String {
    let mut ids: Vec<u64> = checks.iter().map(|c| c.id).collect();
    ids.sort_unstable();
    ids.dedup();
    let joined: Vec<String> = ids.into_iter().map(|id| id.to_string()).collect();
    format!("safeguards:{}", joined.join(","))
}

/// Unresolved non-safeguard Verification failures eligible for Auto-pilot remediation.
/// `Status::Failed` safeguards always halt via [`blocking_safeguard_reason`] and are never auto-fixed.
pub fn unresolved_verification_failures(failures: &[TestFailure]) -> Vec<&TestFailure> {
    failures.iter().filter(|f| f.suite != "safeguard").collect()
}

/// Stable deterministic signature for a set of unresolved Verification failures.
pub fn verification_signature(failures: &[&TestFailure]) -> String {
    let mut keys: Vec<String> = failures
        .iter()
        .map(|f| format!("{}:{}", normalize_key(&f.suite), normalize_key(&f.test_name)))
        .collect();
    keys.sort();
    keys.dedup();
    format!("verification:{}", keys.join("|"))
}

/// Prompt bundling unresolved Verification failures into one fix turn.
pub fn fix_verification_prompt(failures: &[&TestFailure], head: Option<&str>) -> String {
    let head_tag = head
        .filter(|h| !h.is_empty())
        .map(|h| format!(" (commit `{}`)", h.chars().take(7).collect::<String>()))
        .unwrap_or_default();
    let mut out = format!(
        "Fix the {} failing verification {}{head_tag}. Keep this turn fast:\n1. Fix only the failing checks listed below.\n2. Re-run only those specific checks or tests. Avoid full-workspace suites or full gates.\n3. Commit your fixes. Do not push or merge.\n4. Report your results in `loom-report`.\n",
        failures.len(),
        if failures.len() == 1 { "check" } else { "checks" },
    );
    for (idx, f) in failures.iter().enumerate() {
        let loc = f
            .location
            .as_deref()
            .filter(|l| !l.trim().is_empty())
            .map(|l| format!(" ({l})"))
            .unwrap_or_default();
        let cmd = if f.command.trim().is_empty() {
            String::new()
        } else {
            format!(" (command: `{}`)", f.command.trim())
        };
        out.push_str(&format!(
            "\n{}. [{}] `{}`{}{}: {}\n",
            idx + 1,
            f.suite,
            f.test_name,
            loc,
            cmd,
            clip(f.summary.trim(), 160)
        ));
        if failures.len() <= 5 && !f.excerpt.trim().is_empty() {
            out.push_str(&format!("```\n{}\n```\n", clip(f.excerpt.trim(), 400)));
        }
    }
    out
}

/// Stable deterministic signature for a conflict against base.
pub fn conflict_signature(source: &str, head: &str) -> String {
    format!("conflict:{source}:{head}")
}

/// Prompt dispatched in Stage 1 / 5 to verify Open or Stale safeguards at `head`.
pub fn verify_safeguards_prompt(pending: &[&Check], head: &str) -> String {
    let short_head: String = head.chars().take(7).collect();
    let mut out = format!(
        "Auto-pilot safeguard check (commit `{short_head}`). Verify the {} listed below:\n",
        plural(pending.len(), "safeguard")
    );
    for c in pending {
        let state = c.state(Some(head));
        out.push_str(&format!("- [{}] ({state}) {}\n", c.id, clip(&c.text, 160)));
    }
    out.push_str("\nFollow these steps:\n1. Run only the narrowest check or test that proves each listed safeguard. Avoid full-workspace rebuilds unless a safeguard requires one.\n2. Record fresh evidence from this branch in `loom-report`.\n3. Mark any safeguard you cannot check as `needs_you`, or `failed` if broken.\n4. Do not push or merge.");
    out
}

fn append_findings(out: &mut String, findings: &[&Finding], with_safeguard: bool) {
    use std::fmt::Write;
    for (idx, f) in findings.iter().enumerate() {
        let loc = if f.location.trim().is_empty() { String::new() } else { format!(" ({})", f.location.trim()) };
        let sg = if with_safeguard { f.check_id.map(|id| format!(" [safeguard #{id}]")).unwrap_or_default() } else { String::new() };
        let _ = writeln!(out, "\n{}. [{}]{}{} {}: {}", idx + 1, f.severity.label(), loc, sg, f.title.trim(), f.detail.trim());
    }
}

/// Prompt dispatched in Stage 3 bundling all matched Advisor findings into one turn.
pub fn address_advisor_prompt(findings: &[&Finding], threshold: AutopilotAdvisorThreshold) -> String {
    let mut out = format!(
        "Auto-pilot Advisor review ({} matching `{}` threshold). Keep this turn fast:\n1. Make only targeted fixes at the listed locations.\n2. Run only the narrowest check or test covering the changed files. Avoid full-workspace suites or full gates unless a safeguard requires them.\n3. Commit your fixes. Do not push or merge.\n4. Re-verify any safeguards that become stale on the new commit.\n5. Report your results in `loom-report`.\n",
        plural(findings.len(), "finding"),
        threshold.label()
    );
    append_findings(&mut out, findings, true);
    out
}

/// Supplementary prompt folded into a rebase turn when `AllNotes` has Minor-only Advisor notes.
pub fn minor_notes_rebase_prompt(findings: &[&Finding]) -> String {
    let mut out = format!(
        "While rebasing, also fold in {} optional Minor Advisor {} if straightforward:\n",
        findings.len(),
        if findings.len() == 1 { "note" } else { "notes" }
    );
    append_findings(&mut out, findings, false);
    out
}

/// Consecutive identical tool calls in one turn before [`LoopGuard`] blocks the next one.
pub const MAX_IDENTICAL_CALLS: u8 = 5;
/// Denied tool calls in one turn before [`DenialBreaker`] trips.
pub const MAX_TURN_DENIALS: u8 = 3;
/// Signature a denial trip records on [`ThreadAutopilot::trip_circuit`].
pub const DENIAL_SIGNATURE: &str = "denials:turn";

/// Detects a worker stuck repeating one tool call. A call is keyed by its tool name and its input
/// as canonical JSON (object keys sorted), so a reordered input is the same call. Any different
/// call clears the run. Pure and synchronous: the hub owns one per live thread and clears it at
/// each turn start and end.
#[derive(Clone, Debug, Default)]
pub struct LoopGuard {
    last: Option<String>,
    run: u8,
}

impl LoopGuard {
    /// `tool` (lowercased) and the sorted JSON of `input`, joined by a NUL.
    pub fn key(tool: &str, input: &serde_json::Value) -> String {
        fn canon(v: &serde_json::Value, out: &mut String) {
            match v {
                serde_json::Value::Object(m) => {
                    let mut keys: Vec<&String> = m.keys().collect();
                    keys.sort();
                    out.push('{');
                    for (i, k) in keys.into_iter().enumerate() {
                        if i > 0 { out.push(','); }
                        out.push_str(&serde_json::Value::String(k.clone()).to_string());
                        out.push(':');
                        canon(&m[k], out);
                    }
                    out.push('}');
                }
                serde_json::Value::Array(a) => {
                    out.push('[');
                    for (i, x) in a.iter().enumerate() {
                        if i > 0 { out.push(','); }
                        canon(x, out);
                    }
                    out.push(']');
                }
                serde_json::Value::Null
                | serde_json::Value::Bool(_)
                | serde_json::Value::Number(_)
                | serde_json::Value::String(_) => out.push_str(&v.to_string()),
            }
        }
        let mut out = tool.to_ascii_lowercase();
        out.push('\0');
        canon(input, &mut out);
        out
    }

    /// Record one call. True when it is the [`MAX_IDENTICAL_CALLS`]th identical call in a row (or
    /// a later one): the caller must block it.
    pub fn observe(&mut self, tool: &str, input: &serde_json::Value) -> bool {
        let key = Self::key(tool, input);
        if self.last.as_deref() == Some(key.as_str()) {
            self.run = self.run.saturating_add(1);
        } else {
            self.last = Some(key);
            self.run = 1;
        }
        self.run >= MAX_IDENTICAL_CALLS
    }

    pub fn reset(&mut self) {
        *self = LoopGuard::default();
    }
}

/// The reason a blocked repeat is sent to the worker and shown on the card.
pub fn loop_block_reason(tool: &str) -> String {
    format!("Loom stopped this call: {tool} ran with the same input {MAX_IDENTICAL_CALLS} times in a row. Change your approach, or say in your report what is blocking you.")
}

/// Counts the tool calls denied in one turn (by the user, by a mode, or by [`LoopGuard`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DenialBreaker {
    denials: u8,
}

impl DenialBreaker {
    /// Count one denial. True exactly once per turn, on the [`MAX_TURN_DENIALS`]th.
    pub fn record(&mut self) -> bool {
        self.denials = self.denials.saturating_add(1);
        self.denials == MAX_TURN_DENIALS
    }

    pub fn count(&self) -> u8 {
        self.denials
    }

    pub fn reset(&mut self) {
        self.denials = 0;
    }
}

/// Plain-English reason Auto-pilot stops after [`MAX_TURN_DENIALS`] denied tool calls in a turn.
pub fn denial_trip_reason() -> String {
    format!("Auto-pilot stopped: {MAX_TURN_DENIALS} tool calls were denied in one turn, so the worker is stuck or reaching past its limits. Take over, then resume Auto-pilot when it is unblocked.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::advisor::{Category, Verdict};
    use crate::checks::{Evidence, Origin};

    fn finding(sev: Severity, escalate: bool, loc: &str, title: &str) -> Finding {
        Finding {
            severity: sev,
            category: Category::Defect,
            location: loc.into(),
            title: title.into(),
            detail: format!("Detail for {title}"),
            escalate,
            safeguard: escalate.then(|| title.into()),
            check_id: None,
        }
    }

    fn check(id: u64, status: Status, head: Option<&str>) -> Check {
        Check {
            id,
            text: format!("Safeguard {id}"),
            created: 100,
            origin: Origin::User,
            why: None,
            status,
            evidence: head.map(|h| Evidence { text: "ok".into(), head: Some(h.into()), ..Evidence::default() }),
            source: None,
            updated: 100,
        }
    }

    fn clean_advisor(head: &str) -> AdvisorRecord {
        AdvisorRecord {
            rules: Vec::new(),
            head: head.into(),
            status: ReviewStatus::Done,
            verdict: Verdict::Clean,
            ..AdvisorRecord::default()
        }
    }

    fn base_inputs<'a>(
        checks: &'a [Check],
        advisor: Option<&'a AdvisorRecord>,
        state: &'a ThreadAutopilot,
    ) -> EvalInputs<'a> {
        EvalInputs {
            eligibility: Eligibility::Eligible,
            activity: EvalActivity::Idle,
            dirty: false,
            head: Some("aaaa1111"),
            checks,
            fix_verification: false,
            verification_failures: &[],
            advisor,
            threshold: AutopilotAdvisorThreshold::MajorAndAbove,
            max_loops: DEFAULT_MAX_LOOPS,
            pr: PrPolicy::Disabled,
            rebase_policy: RebasePolicy::default(),
            base_status: BaseStatus::Current,
            state,
        }
    }

    #[test]
    fn advisor_threshold_filters_exact_severity_and_escalations() {
        let findings = [
            finding(Severity::Blocker, false, "a.rs:1", "Panic on empty input"),
            finding(Severity::Major, false, "b.rs:2", "Missing retry backoff"),
            finding(Severity::Minor, true, "c.rs:3", "Unproved safeguard"),
            finding(Severity::Minor, false, "d.rs:4", "Naming nit"),
        ];
        assert_eq!(findings.iter().filter(|f| AutopilotAdvisorThreshold::BlockersOnly.matches(f)).count(), 2);
        assert_eq!(findings.iter().filter(|f| AutopilotAdvisorThreshold::MajorAndAbove.matches(f)).count(), 3);
        assert_eq!(findings.iter().filter(|f| AutopilotAdvisorThreshold::AllNotes.matches(f)).count(), 4);
    }

    #[test]
    fn needs_you_and_failed_safeguards_halt_immediately_before_everything_else() {
        let state = ThreadAutopilot::default();
        let checks = vec![
            check(1, Status::Open, None),
            check(2, Status::NeedsYou, None),
        ];
        let d = decide(&base_inputs(&checks, None, &state));
        assert!(matches!(d, Decision::PauseForHuman { ref reason } if reason.contains("needs you")));

        let checks_failed = vec![check(1, Status::Failed, None)];
        let d2 = decide(&base_inputs(&checks_failed, None, &state));
        assert!(matches!(d2, Decision::PauseForHuman { ref reason } if reason.contains("failed")));
    }

    fn assert_pr_push_and_ready_stages(state: &mut ThreadAutopilot) {
        let verified3 = vec![check(1, Status::Verified, Some("cccc3333"))];
        let clean3 = clean_advisor("cccc3333");
        let mut inp = base_inputs(&verified3, Some(&clean3), state);
        inp.head = Some("cccc3333");
        inp.pr = PrPolicy::Enabled { pr: None, needs_push: true };
        assert_eq!(decide(&inp), Decision::PushPr);
        state.last_pushed_head = Some("cccc3333".into());

        let mut inp = base_inputs(&verified3, Some(&clean3), state);
        inp.head = Some("cccc3333");
        inp.pr = PrPolicy::Enabled { pr: None, needs_push: false };
        assert_eq!(decide(&inp), Decision::ReadyToSign { head: "cccc3333".into(), skipped_advisory: 0, base_stale: false });
        state.mark_ready("cccc3333".into());

        let mut inp = base_inputs(&verified3, Some(&clean3), state);
        inp.head = Some("cccc3333");
        inp.pr = PrPolicy::Enabled { pr: None, needs_push: false };
        assert_eq!(decide(&inp), Decision::Noop);
    }

    #[test]
    fn full_seven_stage_progression_stops_hard_at_ready_to_sign() {
        let mut state = ThreadAutopilot::default();
        let open = vec![check(1, Status::Open, None)];
        assert_eq!(decide(&base_inputs(&open, None, &state)), Decision::RunAdvisor);

        let adv_findings = AdvisorRecord {
            rules: Vec::new(),
            head: "aaaa1111".into(),
            status: ReviewStatus::Done,
            verdict: Verdict::Findings,
            findings: vec![
                finding(Severity::Major, false, "src/lib.rs:10", "Race condition"),
                finding(Severity::Minor, false, "src/lib.rs:20", "Minor nit"),
            ],
            ..AdvisorRecord::default()
        };
        let Decision::AddressAdvisor { signature, matched_count, skipped_count, .. } =
            decide(&base_inputs(&open, Some(&adv_findings), &state))
        else {
            panic!("expected AddressAdvisor");
        };
        assert_eq!((matched_count, skipped_count), (1, 1));
        state.record_dispatch(AutopilotStage::AddressingAdvisor, signature);
        assert_eq!(state.loops, 1);

        let clean2 = clean_advisor("bbbb2222");
        let mut inp_verify = base_inputs(&open, Some(&clean2), &state);
        inp_verify.head = Some("bbbb2222");
        let Decision::VerifySafeguards { signature, .. } = decide(&inp_verify) else {
            panic!("expected VerifySafeguards");
        };
        state.record_dispatch(AutopilotStage::VerifyingSafeguards, signature);
        assert_eq!(state.loops, 2);

        let verified2 = vec![check(1, Status::Verified, Some("bbbb2222"))];
        let mut inp4 = base_inputs(&verified2, Some(&clean2), &state);
        inp4.head = Some("bbbb2222");
        inp4.rebase_policy = RebasePolicy::OnConflict;
        inp4.base_status = BaseStatus::Conflicting("conflict:base:deadbeef:bbbb2222".into());
        assert_eq!(
            decide(&inp4),
            Decision::AskRebase { signature: "conflict:base:deadbeef:bbbb2222".into(), minor_notes_prompt: None, minor_notes_count: 0 }
        );
        state.record_dispatch(AutopilotStage::Rebasing, "conflict:base:deadbeef:bbbb2222".into());
        assert_eq!((state.loops, state.rebase_loops), (2, 1));

        assert_pr_push_and_ready_stages(&mut state);
    }

    #[test]
    fn duplicate_finding_signature_trips_circuit_breaker_before_max_loops() {
        let mut state = ThreadAutopilot::default();
        let verified = vec![check(1, Status::Verified, Some("aaaa1111"))];
        let adv = AdvisorRecord {
            rules: Vec::new(),
            head: "aaaa1111".into(),
            status: ReviewStatus::Done,
            verdict: Verdict::Findings,
            findings: vec![finding(Severity::Blocker, false, "a.rs:1", "Unchecked error")],
            ..AdvisorRecord::default()
        };
        // Attempt 1
        let sig1 = {
            let mut inp = base_inputs(&verified, Some(&adv), &state);
            inp.max_loops = 5;
            let Decision::AddressAdvisor { signature, .. } = decide(&inp) else { panic!("attempt 1") };
            signature
        };
        state.record_dispatch(AutopilotStage::AddressingAdvisor, sig1);
        assert_eq!((state.loops, state.repeat_count), (1, 1));

        // Attempt 2 (same finding repeats once)
        let sig2 = {
            let mut inp = base_inputs(&verified, Some(&adv), &state);
            inp.max_loops = 5;
            let Decision::AddressAdvisor { signature, .. } = decide(&inp) else { panic!("attempt 2") };
            signature
        };
        state.record_dispatch(AutopilotStage::AddressingAdvisor, sig2);
        assert_eq!((state.loops, state.repeat_count), (2, 2));

        // Attempt 3 -> trips duplicate-signature circuit breaker even though loops (2) < max_loops (5)!
        let mut inp3 = base_inputs(&verified, Some(&adv), &state);
        inp3.max_loops = 5;
        assert!(matches!(decide(&inp3), Decision::TripCircuit { .. }));
    }

    #[test]
    fn max_loops_trips_circuit_breaker_on_distinct_findings() {
        let mut state = ThreadAutopilot::default();
        state.record_dispatch(AutopilotStage::VerifyingSafeguards, "safeguards:1".into());
        state.record_dispatch(AutopilotStage::AddressingAdvisor, "advisor:one".into());

        let verified = vec![check(1, Status::Verified, Some("aaaa1111"))];
        let adv = AdvisorRecord {
            rules: Vec::new(),
            head: "aaaa1111".into(),
            status: ReviewStatus::Done,
            verdict: Verdict::Findings,
            findings: vec![finding(Severity::Major, false, "b.rs:5", "Distinct finding")],
            ..AdvisorRecord::default()
        };
        let mut inp = base_inputs(&verified, Some(&adv), &state);
        inp.max_loops = 2;

        assert!(matches!(decide(&inp), Decision::TripCircuit { ref reason, .. } if reason.contains("2/2")));
    }

    #[test]
    fn human_wins_preemption_blocks_all_autopilot_actions() {
        let mut state = ThreadAutopilot::default();
        state.pause_by_user();
        let open = vec![check(1, Status::Open, None)];
        assert_eq!(decide(&base_inputs(&open, None, &state)), Decision::Noop);

        // Explicit resume re-arms Auto-pilot.
        state.resume(AutopilotResume::Full, 3);
        assert_eq!(decide(&base_inputs(&open, None, &state)), Decision::RunAdvisor);
    }

    #[test]
    fn serde_roundtrip_and_defaults_backward_compatible() {
        let empty: ThreadAutopilot = serde_json::from_str("{}").unwrap();
        assert!(empty.is_default());
        assert_eq!(empty.stage, AutopilotStage::Idle);
        assert_eq!(empty.loops, 0);
        assert!(!empty.paused_by_user);

        let mut s = ThreadAutopilot::default();
        s.record_dispatch(AutopilotStage::AddressingAdvisor, "advisor:major:lib:bug".into());
        let json = serde_json::to_string(&s).unwrap();
        let back: ThreadAutopilot = serde_json::from_str(&json).unwrap();
        assert_eq!(back, s);

        // Threshold serde names
        assert_eq!(serde_json::to_string(&AutopilotAdvisorThreshold::BlockersOnly).unwrap(), "\"blockers_only\"");
        assert_eq!(serde_json::to_string(&AutopilotAdvisorThreshold::MajorAndAbove).unwrap(), "\"major_and_above\"");
        assert_eq!(serde_json::to_string(&AutopilotAdvisorThreshold::AllNotes).unwrap(), "\"all_notes\"");
    }

    #[test]
    fn hard_guardrail_autopilot_modules_have_zero_merge_call_paths() {
        let hub_src = include_str!("hub/autopilot.rs");
        let core_src = include_str!("autopilot.rs");
        for (name, src) in [("hub/autopilot.rs", hub_src), ("autopilot.rs", core_src)] {
            // Strip test module from autopilot.rs so this test's own assertions don't self-match.
            let code = src.split("#[cfg(test)]").next().unwrap_or(src);
            for forbidden in ["self.merge(", "self.merge_pr(", "Command::Merge", "git::merge(", "pr::merge_remote", "pr::merge_checked"] {
                assert!(!code.contains(forbidden), "{name} must never contain merge path `{forbidden}`");
            }
        }
    }

    #[test]
    fn separate_budgets_rebases_do_not_exhaust_advisor_and_vice_versa() {
        let verified = vec![check(1, Status::Verified, Some("aaaa1111"))];
        let clean = clean_advisor("aaaa1111");
        let adv_major = AdvisorRecord {
            rules: Vec::new(),
            head: "aaaa1111".into(),
            status: ReviewStatus::Done,
            verdict: Verdict::Findings,
            findings: vec![finding(Severity::Major, false, "src/lib.rs:10", "Missing validation")],
            ..AdvisorRecord::default()
        };

        // Part A: 3 rebases hit the rebase cap, yet Advisor still gets its full 3 review loops.
        let mut state = ThreadAutopilot::default();
        for i in 1..=3 {
            let sig = format!("conflict:base-{i}:aaaa1111");
            let mut inp = base_inputs(&verified, Some(&clean), &state);
            inp.rebase_policy = RebasePolicy::OnConflict;
            inp.base_status = BaseStatus::Conflicting(sig.clone());
            assert!(matches!(decide(&inp), Decision::AskRebase { .. }), "rebase {i}");
            state.record_dispatch(AutopilotStage::Rebasing, sig);
        }
        assert_eq!((state.rebase_loops, state.loops), (3, 0));

        // 4th distinct rebase trips the rebase circuit breaker with a clear rebase message.
        {
            let mut inp = base_inputs(&verified, Some(&clean), &state);
            inp.rebase_policy = RebasePolicy::OnConflict;
            inp.base_status = BaseStatus::Conflicting("conflict:base-4:aaaa1111".into());
            let Decision::TripCircuit { reason, .. } = decide(&inp) else {
                panic!("expected rebase circuit trip");
            };
            assert!(reason.contains("rebase retry limit (3/3 rebase loops)"), "{reason}");
        }

        // Without conflict, Advisor fix still runs because review budget is 0/3!
        let d_adv = decide(&base_inputs(&verified, Some(&adv_major), &state));
        assert!(matches!(d_adv, Decision::AddressAdvisor { .. }));

        // Part B: 3 review loops hit the review cap, yet a clean rebase still runs!
        let mut state2 = ThreadAutopilot::default();
        for i in 1..=3 {
            state2.record_dispatch(AutopilotStage::AddressingAdvisor, format!("advisor:bug-{i}"));
        }
        assert_eq!((state2.loops, state2.rebase_loops), (3, 0));
        {
            let mut inp = base_inputs(&verified, Some(&clean), &state2);
            inp.rebase_policy = RebasePolicy::OnConflict;
            inp.base_status = BaseStatus::Conflicting("conflict:base-99:aaaa1111".into());
            assert!(matches!(decide(&inp), Decision::AskRebase { .. }));
        }
        // While another Advisor finding trips the review circuit breaker clearly.
        {
            let Decision::TripCircuit { reason, .. } = decide(&base_inputs(&verified, Some(&adv_major), &state2)) else {
                panic!("expected review circuit trip");
            };
            assert!(reason.contains("review retry limit (3/3 review loops)"), "{reason}");
        }
    }

    #[test]
    fn minor_only_advisor_nits_never_burn_standalone_loops_even_under_all_notes() {
        let state = ThreadAutopilot::default();
        let verified = vec![check(1, Status::Verified, Some("aaaa1111"))];
        let adv_minor_only = AdvisorRecord {
            rules: Vec::new(),
            head: "aaaa1111".into(),
            status: ReviewStatus::Done,
            verdict: Verdict::Findings,
            findings: vec![
                finding(Severity::Minor, false, "src/lib.rs:12", "Rename local variable"),
                finding(Severity::Minor, false, "src/lib.rs:44", "Could simplify comment"),
            ],
            ..AdvisorRecord::default()
        };

        // Under AllNotes with no conflict: does NOT burn a loop, goes straight to ReadyToSign.
        for threshold in AutopilotAdvisorThreshold::ALL {
            let mut inp = base_inputs(&verified, Some(&adv_minor_only), &state);
            inp.threshold = threshold;
            assert_eq!(
                decide(&inp),
                Decision::ReadyToSign { head: "aaaa1111".into(), skipped_advisory: 2, base_stale: false },
                "threshold {threshold:?} must not loop on Minor-only nits"
            );
        }

        // Under AllNotes WITH a base conflict (OnConflict policy): folds Minor notes into the rebase turn (0 review loops).
        {
            let mut inp = base_inputs(&verified, Some(&adv_minor_only), &state);
            inp.threshold = AutopilotAdvisorThreshold::AllNotes;
            inp.rebase_policy = RebasePolicy::OnConflict;
            inp.base_status = BaseStatus::Conflicting("conflict:base-1:aaaa1111".into());
            let Decision::AskRebase { signature, minor_notes_prompt, minor_notes_count } = decide(&inp) else {
                panic!("expected AskRebase with folded Minor notes");
            };
            assert_eq!(signature, "conflict:base-1:aaaa1111");
            assert_eq!(minor_notes_count, 2);
            let prompt = minor_notes_prompt.expect("minor notes folded into rebase prompt");
            assert!(prompt.contains("Rename local variable"));
            assert!(prompt.contains("Could simplify comment"));
        }

        // Under MajorAndAbove WITH a base conflict (OnConflict policy): Minor notes stay excluded from rebase prompt.
        {
            let mut inp = base_inputs(&verified, Some(&adv_minor_only), &state);
            inp.threshold = AutopilotAdvisorThreshold::MajorAndAbove;
            inp.rebase_policy = RebasePolicy::OnConflict;
            inp.base_status = BaseStatus::Conflicting("conflict:base-1:aaaa1111".into());
            let Decision::AskRebase { minor_notes_prompt, minor_notes_count, .. } = decide(&inp) else {
                panic!("expected AskRebase");
            };
            assert_eq!(minor_notes_count, 0);
            assert!(minor_notes_prompt.is_none());
        }

        // Escalated Minor finding (touches a stated safeguard) IS substantive and still dispatches.
        let adv_escalated_minor = AdvisorRecord {
            rules: Vec::new(),
            head: "aaaa1111".into(),
            status: ReviewStatus::Done,
            verdict: Verdict::Findings,
            findings: vec![finding(Severity::Minor, true, "src/lib.rs:5", "Unproved safeguard")],
            ..AdvisorRecord::default()
        };
        assert!(matches!(
            decide(&base_inputs(&verified, Some(&adv_escalated_minor), &state)),
            Decision::AddressAdvisor { matched_count: 1, .. }
        ));
    }

    #[test]
    fn rebase_and_substantive_advisor_findings_batch_into_single_turn_and_respect_both_budgets() {
        let verified = vec![check(1, Status::Verified, Some("aaaa1111"))];
        let adv = AdvisorRecord {
            rules: Vec::new(),
            head: "aaaa1111".into(),
            status: ReviewStatus::Done,
            verdict: Verdict::Findings,
            findings: vec![
                finding(Severity::Major, false, "src/lib.rs:10", "Missing error check"),
                finding(Severity::Minor, false, "src/lib.rs:20", "Minor nit"),
            ],
            ..AdvisorRecord::default()
        };

        let mut state = ThreadAutopilot::default();
        {
            let mut inp = base_inputs(&verified, Some(&adv), &state);
            inp.threshold = AutopilotAdvisorThreshold::AllNotes;
            inp.rebase_policy = RebasePolicy::OnConflict;
            inp.base_status = BaseStatus::Conflicting("conflict:base-1:aaaa1111".into());
            let Decision::RebaseAndAddressAdvisor {
                prompt,
                rebase_signature,
                advisor_signature,
                matched_count,
                skipped_count,
            } = decide(&inp)
            else {
                panic!("expected batched RebaseAndAddressAdvisor");
            };
            assert_eq!(rebase_signature, "conflict:base-1:aaaa1111");
            assert_eq!((matched_count, skipped_count), (2, 0));
            assert!(prompt.contains("Missing error check"));
            assert!(prompt.contains("Minor nit"));
            state.record_batched_dispatch(rebase_signature, advisor_signature);
        }
        assert_eq!((state.loops, state.rebase_loops), (1, 1));

        // Exhausting rebase budget blocks batched rebase+advisor with a clear rebase trip.
        state.rebase_loops = 3;
        {
            let mut inp = base_inputs(&verified, Some(&adv), &state);
            inp.rebase_policy = RebasePolicy::OnConflict;
            inp.base_status = BaseStatus::Conflicting("conflict:base-2:aaaa1111".into());
            let Decision::TripCircuit { reason, .. } = decide(&inp) else {
                panic!("expected rebase budget trip");
            };
            assert!(reason.contains("rebase retry limit"), "{reason}");
        }

        // Exhausting review budget blocks batched rebase+advisor with a clear review trip.
        state.rebase_loops = 1;
        state.loops = 3;
        {
            let mut inp = base_inputs(&verified, Some(&adv), &state);
            inp.rebase_policy = RebasePolicy::OnConflict;
            inp.base_status = BaseStatus::Conflicting("conflict:base-2:aaaa1111".into());
            let Decision::TripCircuit { reason, .. } = decide(&inp) else {
                panic!("expected review budget trip");
            };
            assert!(reason.contains("review retry limit"), "{reason}");
        }
    }

    #[test]
    fn duplicate_signatures_stay_isolated_and_retry_one_targets_tripped_budget() {
        let mut state = ThreadAutopilot::default();
        // Review finding -> Rebase -> Same review finding: repeat_count must reach 2, NOT reset!
        state.record_dispatch(AutopilotStage::AddressingAdvisor, "advisor:same".into());
        state.record_dispatch(AutopilotStage::Rebasing, "conflict:base-1:h1".into());
        state.record_dispatch(AutopilotStage::AddressingAdvisor, "advisor:same".into());
        assert_eq!((state.loops, state.repeat_count), (2, 2));
        assert_eq!((state.rebase_loops, state.rebase_repeat_count), (1, 1));
        assert!(circuit_trip_reason(&state, LoopBudget::Review, "advisor:same", 5).is_some());
        assert!(circuit_trip_reason(&state, LoopBudget::Rebase, "conflict:base-1:h1", 5).is_none());

        // Tripping on rebase budget: RetryOne grants 1 rebase loop without clobbering review loops.
        let mut rebase_tripped = ThreadAutopilot {
            loops: 1,
            rebase_loops: 3,
            ..ThreadAutopilot::default()
        };
        rebase_tripped.trip_circuit(
            "Auto-pilot stopped after reaching the rebase retry limit (3/3 rebase loops).".into(),
            "conflict:base-3:h3".into(),
        );
        assert_eq!(rebase_tripped.display_budget(3), (3, "rebase"));
        rebase_tripped.resume(AutopilotResume::RetryOne, 3);
        assert_eq!((rebase_tripped.loops, rebase_tripped.rebase_loops), (1, 2));

        // Full resume resets both budgets.
        rebase_tripped.resume(AutopilotResume::Full, 3);
        assert_eq!((rebase_tripped.loops, rebase_tripped.rebase_loops), (0, 0));
    }

    #[test]
    fn review_trip_after_earlier_rebases_at_cap_attributes_to_review_not_rebase() {
        // Earlier rebases succeeded and left rebase_loops at cap (3/3), then review trips on duplicate
        // signature at loops=2. display_budget and RetryOne must target Review, not Rebase!
        let mut s = ThreadAutopilot {
            loops: 2,
            repeat_count: 2,
            rebase_loops: 3,
            ..ThreadAutopilot::default()
        };
        s.trip_circuit(
            "Auto-pilot stopped: the same review issue repeated 2 times without clearing.".into(),
            "advisor:major:lib:bug".into(),
        );
        assert_eq!(s.tripped_budget, Some(LoopBudget::Review));
        assert_eq!(s.display_budget(3), (2, "loop"));
        s.resume(AutopilotResume::RetryOne, 3);
        assert_eq!((s.loops, s.rebase_loops), (2, 3));
        assert_eq!(s.tripped_budget, None);

        // Same when loops also reached cap (3/3) while rebase_loops is 3/3.
        let mut s2 = ThreadAutopilot {
            loops: 3,
            rebase_loops: 3,
            ..ThreadAutopilot::default()
        };
        s2.trip_circuit(
            "Auto-pilot stopped after reaching the review retry limit (3/3 review loops).".into(),
            "advisor:major:lib:other".into(),
        );
        assert_eq!(s2.display_budget(3), (3, "loop"));
        s2.resume(AutopilotResume::RetryOne, 3);
        assert_eq!((s2.loops, s2.rebase_loops), (2, 3));

        // Symmetric: earlier review loops at cap (3/3), then rebase trips at 3/3.
        let mut s3 = ThreadAutopilot {
            loops: 3,
            rebase_loops: 3,
            ..ThreadAutopilot::default()
        };
        s3.trip_circuit(
            "Auto-pilot stopped after reaching the rebase retry limit (3/3 rebase loops).".into(),
            "conflict:base-3:h3".into(),
        );
        assert_eq!(s3.tripped_budget, Some(LoopBudget::Rebase));
        assert_eq!(s3.display_budget(3), (3, "rebase"));
        s3.resume(AutopilotResume::RetryOne, 3);
        assert_eq!((s3.loops, s3.rebase_loops), (3, 2));
    }

    #[test]
    fn live_pr_attention_at_current_head_pauses_before_ready_to_sign() {
        let head = "aaaa1111";
        let adv = clean_advisor(head);
        let state = ThreadAutopilot::default();
        let pr_failing = PullRequest {
            comments: Vec::new(),
            number: 77,
            url: "https://github.example.com/o/r/pull/77".into(),
            state: PrState::Open,
            review: Some("Changes requested".into()),
            head: Some(head.into()),
            checked: 10,
            mergeable: Some(crate::pr::Mergeable::Mergeable),
            base_ref: Some("main".into()),
            head_ref: None,
            failing_checks: vec!["clippy".into()],
            pending_checks: Vec::new(),
            passed_checks: 0,
            unresolved_threads: 2,
        };
        let mut inputs = base_inputs(&[], Some(&adv), &state);
        inputs.pr = PrPolicy::Enabled { pr: Some(&pr_failing), needs_push: false };

        let Decision::PauseForPrAttention { reason } = decide(&inputs) else {
            panic!("expected PauseForPrAttention, got {:?}", decide(&inputs));
        };
        assert!(reason.contains("#77"), "{reason}");
        assert!(reason.contains("CI failing: clippy"), "{reason}");
        assert!(reason.contains("Changes requested"), "{reason}");
        assert!(reason.contains("2 unresolved threads"), "{reason}");

        // If the PR head is stale (unpushed local commits), PushPr runs instead of pausing on stale CI.
        let mut stale_pr = pr_failing.clone();
        stale_pr.head = Some("older-head".into());
        let stale_inputs = EvalInputs { pr: PrPolicy::Enabled { pr: Some(&stale_pr), needs_push: true }, ..inputs };
        assert_eq!(decide(&stale_inputs), Decision::PushPr);
    }

    #[test]
    fn loop_guard_blocks_the_fifth_identical_call_in_a_row_and_any_other_call_clears_the_run() {
        let a = serde_json::json!({"command": "cargo test", "timeout": 5});
        let a_reordered = serde_json::json!({"timeout": 5, "command": "cargo test"});
        let mut g = LoopGuard::default();
        // Known good: four identical calls (even with reordered keys) all pass.
        for (n, input) in [&a, &a_reordered, &a, &a_reordered].into_iter().enumerate() {
            assert!(!g.observe("bash", input), "call {}", n + 1);
        }
        // Known bad: the fifth is blocked, and so is every identical call after it.
        assert!(g.observe("Bash", &a), "case-insensitive tool name keys the same call");
        assert!(g.observe("bash", &a));
        // A different input, or a different tool, clears the run.
        assert!(!g.observe("bash", &serde_json::json!({"command": "cargo test -q"})));
        for _ in 0..3 {
            assert!(!g.observe("bash", &a));
        }
        assert!(!g.observe("read", &a), "same input, other tool");
        for _ in 0..3 {
            assert!(!g.observe("bash", &a));
        }
        assert!(!g.observe("bash", &a), "4 in a row");
        assert!(g.observe("bash", &a), "5 in a row again");
        g.reset();
        assert!(!g.observe("bash", &a));
        // Nested objects and arrays are canonical too.
        let n1 = serde_json::json!({"edits": [{"b": 1, "a": 2}], "z": null});
        let n2 = serde_json::json!({"z": null, "edits": [{"a": 2, "b": 1}]});
        assert_eq!(LoopGuard::key("edit", &n1), LoopGuard::key("edit", &n2));
        assert_ne!(LoopGuard::key("edit", &n1), LoopGuard::key("edit", &serde_json::json!({"edits": [{"a": 2, "b": 2}], "z": null})));
        assert!(loop_block_reason("bash").contains("5 times in a row"));
    }

    #[test]
    fn denial_breaker_trips_exactly_once_on_the_third_denial_and_resets_per_turn() {
        let mut d = DenialBreaker::default();
        assert!(!d.record());
        assert!(!d.record());
        assert!(d.record(), "the third denial trips");
        assert!(!d.record(), "later denials in the same turn do not trip again");
        assert_eq!(d.count(), 4);
        d.reset();
        assert_eq!(d.count(), 0);
        assert!(!d.record() && !d.record() && d.record());
        // The trip lands on the persisted circuit with a reason a person can act on.
        let mut st = ThreadAutopilot::default();
        st.trip_circuit(denial_trip_reason(), DENIAL_SIGNATURE.into());
        assert_eq!(st.stage, AutopilotStage::CircuitTripped);
        assert_eq!(st.tripped_budget, Some(LoopBudget::Review));
        assert!(st.reason.as_deref().is_some_and(|r| r.contains("3 tool calls were denied") && r.contains("Take over")));
        let checks: Vec<Check> = Vec::new();
        let inputs = base_inputs(&checks, None, &st);
        assert_eq!(decide(&inputs), Decision::Noop, "a tripped thread dispatches nothing more");
    }
    #[test]
    fn an_unreadable_safeguards_stand_in_pauses_autopilot_for_the_person() {
        let state = ThreadAutopilot::default();
        let clean = clean_advisor("aaaa1111");
        // Known good: no safeguards at all (a missing file) goes on to ready-to-sign.
        assert!(matches!(decide(&base_inputs(&[], Some(&clean), &state)), Decision::ReadyToSign { .. }));
        // Known bad: the stand-in for a damaged file halts it.
        let stand_in = [crate::checks::unreadable()];
        let dec = decide(&base_inputs(&stand_in, Some(&clean), &state));
        let Decision::PauseForHuman { reason } = dec else {
            panic!("expected PauseForHuman, got {dec:?}");
        };
        assert!(reason.contains("could not be read"), "{reason}");
    }

    fn test_failure(suite: &str, name: &str, loc: Option<&str>, summary: &str) -> TestFailure {
        TestFailure {
            turn: 1,
            suite: suite.into(),
            test_name: name.into(),
            location: loc.map(str::to_owned),
            summary: summary.into(),
            excerpt: summary.into(),
            command: "cargo test -p loom-core".into(),
            exit_code: Some(101),
        }
    }

    #[test]
    fn fixing_verification_bundles_failures_into_one_loop_before_running_advisor() {
        let mut state = ThreadAutopilot::default();
        let failures = vec![
            test_failure("cargo", "cart::tests::applies_discount", Some("src/cart.rs:42"), "expected 1920, got 2000"),
            test_failure("pytest", "tests/test_tax.py::test_rounding", Some("tests/test_tax.py:18"), "assert 99 == 100"),
        ];

        // Opted out (default): skips straight to RunAdvisor even with failures present.
        let mut off = base_inputs(&[], None, &state);
        off.fix_verification = false;
        off.verification_failures = &failures;
        assert_eq!(decide(&off), Decision::RunAdvisor);

        // Opted in: bundles BOTH failures into 1 Review loop BEFORE RunningAdvisor.
        let mut on = base_inputs(&[], None, &state);
        on.fix_verification = true;
        on.verification_failures = &failures;
        let Decision::FixVerification { prompt, signature, failure_count } = decide(&on) else {
            panic!("expected FixVerification before RunAdvisor, got {:?}", decide(&on));
        };
        assert_eq!(failure_count, 2);
        assert!(prompt.contains("cart::tests::applies_discount"));
        assert!(prompt.contains("tests/test_tax.py::test_rounding"));
        assert!(signature.starts_with("verification:"));

        state.record_dispatch(AutopilotStage::FixingVerification, signature);
        assert_eq!(state.stage, AutopilotStage::FixingVerification);
        assert!(state.stage.is_active());
        assert_eq!(state.loops, 1, "bundled failures consume exactly 1 Review loop");
        assert_eq!(state.rebase_loops, 0, "must not consume Rebase budget");

        // Once the fix turn clears all failures, Auto-pilot proceeds to RunningAdvisor.
        let mut cleared = base_inputs(&[], None, &state);
        cleared.fix_verification = true;
        cleared.verification_failures = &[];
        assert_eq!(decide(&cleared), Decision::RunAdvisor);
    }

    #[test]
    fn fixing_verification_trips_circuit_on_duplicate_signature_and_max_loops() {
        // 1. 2x duplicate signature trips circuit even when max_loops = 5.
        let mut state = ThreadAutopilot::default();
        let failures = vec![test_failure("cargo", "auth::tests::rejects_expired", Some("src/auth.rs:10"), "boom")];
        for attempt in 1..=DUPLICATE_SIGNATURE_LIMIT {
            let mut inp = base_inputs(&[], None, &state);
            inp.fix_verification = true;
            inp.verification_failures = &failures;
            inp.max_loops = MAX_MAX_LOOPS;
            let Decision::FixVerification { signature, .. } = decide(&inp) else {
                panic!("attempt {attempt} should dispatch FixVerification");
            };
            state.record_dispatch(AutopilotStage::FixingVerification, signature);
        }
        assert_eq!(state.loops, DUPLICATE_SIGNATURE_LIMIT);
        assert_eq!(state.repeat_count, DUPLICATE_SIGNATURE_LIMIT);

        let mut inp = base_inputs(&[], None, &state);
        inp.fix_verification = true;
        inp.verification_failures = &failures;
        inp.max_loops = MAX_MAX_LOOPS;
        let trip = decide(&inp);
        assert!(
            matches!(trip, Decision::TripCircuit { ref reason, ref signature } if reason.contains("repeated 2 times") && signature.starts_with("verification:")),
            "expected duplicate-signature TripCircuit, got {trip:?}"
        );

        // 2. max_loops cap trips even when each attempt produces a distinct failure signature.
        let mut state2 = ThreadAutopilot::default();
        for i in 1..=2 {
            let f = vec![test_failure("cargo", &format!("mod::test_{i}"), None, "fail")];
            let mut inp2 = base_inputs(&[], None, &state2);
            inp2.fix_verification = true;
            inp2.verification_failures = &f;
            inp2.max_loops = 2;
            let Decision::FixVerification { signature, .. } = decide(&inp2) else {
                panic!("loop {i} should dispatch FixVerification");
            };
            state2.record_dispatch(AutopilotStage::FixingVerification, signature);
        }
        let f3 = vec![test_failure("cargo", "mod::test_3", None, "fail")];
        let mut inp3 = base_inputs(&[], None, &state2);
        inp3.fix_verification = true;
        inp3.verification_failures = &f3;
        inp3.max_loops = 2;
        assert!(
            matches!(decide(&inp3), Decision::TripCircuit { ref reason, .. } if reason.contains("2/2 review loops")),
            "expected max_loops TripCircuit, got {:?}",
            decide(&inp3)
        );
    }

    #[test]
    fn fixing_verification_respects_paused_by_user_preemption_and_failed_safeguards() {
        let failures = vec![test_failure("cargo", "cart::tests::fails", Some("src/cart.rs:12"), "boom")];

        // Human-wins preemption: paused_by_user immediately returns Noop.
        let mut paused = ThreadAutopilot::default();
        paused.pause_by_user();
        let mut inp = base_inputs(&[], None, &paused);
        inp.fix_verification = true;
        inp.verification_failures = &failures;
        assert_eq!(decide(&inp), Decision::Noop, "paused_by_user must preempt FixingVerification");

        // Status::Failed safeguards MUST keep halting via blocking_safeguard_reason.
        let fresh = ThreadAutopilot::default();
        let failed_sg = vec![check(1, Status::Failed, None)];
        let mut inp_sg = base_inputs(&failed_sg, None, &fresh);
        inp_sg.fix_verification = true;
        inp_sg.verification_failures = &failures;
        assert!(
            matches!(decide(&inp_sg), Decision::PauseForHuman { ref reason } if reason.contains("failed")),
            "Status::Failed safeguards must halt via blocking_safeguard_reason before FixingVerification"
        );

        // Explicit Review-button blocker matches decide() for dirty worktrees and merged/closed PRs.
        let mut pr = PullRequest {
            comments: Vec::new(),
            number: 42,
            url: "https://example.test/pr/42".into(),
            state: PrState::Merged,
            review: None,
            head: None,
            checked: 0,
            mergeable: None,
            base_ref: None,
            head_ref: None,
            failing_checks: Vec::new(),
            pending_checks: Vec::new(),
            passed_checks: 0,
            unresolved_threads: 0,
        };
        assert!(fix_verification_blocker(&[], true, &PrPolicy::Disabled).is_some_and(|r| r.contains("uncommitted")));
        assert!(fix_verification_blocker(&[], false, &PrPolicy::Enabled { pr: Some(&pr), needs_push: false }).is_some_and(|r| r.contains("already merged")));
        pr.state = PrState::Closed;
        assert!(fix_verification_blocker(&[], false, &PrPolicy::Enabled { pr: Some(&pr), needs_push: false }).is_some_and(|r| r.contains("closed")));
        pr.state = PrState::Open;
        assert!(fix_verification_blocker(&[], false, &PrPolicy::Enabled { pr: Some(&pr), needs_push: false }).is_none());
    }

    #[test]
    fn rebase_policy_at_land_defers_mid_flight_rebases_and_surfaces_base_stale() {
        assert_eq!(RebasePolicy::default(), RebasePolicy::AtLand);
        assert_eq!(serde_json::to_string(&RebasePolicy::AtLand).unwrap(), "\"at_land\"");
        assert_eq!(serde_json::to_string(&RebasePolicy::OnConflict).unwrap(), "\"on_conflict\"");

        let verified = vec![check(1, Status::Verified, Some("aaaa1111"))];
        let clean = clean_advisor("aaaa1111");
        let mut state = ThreadAutopilot::default();

        // 1. Base moved (or conflict detected) under default AtLand policy: NEVER emits AskRebase;
        //    goes straight to ReadyToSign with base_stale = true.
        let mut inp = base_inputs(&verified, Some(&clean), &state);
        inp.base_status = BaseStatus::Conflicting("conflict:base-deadbeef:aaaa1111".into());
        assert_eq!(
            decide(&inp),
            Decision::ReadyToSign { head: "aaaa1111".into(), skipped_advisory: 0, base_stale: true }
        );

        // 2. When substantive Advisor findings exist alongside a conflict under AtLand, dispatches
        //    AddressAdvisor (not RebaseAndAddressAdvisor) so mid-flight rebases stay deferred.
        let adv_major = AdvisorRecord {
            rules: Vec::new(),
            head: "aaaa1111".into(),
            status: ReviewStatus::Done,
            verdict: Verdict::Findings,
            findings: vec![finding(Severity::Major, false, "src/lib.rs:10", "Missing check")],
            ..AdvisorRecord::default()
        };
        let mut inp_adv = base_inputs(&verified, Some(&adv_major), &state);
        inp_adv.base_status = BaseStatus::Conflicting("conflict:base-deadbeef:aaaa1111".into());
        assert!(matches!(decide(&inp_adv), Decision::AddressAdvisor { .. }));

        // 3. Already ReadyToSign with base_stale=false; main moves later -> flips base_stale=true
        //    on ReadyToSign once, then settles back to Noop.
        state.mark_ready("aaaa1111".into());
        assert!(!state.base_stale);
        let mut inp_fresh = base_inputs(&verified, Some(&clean), &state);
        inp_fresh.base_status = BaseStatus::Current;
        assert_eq!(decide(&inp_fresh), Decision::Noop);

        let mut inp_moved = base_inputs(&verified, Some(&clean), &state);
        inp_moved.base_status = BaseStatus::Moved;
        assert_eq!(
            decide(&inp_moved),
            Decision::ReadyToSign { head: "aaaa1111".into(), skipped_advisory: 0, base_stale: true }
        );
        state.mark_ready_with_stale("aaaa1111".into(), true);
        assert!(state.base_stale);
        let mut inp_settled = base_inputs(&verified, Some(&clean), &state);
        inp_settled.base_status = BaseStatus::Moved;
        assert_eq!(decide(&inp_settled), Decision::Noop);

        // 4. Switching to OnConflict immediately dispatches AskRebase when conflict_sig is present.
        let mut inp_eager = base_inputs(&verified, Some(&clean), &state);
        inp_eager.rebase_policy = RebasePolicy::OnConflict;
        inp_eager.base_status = BaseStatus::Conflicting("conflict:base-deadbeef:aaaa1111".into());
        assert!(matches!(decide(&inp_eager), Decision::AskRebase { .. }));
    }

    #[test]
    fn refund_rebase_dispatch_restores_budget_and_idle() {
        let mut state = ThreadAutopilot::default();
        state.record_dispatch(AutopilotStage::Rebasing, "conflict:a".into());
        assert_eq!(state.rebase_loops, 1);
        assert_eq!(state.stage, AutopilotStage::Rebasing);

        state.refund_rebase_dispatch();
        assert_eq!(state.rebase_loops, 0);
        assert_eq!(state.last_rebase_sig.as_deref(), Some("conflict:a"));
        assert_eq!(state.rebase_repeat_count, 1);
        assert_eq!(state.stage, AutopilotStage::Idle);
    }

    #[test]
    fn retry_note_appended_only_on_repeated_signature() {
        let mut state = ThreadAutopilot::default();
        let verified = vec![check(1, Status::Verified, Some("aaaa1111"))];
        let adv = AdvisorRecord {
            rules: Vec::new(),
            head: "aaaa1111".into(),
            status: ReviewStatus::Done,
            verdict: Verdict::Findings,
            findings: vec![finding(Severity::Blocker, false, "a.rs:1", "Unchecked error")],
            ..AdvisorRecord::default()
        };

        let Decision::AddressAdvisor { prompt, signature, .. } = decide(&base_inputs(&verified, Some(&adv), &state)) else {
            panic!("expected AddressAdvisor on first attempt");
        };
        assert!(!prompt.contains("Retry note:"), "first attempt should not have Retry note: {prompt}");

        state.record_dispatch(AutopilotStage::AddressingAdvisor, signature);
        assert_eq!(state.repeat_count, 1);

        let Decision::AddressAdvisor { prompt: retry_prompt, .. } = decide(&base_inputs(&verified, Some(&adv), &state)) else {
            panic!("expected AddressAdvisor on repeated attempt");
        };
        assert!(retry_prompt.contains("Retry note:"), "repeated attempt should include Retry note: {retry_prompt}");
    }

    #[test]
    fn pipeline_stages_reflects_active_policy() {
        let mut s = crate::model::Settings { autopilot_fix_verification: false, autopilot_advisor_threshold: AutopilotAdvisorThreshold::MajorAndAbove, autopilot_rebase_policy: RebasePolicy::AtLand, pull_requests: false, ..crate::model::Settings::default() };
        assert_eq!(
            pipeline_stages(&s),
            vec!["Advisor (Major+)", "Safeguards", "Rebase (At Land)"]
        );

        s.autopilot_fix_verification = true;
        s.autopilot_advisor_threshold = AutopilotAdvisorThreshold::AllNotes;
        s.autopilot_rebase_policy = RebasePolicy::OnConflict;
        s.pull_requests = true;
        assert_eq!(
            pipeline_stages(&s),
            vec!["Fix failures", "Advisor (All notes)", "Safeguards", "Rebase (On conflict)", "PR push"]
        );
    }

    #[test]
    fn advisor_first_batches_open_safeguards_into_advisor_fix_turn() {
        let state = ThreadAutopilot::default();
        let open = vec![check(1, Status::Open, None)];
        assert_eq!(decide(&base_inputs(&open, None, &state)), Decision::RunAdvisor);

        let adv = AdvisorRecord {
            rules: Vec::new(),
            head: "aaaa1111".into(),
            status: ReviewStatus::Done,
            verdict: Verdict::Findings,
            findings: vec![finding(Severity::Major, false, "src/lib.rs:10", "Race condition")],
            ..AdvisorRecord::default()
        };
        let Decision::AddressAdvisor { prompt, .. } = decide(&base_inputs(&open, Some(&adv), &state)) else {
            panic!("expected AddressAdvisor");
        };
        assert!(prompt.contains("Race condition"), "{prompt}");
        assert!(prompt.contains("[1]"), "{prompt}");
    }

    #[test]
    fn fix_verification_batches_open_safeguards_into_one_turn() {
        let state = ThreadAutopilot::default();
        let open = vec![check(1, Status::Open, None)];
        let failures = vec![test_failure("cargo", "cart::tests::applies_discount", Some("src/cart.rs:42"), "expected 1920, got 2000")];
        let mut inp = base_inputs(&open, None, &state);
        inp.fix_verification = true;
        inp.verification_failures = &failures;
        let Decision::FixVerification { prompt, .. } = decide(&inp) else {
            panic!("expected FixVerification");
        };
        assert!(prompt.contains("cart::tests::applies_discount"), "{prompt}");
        assert!(prompt.contains("[1]"), "{prompt}");
    }

    #[test]
    fn verified_safeguards_listed_in_append_pending_safeguards_for_advisor_and_verification() {
        let state = ThreadAutopilot::default();
        let checks = vec![
            check(1, Status::Open, None),
            check(2, Status::Verified, Some("aaaa1111")),
        ];
        let adv = AdvisorRecord {
            rules: Vec::new(),
            head: "aaaa1111".into(),
            status: ReviewStatus::Done,
            verdict: Verdict::Findings,
            findings: vec![finding(Severity::Major, false, "src/lib.rs:10", "Race condition")],
            ..AdvisorRecord::default()
        };
        let Decision::AddressAdvisor { prompt: adv_prompt, .. } = decide(&base_inputs(&checks, Some(&adv), &state)) else {
            panic!("expected AddressAdvisor");
        };
        assert!(adv_prompt.contains("[1] (Open)"), "{adv_prompt}");
        assert!(adv_prompt.contains("[2] (Verified)"), "{adv_prompt}");
        assert!(adv_prompt.contains("become Stale on your new commit"), "{adv_prompt}");

        let failures = vec![test_failure("cargo", "cart::tests::applies_discount", Some("src/cart.rs:42"), "expected 1920, got 2000")];
        let Decision::FixVerification { prompt: fix_prompt, .. } =
            fix_verification_decision(&failures, &checks, Some("aaaa1111"), &state, DEFAULT_MAX_LOOPS)
                .expect("expected FixVerification")
        else {
            panic!("expected FixVerification");
        };
        assert!(fix_prompt.contains("[1] (Open)"), "{fix_prompt}");
        assert!(fix_prompt.contains("[2] (Verified)"), "{fix_prompt}");
        assert!(fix_prompt.contains("become Stale on your new commit"), "{fix_prompt}");
    }

    #[test]
    fn fix_verification_prompt_inlines_bounded_excerpt_for_small_batches() {
        let long_excerpt = "x".repeat(500);
        let mut f1 = test_failure("cargo", "cart::tests::applies_discount", Some("src/cart.rs:42"), "expected 1920");
        f1.excerpt = long_excerpt;
        let prompt_small = fix_verification_prompt(&[&f1], Some("aaaa1111"));
        assert!(prompt_small.contains("```\n"), "{prompt_small}");
        assert!(!prompt_small.contains(&"x".repeat(450)), "excerpt should be clipped to 400 chars: {prompt_small}");

        let f2 = test_failure("cargo", "t2", None, "fail 2");
        let f3 = test_failure("cargo", "t3", None, "fail 3");
        let f4 = test_failure("cargo", "t4", None, "fail 4");
        let f5 = test_failure("cargo", "t5", None, "fail 5");
        let f6 = test_failure("cargo", "t6", None, "fail 6");
        let prompt_large = fix_verification_prompt(&[&f1, &f2, &f3, &f4, &f5, &f6], Some("aaaa1111"));
        assert!(!prompt_large.contains("```\n"), "large batches (>5) should omit excerpts: {prompt_large}");
    }

    #[test]
    fn rebase_only_refresh_does_not_burn_review_loops_and_ready_rebase_churn_does_not_trip_breaker() {
        assert_eq!(DEFAULT_MAX_LOOPS, 3);
        assert_eq!(RebasePolicy::default(), RebasePolicy::AtLand);

        // Thread already spent all 3/3 review loops and 3/3 rebase loops before reaching ReadyToSign.
        let mut state = ThreadAutopilot { loops: 3, rebase_loops: 3, ..ThreadAutopilot::default() };
        state.mark_ready("aaaa1111".into());

        // External base churn arrives on ReadyToSign under OnConflict: must start a fresh rebase cycle, not trip.
        let verified = vec![check(1, Status::Verified, Some("aaaa1111"))];
        let clean = clean_advisor("aaaa1111");
        let mut inp_churn = base_inputs(&verified, Some(&clean), &state);
        inp_churn.rebase_policy = RebasePolicy::OnConflict;
        inp_churn.base_status = BaseStatus::Conflicting("conflict:base-9:aaaa1111".into());
        let Decision::AskRebase { signature: rebase_sig, .. } = decide(&inp_churn) else {
            panic!("ReadyToSign rebase churn must not trip circuit breaker");
        };
        state.record_dispatch(AutopilotStage::Rebasing, rebase_sig);
        assert_eq!((state.loops, state.rebase_loops, state.rebase_refresh), (3, 1, true));

        // After rebase moves HEAD to bbbb2222 and previously Verified safeguards go Stale,
        // re-verifying stale safeguards must use LoopBudget::Rebase and burn 0 Review loops.
        let stale_only = vec![check(1, Status::Verified, Some("aaaa1111"))];
        let clean2 = clean_advisor("bbbb2222");
        let mut inp_stale = base_inputs(&stale_only, Some(&clean2), &state);
        inp_stale.head = Some("bbbb2222");
        let Decision::VerifySafeguards { signature: v_sig, .. } = decide(&inp_stale) else {
            panic!("rebase-only stale safeguard refresh must not trip Review budget");
        };
        assert!(v_sig.starts_with("rebase:"), "expected rebase-scoped signature, got {v_sig}");
        state.record_dispatch(AutopilotStage::VerifyingSafeguards, v_sig);
        assert_eq!(state.loops, 3, "rebase-only safeguard refresh must burn 0 Review loops");
        assert_eq!(state.rebase_loops, 2);

        // Host-rebase clean refresh from ReadyToSign resets settled rebase counters and protects Review loops.
        state.mark_ready("bbbb2222".into());
        state.rebase_loops = 3;
        state.begin_rebase_refresh();
        assert_eq!((state.rebase_loops, state.rebase_refresh), (0, true));
    }

    #[test]
    fn dismissed_or_confirmed_advisor_findings_are_not_redispatched_by_autopilot() {
        let state = ThreadAutopilot::default();
        let mut f_dismissed = finding(Severity::Blocker, true, "a.rs:1", "Dismissed blocker");
        f_dismissed.check_id = Some(10); // check #10 was deleted (dismissed)
        let mut f_confirmed = finding(Severity::Blocker, true, "a.rs:2", "Confirmed blocker");
        f_confirmed.check_id = Some(11);
        let checks = vec![check(11, Status::Confirmed, None)];
        let adv = AdvisorRecord {
            rules: Vec::new(), head: "aaaa1111".into(), status: ReviewStatus::Done, verdict: Verdict::Findings,
            findings: vec![f_dismissed, f_confirmed], escalated: 2, ..AdvisorRecord::default()
        };
        assert_eq!(
            decide(&base_inputs(&checks, Some(&adv), &state)),
            Decision::ReadyToSign { head: "aaaa1111".into(), skipped_advisory: 2, base_stale: false },
            "dismissed and confirmed Advisor findings must not trigger AddressAdvisor"
        );
    }
}
