//! UI state: a mirror of what the hub reports, plus purely visual state (panes, drafts, dialogs).
//! The UI thread never touches project files; every change goes to the hub as a `Command`.

use loom_core::hub::{Command, ConfigEdit, HubHandle, ProjectEdit, UiEvent};
use loom_core::model::*;
use loom_engine::Probe;
use rune::TextEdit;
use rune_kit::diff::DiffState;
use rune_kit::shell::PaneState;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub type Inbox = Arc<Mutex<VecDeque<UiEvent>>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Main,
    /// Project Settings: one project's settings (Cmd+;).
    Settings,
    /// Loom Settings: app-wide settings, with or without a project (Cmd+,).
    LoomSettings,
    Review,
    // ----
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum OverviewTab {
    #[default]
    Plan,
    Context,
    Scheduled,
}

impl OverviewTab {
    /// The sheet's tabs, in order.
    pub const ALL: [OverviewTab; 3] = [OverviewTab::Plan, OverviewTab::Context, OverviewTab::Scheduled];

    pub fn surface_key(self) -> &'static str {
        match self {
            OverviewTab::Plan => "overview:plan",
            OverviewTab::Context => "overview:files",
            OverviewTab::Scheduled => "overview:scheduled",
        }
    }
}

/// Which inline drawer (if any) is open inside Overview › Scheduled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ScheduleFormMode {
    #[default]
    Closed,
    Editing,
    Guardrails,
}

/// Ephemeral form state for creating/editing a scheduled job inside Overview › Scheduled.
#[derive(Clone, Debug)]
pub struct ScheduleFormState {
    pub mode: ScheduleFormMode,
    pub editing_id: Option<String>,
    pub name: TextEdit,
    pub prompt: TextEdit,
    pub preset_idx: usize,
    pub worktree: bool,
}

impl Default for ScheduleFormState {
    fn default() -> Self {
        Self {
            mode: ScheduleFormMode::Closed,
            editing_id: None,
            name: TextEdit::new(""),
            prompt: TextEdit::new(""),
            preset_idx: 0,
            worktree: false,
        }
    }
}

impl ScheduleFormState {
    pub fn reset_new(&mut self) {
        self.editing_id = None;
        self.name = TextEdit::new("");
        self.prompt = TextEdit::new("");
        self.preset_idx = 0;
        self.worktree = false;
    }

    pub fn load_job(&mut self, job: &loom_core::schedule::ScheduledJob) {
        self.editing_id = Some(job.id.clone());
        self.name = TextEdit::new(&job.name);
        self.prompt = TextEdit::new(&job.prompt);
        let catalog = loom_core::schedule::SchedulePreset::catalog();
        self.preset_idx = catalog.iter().position(|(_, p)| p == &job.preset).unwrap_or(0);
        self.worktree = matches!(job.scope, loom_core::schedule::ScheduleScope::Worktree { .. });
        self.mode = ScheduleFormMode::Editing;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    General,
    Workflow,
    Environment,
    Manage,
}

impl SettingsTab {
    pub fn surface_key(self) -> &'static str {
        match self {
            SettingsTab::General => "settings:general",
            SettingsTab::Workflow => "settings:workflow",
            SettingsTab::Environment => "settings:environment",
            SettingsTab::Manage => "settings:manage",
        }
    }
}

pub const SETTINGS_TABS: [(SettingsTab, &str); 4] = [
    (SettingsTab::General, "General"),
    (SettingsTab::Workflow, "Workflow"),
    (SettingsTab::Environment, "Environment"),
    (SettingsTab::Manage, "Manage"),
];

/// The tabs of Loom Settings (app-wide).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LoomTab {
    #[default]
    General,
    Agents,
    Advanced,
}

impl LoomTab {
    pub fn surface_key(self) -> &'static str {
        match self {
            LoomTab::General => "loom-settings:general",
            LoomTab::Agents => "loom-settings:agents",
            LoomTab::Advanced => "loom-settings:advanced",
        }
    }
}

pub const LOOM_TABS: [(LoomTab, &str); 3] = [
    (LoomTab::General, "General"),
    (LoomTab::Agents, "Agents"),
    (LoomTab::Advanced, "Advanced"),
];

/// A thread's checkpoints as the hub last listed them.
#[derive(Clone, Debug, Default)]
pub struct CheckpointList {
    pub items: Vec<loom_core::checkpoint::Checkpoint>,
    /// Why this thread has no file snapshots, when it has none.
    pub files_note: Option<String>,
    /// Separate append-only per-turn declared-write ledger (`turn_changes.jsonl`).
    pub turn_changes: Vec<loom_core::checkpoint::TurnChangeRecord>,
}

/// Stable element key for the V2 Anchored Loom Constellation modal sheet.
pub const CONSTELLATION_SHEET: &str = "constellation-sheet";
/// Stable element key for the Idea Constellation toolbar Nexus pill trigger.
pub const CONSTELLATION_TRIGGER: &str = "constellation-trigger";

/// Selection state for 2-signal Crossover Weaving (invalid >2 states unrepresentable).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum WeavePick {
    #[default]
    Empty,
    One(String),
    Two(String, String),
}

impl WeavePick {
    pub fn len(&self) -> usize {
        match self {
            Self::Empty => 0,
            Self::One(_) => 1,
            Self::Two(_, _) => 2,
        }
    }
    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }
    pub fn contains(&self, id: &str) -> bool {
        match self {
            Self::Empty => false,
            Self::One(a) => a == id,
            Self::Two(a, b) => a == id || b == id,
        }
    }
    pub fn position(&self, id: &str) -> Option<usize> {
        match self {
            Self::Empty => None,
            Self::One(a) => (a == id).then_some(0),
            Self::Two(a, b) => if a == id { Some(0) } else if b == id { Some(1) } else { None },
        }
    }
    pub fn toggle(&mut self, id: String) {
        *self = match std::mem::take(self) {
            Self::Empty => Self::One(id),
            Self::One(a) if a == id => Self::Empty,
            Self::One(a) => Self::Two(a, id),
            Self::Two(a, b) if a == id => Self::One(b),
            Self::Two(a, b) if b == id => Self::One(a),
            Self::Two(_, b) => Self::Two(b, id),
        };
    }
    pub fn pair(&self) -> Option<(&str, &str)> {
        match self {
            Self::Two(a, b) => Some((a.as_str(), b.as_str())),
            Self::Empty | Self::One(_) => None,
        }
    }
    pub fn clear(&mut self) -> bool {
        if self.is_empty() {
            false
        } else {
            *self = Self::Empty;
            true
        }
    }
}

/// Surgical in-flight synthesis operation while keeping `ConstellationPhase::Ready` mounted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InFlightOp {
    Weaving([String; 2]),
    Remixing(String),
    Steering(String),
    Refreshing,
}

/// Single-owner state machine for the Loom Constellation sheet (zero boolean soup).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConstellationPhase {
    ColdStart {
        starters: Vec<loom_core::ideas::StarterSpark>,
    },
    Synthesizing {
        signals: Vec<loom_core::ideas::ProjectSignal>,
        mode: loom_core::ideas::SynthMode,
    },
    Ready {
        signals: Vec<loom_core::ideas::ProjectSignal>,
        ideas: Vec<loom_core::ideas::ProactiveIdea>,
        focus_idea_id: String,
        weave_pick: WeavePick,
        prompt_expanded: bool,
        in_flight: Option<InFlightOp>,
    },
    Error {
        signals: Vec<loom_core::ideas::ProjectSignal>,
        message: String,
        retry: loom_core::ideas::SynthMode,
    },
}

/// Pointer hover target inside Constellation (replaces separate hover booleans).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ConstellationHover {
    #[default]
    None,
    Signal(String),
    WeaveBtn,
}

/// Kind of background Constellation synthesis that finished while the sheet was closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConstellationArrivalKind {
    Woven,
    Remixed,
    Steered,
    Refreshed,
}

/// Unseen background synthesis arrival while the Constellation sheet was closed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConstellationArrival {
    pub kind: ConstellationArrivalKind,
    pub idea_id: String,
    pub title: String,
}

/// Per-project Constellation session (zero tokens on reopen when cached).
#[derive(Clone, Debug)]
pub struct ConstellationState {
    pub open: bool,
    pub phase: Option<ConstellationPhase>,
    pub lens_filter: Option<loom_core::ideas::IdeaLens>,
    pub steer_edit: TextEdit,
    pub hover: ConstellationHover,
    pub unseen_arrival: Option<ConstellationArrival>,
}

impl Default for ConstellationState {
    fn default() -> Self {
        Self {
            open: false,
            phase: None,
            lens_filter: None,
            steer_edit: TextEdit::new(""),
            hover: ConstellationHover::None,
            unseen_arrival: None,
        }
    }
}

impl ConstellationState {
    pub fn is_pending(&self) -> bool {
        matches!(
            &self.phase,
            Some(ConstellationPhase::Synthesizing { .. } | ConstellationPhase::Ready { in_flight: Some(_), .. })
        )
    }

    pub fn has_error(&self) -> bool {
        matches!(&self.phase, Some(ConstellationPhase::Error { .. }))
    }

    /// Verb-first status label for an active background synthesis operation.
    pub fn pending_verb(&self) -> Option<&'static str> {
        match &self.phase {
            Some(ConstellationPhase::Ready { in_flight: Some(op), .. }) => Some(match op {
                InFlightOp::Weaving(_) => "Weaving…",
                InFlightOp::Remixing(_) => "Remixing…",
                InFlightOp::Steering(_) => "Steering…",
                InFlightOp::Refreshing => "Refreshing…",
            }),
            Some(ConstellationPhase::Synthesizing { mode, .. }) => Some(match mode {
                loom_core::ideas::SynthMode::WeaveCrossover(_) => "Weaving…",
                loom_core::ideas::SynthMode::RemixIdea(_) => "Remixing…",
                loom_core::ideas::SynthMode::Steered(_) => "Steering…",
                loom_core::ideas::SynthMode::Default => "Weaving…",
            }),
            _ => None,
        }
    }

    pub fn cached_count(&self) -> usize {
        match &self.phase {
            Some(ConstellationPhase::Ready { ideas, .. }) => ideas.len(),
            Some(ConstellationPhase::ColdStart { starters }) => starters.len(),
            _ => 0,
        }
    }

    pub fn visible_ideas(&self) -> Vec<&ProactiveIdea> {
        let Some(ConstellationPhase::Ready { ideas, .. }) = &self.phase else { return Vec::new() };
        match self.lens_filter {
            None => ideas.iter().collect(),
            Some(lens) => {
                let filtered: Vec<&ProactiveIdea> = ideas.iter().filter(|i| i.lens == lens).collect();
                if filtered.is_empty() { ideas.iter().collect() } else { filtered }
            }
        }
    }

    pub fn active_idea(&self) -> Option<&ProactiveIdea> {
        let Some(ConstellationPhase::Ready { focus_idea_id, .. }) = &self.phase else { return None };
        let shown = self.visible_ideas();
        shown.iter().copied().find(|i| i.id == *focus_idea_id).or_else(|| shown.first().copied())
    }
}

/// Ephemeral Coordinator `/btw` read-only side question card, docked above the composer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BtwCard {
    pub busy: bool,
    pub folded: bool,
    pub question: String,
    pub answer: String,
    pub error: Option<String>,
}

/// Parse a leading `/btw <question>` Coordinator side-question command.
/// Returns `Some(Some(question))` when a question follows `/btw`, `Some(None)` for bare `/btw`,
/// and `None` for any other message.
pub fn parse_btw_input(text: &str) -> Option<Option<&str>> {
    let trimmed = text.trim();
    let rest = trimmed.strip_prefix("/btw")?;
    if rest.is_empty() {
        return Some(None);
    }
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let q = rest.trim();
    Some((!q.is_empty()).then_some(q))
}

/// Parse a leading `/better` prompt-improvement command (`Some("")` for bare `/better`,
/// `Some(prompt)` when text follows `/better`, and `None` for any other message).
pub fn parse_better_input(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    let rest = trimmed.strip_prefix("/better")?;
    if rest.is_empty() {
        return Some("");
    }
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some(rest.trim())
}

/// How a completed prompt improvement landed relative to the user's draft.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImproveApply {
    /// Helper is running or failed.
    Pending,
    /// Draft stayed unchanged during the run: improved prompt filled in place (1-click Undo available).
    AppliedInPlace,
    /// User kept typing (or navigated away) during the run: draft preserved, offering Replace / Append.
    NoClobber,
}

/// Expanded disclosures inside a settled Depth Slip.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImproveDisclosure {
    pub findings: bool,
    pub diff: bool,
}

/// Verbatim composer text + paste chips captured for no-clobber comparison and 1-click Undo.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImproveSnapshot {
    pub text: String,
    pub pastes: Vec<crate::compose::PasteChunk>,
}

/// Ephemeral read-only prompt-improvement ("Depth Slip") state per composer target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImproveSlip {
    pub original: String,
    pub draft_at_start: ImproveSnapshot,
    pub undo_snapshot: ImproveSnapshot,
    pub phase: loom_core::improve::ImprovePhase,
    pub apply: ImproveApply,
    pub disclosure: ImproveDisclosure,
}

impl ImproveSlip {
    pub fn is_running(&self) -> bool {
        matches!(self.phase, loom_core::improve::ImprovePhase::Running { .. })
    }
}

/// A revert the hub stopped before anything changed: the thread, the hub's plain explanation,
/// and the files changed outside the thread when that is why (empty for any other reason).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RevertBlock {
    pub tid: String,
    pub text: String,
    pub changed: Vec<String>,
}

/// The diff view's side for a comment's side.
fn diff_side(s: loom_core::comments::Side) -> rune_kit::diff::Side {
    match s {
        loom_core::comments::Side::Old => rune_kit::diff::Side::Old,
        loom_core::comments::Side::New => rune_kit::diff::Side::New,
    }
}

/// A comment's side for the diff view's side.
fn comment_side(s: rune_kit::diff::Side) -> loom_core::comments::Side {
    match s {
        rune_kit::diff::Side::Old => loom_core::comments::Side::Old,
        rune_kit::diff::Side::New => loom_core::comments::Side::New,
    }
}

/// A comment being written on a line (or a range) of the diff under review.
#[derive(Clone, Debug, PartialEq)]
pub struct CommentDraft {
    pub path: String,
    /// `new` or `old`.
    pub side: loom_core::comments::Side,
    pub line: u32,
    pub end_line: u32,
    pub line_text: String,
}

/// A single-line inline nit edit open on a `Side::New` diff line in Review.
#[derive(Clone, Debug)]
pub struct NitEdit {
    pub path: String,
    pub line: u32,
    pub expected: String,
    pub edit: TextEdit,
    pub saving: bool,
}

impl NitEdit {
    pub fn empty() -> Self {
        Self { path: String::new(), line: 0, expected: String::new(), edit: TextEdit::new(""), saving: false }
    }
}

/// The floating "Cite" chip over a text selection in agent prose. Showing it changes nothing
/// else: no focus moves and the selection stays as it is, so copying works as without it.
#[derive(Clone, Debug, PartialEq)]
pub struct CiteChip {
    pub target: Target,
    /// The element key of the message the selection is in.
    pub anchor_key: String,
    pub quote: String,
}

/// The Cite popover, opened from the chip: the quote, under the message it came from
/// (`anchor_key`), with optional commentary being written.
pub struct CiteDraft {
    pub target: Target,
    pub anchor_key: String,
    pub quote: String,
    pub note: TextEdit,
}

/// The New project dialog's fields.
/// State for the compact "Fork into new worktree…" modal dialog.
#[derive(Clone, Debug, Default)]
pub struct ForkDialog {
    pub open: bool,
    pub slug: String,
    pub tid: String,
    pub source_title: String,
    pub prompt: TextEdit,
}

/// State for the "Check out PR into thread…" modal dialog.
#[derive(Clone, Debug, Default)]
pub struct CheckoutPrDialog {
    pub open: bool,
    pub slug: String,
    pub pr_ref: TextEdit,
    pub repo: Option<String>,
    pub prompt: TextEdit,
}

#[derive(Default)]
pub struct NewProject {
    pub open: bool,
    pub name: TextEdit,
    pub goal: TextEdit,
    pub repos: Vec<PathBuf>,
    pub files: Vec<PathBuf>,
    pub explore: bool,
    pub error: String,
}

/// Step 1 state in the zero-project onboarding checklist (`view/conversation.rs`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OnboardingCliStep {
    #[default]
    Default,
    /// Set after clicking "Install pi in Terminal" or "Sign in via Terminal"; cleared on probe update.
    WaitingTerminal,
    /// User chose "Create offline project anyway" so Step 3 opens while Step 1 is deferred.
    DeferredOffline,
}

/// Inline first-run onboarding state (zero-project checklist in `view/conversation.rs`).
#[derive(Clone, Debug, Default)]
pub struct OnboardingState {
    pub cli_step: OnboardingCliStep,
    /// User chose "Skip for now" or "Keep existing & continue" on Step 2 (`loomctl`).
    pub loomctl_skipped: bool,
    /// Cached git branch detection for folders added to `new_project.repos` (`Some(branch)` =
    /// git repo, `None` = plain folder). Populated outside `view/` to respect `check_boundaries`.
    pub repo_git: HashMap<PathBuf, Option<String>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Confirm {
    Delete { slug: String, name: String, worktrees: usize, remove_worktrees: bool },
    /// A delete that removes worktrees stopped at a failed `teardown_cmd`: Delete Anyway sends it
    /// again without the teardown. `failures` are (thread title, error excerpt).
    DeleteBlocked { slug: String, name: String, failures: Vec<(String, String)> },
    DeleteMemoryFile { slug: String, file: String },
    Replace { slug: String, paths: Vec<PathBuf>, names: Vec<String> },
    /// A generated view's button whose author asked for a person to approve it (`confirm:`):
    /// `confirm` is what it says the action does. Nothing runs until the user accepts.
    /// `danger`: the button was drawn as Danger, so the dialog's accept button is too.
    OpenUi { target: crate::view::openui::ActionTarget, action: loom_core::openui::Action, label: String, confirm: String, danger: bool, card: Option<Box<(String, String, String)>> },
    /// Loom Dev › Rebuild & Relaunch while `busy` worker threads are mid-turn.
    DevRelaunch { busy: usize },
    /// Loom Dev › Rebuild & Relaunch could not fast-forward to the remote branch.
    DevSyncBlocked,
    /// Settings › Advanced › Developer: confirm quitting Loom to swap ToT, revert to release, or restore backup.
    TotSwap { kind: crate::totbuild::TotAction },
    /// Another live Loom instance holds `<home>/hub.lock`; blocks interaction until the user quits.
    HubLocked { home: PathBuf, holder_pid: Option<u32> },
    /// Put these project settings back on the Loom defaults (Project Settings > Reset all).
    ResetOverrides { slug: String, fields: Vec<loom_core::model::Overridable> },
    /// End session in the terminal pane while `job` runs in it (scope key `scope`).
    EndTerminal { scope: String, job: String },
    /// Close a split terminal pane while `job` runs in it (scope key `scope`).
    CloseTerminalPane { scope: String, job: String },
    /// Quit Loom while one or more terminal sessions have active commands running:
    /// each pair is `(scope_label, command_label)`.
    QuitTerminal { commands: Vec<(String, String)> },
    /// Stop a verified listening-port process via `procs::stop_verified_pid` off-thread.
    StopPortProcess { pid: i32, start_tvsec: u64, start_tvusec: u64, port: u16, process: String },
}

#[derive(Clone, Debug, PartialEq)]
pub enum LocalUndo {
    ResumeTourGuide,
    /// Restore a Coordinator composer draft (text, images, pastes) replaced by a pre-fill action.
    RestoreCoordinatorDraft(Box<crate::compose::DraftStash>),
    /// Restore a dismissed Ideas card at its prior index (paired with `Command::DismissIdea { undo: true }`).
    RestoreDismissedIdea { slug: String, index: usize, idea: Box<ProactiveIdea> },
    /// Restore a batch of dismissed safeguards via `Command::RestoreCheck`.
    RestoreChecks { slug: String, tid: String, checks: Vec<loom_core::checks::Check> },
    /// Restore revoked cross-project trusted pairs on `slug`.
    RestoreTrustedPairs { slug: String, pairs: Vec<loom_core::model::TrustedQueryPair> },
}

/// Quoted reply target for the Coordinator composer (local message or cross-project Card B follow-up).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoordReplyTarget {
    pub target_slug: Option<String>,
    pub target_name: String,
    pub target_icon: String,
    pub reply_to: Option<String>,
    pub quote: String,
}

/// Real-project UI state stashed when entering the disposable Tour sandbox and restored on exit.
pub struct TourSaved {
    pub draft: crate::compose::DraftStash,
    pub thread_draft: crate::compose::DraftStash,
    pub thread_draft_for: Option<(String, String)>,
    pub terminal_open: bool,
    pub inspector_open: bool,
}

pub struct Toast {
    pub id: u64,
    pub text: String,
    pub due: f64,
    /// Undo: the command that puts back what the toast reports (sent on press, then the toast goes).
    pub undo: Option<Command>,
    /// Local UI undo action (no hub roundtrip required).
    pub local_undo: Option<LocalUndo>,
    /// Optional middle-truncated `file:line` location shown under the toast title.
    pub error_loc: Option<String>,
    /// Optional full error text copied by a "Copy error" recovery button.
    pub copy_error: Option<String>,
}

/// Writes that did not go through, keyed by the control that asked for them
/// (`loom_core::hub::write_key`): each shows one line beside its control until the control is
/// used again, the hub reports it saved, or the user leaves the page it is on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WriteTracker {
    errors: HashMap<String, String>,
}

impl WriteTracker {
    pub fn record_error(&mut self, key: impl Into<String>, message: impl Into<String>) {
        self.errors.insert(key.into(), message.into());
    }
    pub fn clear(&mut self, key: &str) {
        self.errors.remove(key);
    }
    /// Forget every error whose key starts with `prefix` (a page being left).
    pub fn clear_prefix(&mut self, prefix: &str) {
        self.errors.retain(|k, _| !k.starts_with(prefix));
    }
    pub fn clear_all(&mut self) {
        self.errors.clear();
    }
    pub fn error(&self, key: &str) -> Option<&str> {
        self.errors.get(key).map(String::as_str)
    }
    pub fn is_empty(&self) -> bool {
        self.errors.is_empty()
    }
}

/// A named moment on a thread's chip in the activity strip: "finished: ready for review",
/// "Resumed after the limit reset". It is the thread's one truth until `until` (UI clock).
#[derive(Clone, Debug, PartialEq)]
pub struct StripNote {
    pub slug: String,
    pub tid: String,
    pub text: String,
    pub tone: crate::strip::Tone,
    /// A completion: the dither field sweeps to its solid band once.
    pub finished: bool,
    /// `text` is the rest of a sentence that starts with the thread's title ("Fix tests started
    /// fresh on pi"), not a "title: text" statement.
    pub whole: bool,
    pub at: f64,
    pub until: f64,
}

/// Collapsible disclosure sections shown above the Review diff.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReviewSections {
    pub modified_tests_open: bool,
    pub artifacts_open: bool,
}

/// The loaded review of one thread.
#[derive(Default)]
pub struct Review {
    pub tid: String,
    pub empty: bool,
    pub blocker: Option<String>,
    pub merge_cmd: String,
    pub modified_tests: Vec<String>,
    /// Relative paths written or edited by succeeded Write/Edit tool calls across turns.
    pub declared_writes: Vec<String>,
    pub advisor_step: Option<usize>,
    pub sent_findings: std::collections::HashSet<usize>,
    pub verification: loom_core::artifacts::VerificationBundle,
    pub sections: ReviewSections,
    pub expanded_failure: Option<usize>,
}


/// A message drawn at once ([`SENDING_LOCAL`]) and what the composer held when it was sent, so a
/// refusal can put every bit of it back.
#[derive(Clone, Debug)]
pub struct PendingSend {
    pub slug: String,
    /// The thread it went to, or `None` for the coordinator.
    pub tid: Option<String>,
    /// What went to the hub, trimmed as the hub trims it.
    pub text: String,
    pub draft: crate::compose::DraftStash,
    pub notes: Vec<loom_core::comments::ProseNote>,
    /// The order of presses (sends and card answers), so a refusal finds the one it answers.
    pub seq: u64,
    /// When it was sent (`UiState::clock`).
    pub at: f64,
}

/// How long a sent message waits for the hub's copy before it goes back into the composer.
pub const SEND_SETTLE_SECS: f64 = 30.0;

/// Merge was pressed: the button reads "Merging…" and takes no second press until the hub
/// answers (the thread's state, reason included, changes, or a toast says why not).
#[derive(Clone, Debug)]
pub struct MergePress {
    pub slug: String,
    pub tid: String,
    pub state: ThreadState,
    pub at: f64,
}

/// How long a pressed Merge (or an answered card) waits for the hub before it is live again.
pub const MERGE_PRESS_SECS: f64 = 20.0;

/// A permission or question card answered by a press, before the hub records it.
#[derive(Clone, Debug)]
pub struct CardPress {
    /// What the press said ("Allow once", the picked label).
    pub said: String,
    /// A question card (refused by toasts), not a permission card (refused by a write error).
    pub question: bool,
    pub seq: u64,
    pub at: f64,
}

impl CardPress {
    pub fn new(said: impl Into<String>, question: bool, at: f64) -> Self {
        CardPress { said: said.into(), question, seq: 0, at }
    }
}

/// What a refusal toast from the hub refuses (see [`refusal`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The project takes no messages: any pending message.
    Project,
    /// A message to a thread that is gone (the toast names no thread).
    Thread,
    /// A question answer: a pressed question card, or a thread message that answered one.
    Question,
}

/// Pending inline Undo inside the Plan tab: bound to `op_id` and enabled only once the Hub
/// confirms the exact saved `PlanMeta.revision` for that op.
#[derive(Clone, Debug)]
pub struct PlanUndo {
    pub label: String,
    pub slug: String,
    pub prev: String,
    pub op_id: u64,
    pub confirmed_revision: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThreadsLoad { #[default] Loading, Loaded }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlanOps { pub goal_refreshing: bool, pub scanning: bool }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PushBaseState { #[default] Idle, InFlight }

/// Everything the UI knows about one project.
/// Lifecycle of the inline "New project principle" draft form (Safeguard #18).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PrincipleDraftState {
    #[default]
    Closed,
    Editing,
    Saving,
    Failed(String),
}

impl PrincipleDraftState {
    pub fn is_open(&self) -> bool { !matches!(self, Self::Closed) }
    pub fn is_saving(&self) -> bool { matches!(self, Self::Saving) }
    pub fn error(&self) -> Option<&str> {
        if let Self::Failed(msg) = self { Some(msg.as_str()) } else { None }
    }
}

/// Transient UI state for Project Settings › General › Lasting principles.
#[derive(Default)]
pub struct PrinciplesUi {
    pub draft: PrincipleDraftState,
    pub digest_open: bool,
    pub draft_title: TextEdit,
    pub draft_file: TextEdit,
    pub draft_body: TextEdit,
}

#[derive(Default)]
pub struct ProjectView {
    pub conv: Vec<ConvEntry>,
    pub busy: bool,
    /// Model/provider/effort of the Coordinator turn currently in flight (when `p.coord.is_some()`).
    pub coord_running: Option<AgentChoice>,
    /// Live working status during silent read hops (e.g. "Checking @t-0232, PR #240…").
    pub coord_status: Option<String>,
    pub stream: String,
    /// How much of `stream` shows so far (see [`crate::prose::Pace`]).
    pub stream_pace: crate::prose::Pace,
    pub stuck: Option<String>,
    /// Ephemeral read-only `/btw` side question card docked above the Coordinator composer.
    pub btw: Option<BtwCard>,
    /// Locally cached manual Loom Constellation state (0 tokens on reopen).
    pub constellation: ConstellationState,
    /// Ephemeral read-only prompt-improvement ("Depth Slip") per composer target.
    pub improves: HashMap<Target, ImproveSlip>,
    pub threads: Vec<ThreadMeta>,
    /// The hub has sent this project's thread list at least once.
    pub threads_load: ThreadsLoad,
    pub transcripts: HashMap<String, Vec<TranscriptItem>>,
    pub streams: HashMap<String, String>,
    pub stream_paces: HashMap<String, crate::prose::Pace>,
    pub library: Vec<LibItem>,
    pub memory_index: String,
    pub memory_files: Vec<(String, String)>,
    pub memory_history: usize,
    pub memory_lint: Vec<loom_core::memory::MemoryLintFinding>,
    pub instructions: String,
    /// The coordinator's plan: its text, when it changed, and its parse (made once per change).
    pub plan: String,
    pub plan_meta: loom_core::plan::PlanMeta,
    pub plan_doc: loom_core::plan::PlanDocument,
    /// What each thread got done, in the plan's words (`PlanDocument::outcomes`).
    pub plan_outcomes: std::collections::BTreeMap<String, String>,
    /// Inline Goal proposal returned by `RefreshPlanGoal` before replacing `## Goal`.
    pub plan_goal_proposal: Option<String>,
    /// In-flight async plan actions (`RefreshPlanGoal`, `ScanLooseThreads`).
    pub plan_ops: PlanOps,
    pub usage: Vec<UsageRow>,
    /// Live Settings > Workflow > Routing Inspector state (`routing/stats.json` + `routing/rules.md`).
    pub routing: loom_core::routing::RoutingInspectorView,
    /// Active tooling notes in `projects/<slug>/friction.jsonl`.
    pub friction: Vec<FrictionEntry>,
    /// Lasting Principles shelf (`projects/<slug>/principles.json`) + bounded static-prefix digest.
    pub principles: Vec<loom_core::principles::PrincipleView>,
    pub principles_digest_bytes: usize,
    pub principles_digest_preview: String,
    /// Active post-failure / stall diagnostics keyed by thread id.
    pub diagnostics: std::collections::BTreeMap<String, loom_core::diagnostics::ThreadDiagnostic>,
    /// Something needs attention and the Overview was closed when it happened (the dot).
    pub attention: bool,
    /// Threads with a turn in flight and what each is doing (from the hub, for the strip).
    pub activity: Vec<loom_core::activity::ThreadActivity>,
    /// Threads currently reported as stalled by the hub watchdog (`tid -> Stall`).
    pub stalls: HashMap<String, loom_core::stall::Stall>,
    /// The coordinator's last outcome as a sentence, and the UI clock it stays up until.
    pub outcome: Option<(String, f64)>,
    /// Messages queued behind the coordinator's current turn.
    pub held: Vec<HeldMessage>,
    /// Checkpoints per thread.
    pub checkpoints: HashMap<String, CheckpointList>,
    /// Diff comments per thread.
    pub comments: HashMap<String, Vec<loom_core::comments::DiffComment>>,
    /// The last revert that was stopped, shown until the next try.
    pub revert_blocked: Option<RevertBlock>,
    /// The last Open PR press per thread: a step in flight, or how it ended (until the next press).
    pub pr_progress: HashMap<String, loom_core::pr::PrProgress>,
    /// Local base branches that are currently ahead of `origin/<base>` (for the `Push <base>` cue).
    pub base_ahead: Vec<loom_core::git::BaseAhead>,
    /// Computed Coordinator Land Queue & file-overlap map (empty when `< 2` PRs are ready).
    pub land_queue: loom_core::land_queue::LandQueuePlan,
    /// Whether a `Command::PushBase` is currently in flight for this project.
    pub push_base: PushBaseState,
    /// Last push rejection or failure for a repository's base branch `(repo_name, message)`.
    pub push_base_error: Option<(String, String)>,
    /// Repository currently showing the inline confirmation panel for `Move <base> to origin…`.
    pub move_base_confirm: Option<String>,
    /// Persisted gated remote operations (`remote_ops.json`, D1) for this project.
    pub remote_ops: Vec<loom_core::remote::RemoteOpRecord>,
    /// Persisted cross-project Coordinator queries (`project_queries.json`) for this project.
    pub project_queries: Vec<loom_core::model::ProjectQueryRecord>,
    // ----
    /// Each thread's merge checks, by thread id.
    pub checks: HashMap<String, Vec<loom_core::checks::Check>>,
    /// Each thread's latest pre-land Advisor review, by thread id.
    pub advisors: HashMap<String, loom_core::advisor::AdvisorRecord>,
    /// The conversation entries the sidebar row reads, as the hub last sent them with the project
    /// list. They stand in for `conv` until the conversation is loaded (a project the user has
    /// not opened since launch); an entry of `conv` with the same number replaces its flag.
    pub flags: loom_core::model::ConvFlags,
    /// Each thread's latest opt-in prompt snapshot, by thread id.
    pub prompt_snapshots: HashMap<String, loom_core::coordinator::prompt::PromptSnapshot>,
    /// Per-project recurring schedules, guardrails, monthly spend, and recent digest entries.
    pub schedules: loom_core::schedule::ProjectSchedules,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlanDemoTab { #[default] LooseThreads, Todo }

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WhatsNewState {
    pub open: bool, pub slide: usize, pub term_demo: u8, pub plan_demo: PlanDemoTab,
    pub triage_done: Option<&'static str>, pub autopilot_stage: u8, pub safeguard_done: bool,
}

/// Cached horizontal-overflow fade state for Review's `DiffView`.
///
/// Seeds frame-0 trailing fade opacity only when `(diff_rev, files_ptr, wrap, width)` changes so
/// subsequent view rebuilds (hover, comment typing, ticks) never overwrite the scroll-offset fade
/// reported by `DiffView::on_scroll_offset` and never re-scan diff lines on every frame.
pub struct DiffFadeState {
    pub right: rune::Live<f32>,
    seed_key: std::cell::Cell<(u64, usize, bool, u32)>,
    overflows: std::cell::Cell<bool>,
}

impl DiffFadeState {
    pub fn new() -> Self {
        Self { right: rune::Live::new(0.0), seed_key: std::cell::Cell::new((u64::MAX, 0, false, 0)), overflows: std::cell::Cell::new(false) }
    }

    pub fn sync_seed(&self, key: (u64, usize, bool, u32), compute_overflow: impl FnOnce() -> bool) -> bool {
        if self.seed_key.get() != key {
            let over = !key.2 && compute_overflow();
            self.seed_key.set(key);
            self.overflows.set(over);
            self.right.set(if over { 1.0 } else { 0.0 });
        }
        self.overflows.get()
    }
}

impl Default for DiffFadeState {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FilterVisibility { #[default] Auto, Summoned }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RailHoverTarget {
    Project(String),
    Action(&'static str),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SidebarUi {
    pub show_archived: bool,
    pub hover: bool,
    pub filter_mode: FilterVisibility,
    pub rail_hover: Option<RailHoverTarget>,
    pub rail_hover_warm_until: f64,
}

#[derive(Clone, Debug)]
pub struct CustomizeProjectModal {
    pub slug: String,
    pub name: TextEdit,
    pub symbol: &'static str,
    pub color: &'static str,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EditorDirty { pub memory: bool, pub routing_rules: bool }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrollFollow { pub conv: bool, pub thread: bool }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MotionFlags { pub field_moving: bool, pub force_reduced: bool }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowFlags { pub focused: bool, pub quit_confirmed: bool }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HarnessFlags { pub fixture: bool, pub suppress_auto_whats_new: bool }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CreatePhase { #[default] Idle, Creating }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StartupFlags { pub probed: bool, pub welcomed: bool, pub create_phase: CreatePhase }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Disclosure { #[default] Closed, Open }
impl Disclosure {
    pub fn is_open(self) -> bool { self == Self::Open }
    pub fn toggle(&mut self) { *self = if self.is_open() { Self::Closed } else { Self::Open }; }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UiDisclosures { pub loom_timing: bool, pub revert_details: bool, pub autopilot_settings: Disclosure, pub thread_details_checks: Disclosure, pub thread_details_steps: Disclosure }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReviewLoad { #[default] Idle, Loading }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlanGoalMode { #[default] Viewing, Editing }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TourGuideVis { #[default] Shown, Dismissed }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StrandPalette { #[default] Indigo, Veridian }

impl StrandPalette {
    pub fn from_veridian(on: bool) -> Self { if on { Self::Veridian } else { Self::Indigo } }
    pub fn is_veridian(self) -> bool { self == Self::Veridian }
}

pub struct UiState {
    pub hub: Option<HubHandle>,
    /// Loom Dev's Rebuild & Relaunch; `None` in the installed Loom, tests and scenes.
    pub dev: Option<crate::devbuild::Dev>,
    pub inbox: Inbox,
    pub waker: Arc<Mutex<Option<rune::Waker>>>,

    pub projects: Vec<Project>,
    pub archived: Vec<Project>,
    pub probes: Vec<Probe>,
    /// Startup probe/welcome/create-project lifecycle flags.
    pub startup: StartupFlags,
    pub current: Option<String>,
    pub views: HashMap<String, ProjectView>,

    pub sidebar: PaneState,
    pub inspector: PaneState,
    /// When the rail shows by itself (R6.23).
    pub rail: crate::rail::RailMemory,
    /// Counts each time a project comes into view, so the empty-project rule runs once per entry.
    pub entry_seq: u64,
    pub screen: Screen,
    pub tab: OverviewTab,
    /// The Overview sheet (all threads, Files, Scheduled) is open, on `tab`.
    pub overview_open: bool,
    /// The post-update What's New modal sheet.
    pub whats_new: WhatsNewState,
    /// The Files tab: what each thread made, by project (from a scan off the UI thread).
    pub files: crate::view::files::Files,
    /// Inline editor / guardrails disclosure state for Overview › Scheduled.
    pub schedule_form: ScheduleFormState,
    pub settings_tab: SettingsTab,
    pub loom_tab: LoomTab,
    /// Disclosure toggles (Loom Settings > Advanced timing controls, Revert details).
    pub disclosures: UiDisclosures,
    /// Where Loom Settings goes back to.
    pub loom_back: Screen,
    /// The app-wide settings (`config.json`), once the hub has reported them.
    pub app_settings: Option<loom_core::hub::AppSettings>,
    /// The thread shown in the centre under the coordinator, when one is open.
    pub open_thread: Option<String>,
    /// The thread whose Checkpoints sheet is open over it (from its ⋯ menu). It shows only
    /// while that thread is open on the main screen ([`UiState::checkpoints_open`]).
    pub checkpoints: Option<String>,
    /// The thread whose read-only Prompt Snapshot sheet is open over it (from Context popover).
    pub prompt_snapshot_sheet: Option<String>,
    pub sidebar_ui: SidebarUi,
    pub sidebar_mode: loom_core::model::SidebarMode,
    pub collapsed_sidebar: PaneState,
    pub customize_project: Option<CustomizeProjectModal>,
    /// Projects pinned to the top of the sidebar, by slug, in the order they were pinned
    /// (`UiPrefs::pinned`).
    pub pinned: Vec<String>,
    /// How the sidebar orders its projects (`UiPrefs::project_sort`).
    pub project_sort: ProjectSort,
    /// The sidebar's project filter (never saved: a launch starts unfiltered).
    pub project_filter: TextEdit,
    /// Per project, when anything last happened in it, as the hub said at launch
    /// (`UiEvent::Projects::activity`). Live changes arrive as threads and entries.
    pub activity: HashMap<String, i64>,
    /// The order the project list was last drawn in, and under which sort.
    pub sidebar_order: std::cell::RefCell<(ProjectSort, Vec<String>)>,
    /// A project row's context menu: the project and where the secondary press landed.
    pub project_menu: Option<(String, rune::PointerPress)>,

    pub draft: TextEdit,
    pub thread_draft: TextEdit,
    /// The (project, thread) whose draft `thread_draft` holds. Opening another thread puts it
    /// in `thread_drafts` and takes that thread's back out.
    pub thread_draft_for: Option<(String, String)>,
    /// Each thread composer's unsent draft while another thread is open, by (project, thread).
    /// Their text is also saved in `state.json` (`UiPrefs::drafts`).
    pub thread_drafts: HashMap<(String, String), crate::compose::DraftStash>,
    /// Messages drawn at once, oldest first, until the hub writes or refuses each.
    pub pending_sends: Vec<PendingSend>,
    /// Merge pressed on Review, until the hub answers.
    pub merge_press: Option<MergePress>,
    /// Permission and question cards answered by a press, until the hub settles them: request
    /// id to what the press said ("Allow once").
    pub answering: HashMap<String, CardPress>,
    /// The next [`PendingSend::seq`] / [`CardPress::seq`].
    pub press_seq: u64,
    /// Whether the Review page is waiting for the hub's diff (`review` holds only its thread).
    pub review_load: ReviewLoad,
    pub new_project: NewProject,
    pub fork_dialog: ForkDialog,
    pub checkout_pr_dialog: CheckoutPrDialog,
    pub confirm: Option<Confirm>,
    pub toasts: Vec<Toast>,
    pub toast_seq: u64,
    pub review: Option<Review>,
    /// The diff shown on the Review page (always present so its handlers have a target).
    pub diff: DiffState,
    /// Review diff file ordering (`ExplainFirst` by default).
    pub diff_order: loom_core::review::DiffOrder,
    /// Cached horizontal-overflow trailing fade state for Review diffs (`theme::SCROLL_FADE`).
    pub diff_fade: DiffFadeState,
    /// `LOOM_HOME`, for Open / Reveal of library files. Never read on the UI thread.
    pub home: PathBuf,
    /// The comment being written in the diff, and its text.
    pub comment_draft: Option<CommentDraft>,
    pub comment_edit: TextEdit,
    /// The single-line inline nit edit open in Review, if any.
    pub nit_edit: Option<NitEdit>,
    /// Which pop-up (select, menu) is open, by key.
    pub open_menu: Option<String>,
    /// Which collapsible Advisor receipt cards are expanded (`"<prefix>:<tid>"`).
    pub advisor_open: std::collections::HashSet<String>,
    /// Which tooling note evidence blocks in the Overview popover are expanded.
    pub expanded_friction: std::collections::HashSet<String>,
    /// Transient UI state for Project Settings › General › Lasting principles.
    pub principles_ui: PrinciplesUi,
    /// Per project, how many coordinator replies the user has seen in the conversation (for the
    /// unread dot on a thread's path).
    pub conv_seen: std::collections::HashMap<String, usize>,
    /// Which route-choice card is picking an existing thread.
    pub route_pick: Option<u64>,
    /// Pending Card B query IDs whose inline "Always allow" checkbox is checked (default unchecked).
    pub project_query_trust: std::collections::HashSet<String>,
    /// Expanded 24 pt cross-project query receipt IDs.
    pub project_query_open: std::collections::HashSet<String>,
    /// Active Coordinator composer reply target (quoted context + optional remote project target).
    pub coord_reply: Option<CoordReplyTarget>,

    // Settings drafts: edited locally, committed on blur, Enter (Cmd+Enter in multi-line
    // fields) and when the page is left; Escape restores the last saved value.
    pub instr_edit: TextEdit,
    pub instr_loaded_for: Option<String>,
    pub name_edit: TextEdit,
    pub goal_edit: TextEdit,
    pub memory_file: Option<String>,
    pub memory_edit: TextEdit,
    pub routing_rules_edit: TextEdit,
    pub dirty: EditorDirty,
    pub env_edit: TextEdit,
    /// Loom Settings > Workflow drafts: instructions and environment variables for every project.
    pub app_instr_edit: TextEdit,
    pub app_env_edit: TextEdit,
    /// Every project's usage totals and their sum (Loom Settings > Usage), once the hub sent them.
    pub usage_all: Option<(Vec<loom_core::usage::ProjectUsage>, loom_core::usage::Totals)>,
    /// Model and activity splits, one per `loom_core::usage::WINDOWS`.
    pub usage_windows: Vec<loom_core::usage::Window>,
    /// Which of those windows Loom Settings shows.
    pub usage_window: usize,
    /// PR review comments the user unticked, so they are not sent to the thread.
    pub pr_comments_skipped: std::collections::HashSet<String>,
    /// The `pre_tool` policy script path being edited (Project Settings > Workflow).
    pub pre_tool_edit: TextEdit,
    pub perm_guardrail_edit: TextEdit,
    /// Each repository's setup command being edited, by repository name.
    pub setup_edits: std::collections::HashMap<String, TextEdit>,
    /// The setting that was just saved (its key) and the clock time its "Saved" mark goes.
    pub settings_saved: Option<(String, f64)>,

    /// The project to reopen at launch (from `state.json`), until the project list arrives.
    pub want_project: Option<String>,
    /// What was last handed to the hub to remember, and when.
    pub saved_prefs: Option<UiPrefs>,
    pub prefs_saved_at: f64,
    /// Fixture / headless test harness flags.
    pub harness: HarnessFlags,
    pub clock: f64,

    /// The activity strip's dither field, advanced by `bridge::poll`.
    pub field: crate::dither::Field,
    /// `field`'s frames as live fields paint them (`dither::live`): published at 30 fps, so they
    /// move without a view build.
    pub field_live: crate::dither::LiveFrame,
    /// The clock of the last `field_live` publish.
    pub field_published_at: f64,
    pub motion: MotionFlags,
    /// Seconds on the dot scope's clock (`scope`), advanced by `bridge::poll` only while a bar on
    /// screen moves. Fixtures keep it where it starts, so their bars are a fixed picture.
    pub scope_clock: f32,
    /// Continuously integrated dot-scope phases per thread and for the Coordinator, preventing
    /// phase jumps across Thinking <-> Working tone changes.
    pub scope_phases: crate::scope::PhaseTracker,
    /// `scope_clock` and `scope_phases` as moving bars paint them: published at 30 fps, so the
    /// bars move without a view build.
    pub scope_live: crate::scope::LiveClock,
    /// The clock (`bridge::poll`'s) of the last `scope_live` publish.
    pub scope_published_at: f64,
    /// Active one-shot 600 ms Landing Convergence Pulse on the mounted `Screen::Main` composer
    /// (Callback 01). Never set under Reduce Motion.
    pub landing_pulse: Option<crate::scope::LandingPulse>,
    /// Thread id whose Rebase/Retry action is currently hovered, gently easing its tangled
    /// conflict Strand toward alignment (Callback 02). Zero motion at rest and under Reduce Motion.
    pub tangle_hover: Option<String>,
    /// Smoothed alignment ease (`0.0..=TANGLE_HOVER_TARGET`) for [`Self::tangle_hover`].
    pub tangle_ease: f32,
    /// Opt-in preference (off by default, persisted in `state.json`): shift only the active 22 pt
    /// composer Working/Thinking Strand dot bed to calibrated editorial Veridian (Callback 07).
    pub strand_palette: StrandPalette,
    /// Named moments shown on thread chips (finished, resumed).
    pub notes: Vec<StripNote>,
    /// macOS Reduce Motion, as the view last saw it (the view has the answer, `poll` needs it).
    pub reduced_motion: std::cell::Cell<bool>,
    /// The launch letter-mark: `Some(start)` while it fades (UI clock), `None` otherwise.
    pub launch: Option<f64>,
    /// The latest curated What's New release key the user has seen or dismissed (`UiPrefs::last_seen_whats_new`).
    pub last_seen_whats_new: Option<String>,
    /// Per project, the plan steps the user last saw (persisted in `state.json`).
    pub plan_seen: std::collections::BTreeMap<String, Vec<String>>,
    /// Per project, the newest conversation entry the user has seen (`UiPrefs::cards_seen`).
    pub cards_seen: std::collections::BTreeMap<String, u64>,
    /// What the user had seen when this visit to the Plan tab began, read once per visit so the
    /// marks stay until they leave it: (project, seen keys, or None for a first look).
    pub plan_baseline: Option<(String, Option<std::collections::HashSet<String>>)>,
    /// Plan sections the user folded or opened against their default, by (project, heading).
    pub plan_toggled: std::collections::HashSet<(String, String)>,
    /// The minute the Plan tab last redrew its age line in.
    pub plan_minute: i64,
    /// Whether the inline Goal editor in the Plan tab is currently open.
    pub plan_goal_mode: PlanGoalMode,
    /// Draft buffer for the inline Goal editor in the Plan tab.
    pub plan_goal_draft: TextEdit,
    /// Single-line quick-add buffer at the bottom of the Plan tab's To-do card.
    pub plan_quick_add: TextEdit,
    /// Monotonic client ID for undoable `Command::Plan` operations.
    pub plan_op_seq: u64,
    /// Pending inline Undo inside the Plan tab (confirmed by Hub `UiEvent::Plan::applied_op`).
    pub plan_undo: Option<PlanUndo>,
    /// The project whose name is materialising in dither, and when that started (UI clock).
    pub materialize: Option<(String, f64)>,
    /// The project whose name materialised: its home keeps the name after the veil clears (any
    /// other home leads with the goal, as the toolbar already names the project).
    pub named_home: Option<String>,
    /// The count last put on the Dock badge.
    pub badge: u32,
    /// What the strip last said (its segments, in order), to tell a change of state from a tick.
    pub strip_said: Vec<String>,
    /// The strip's full text as last drawn, elapsed times included.
    pub strip_shown: String,
    /// Handoff packets shown open in the thread view (`<tid>:<n>`).
    pub packets_open: std::collections::HashSet<String>,
    /// Runs of tool calls shown expanded in the thread view (`<tid>:<n of the run's first call>`).
    pub tool_runs_open: std::collections::HashSet<String>,
    /// Answered permission cards shown open in the thread view (`<tid>:<request id>`); folded,
    /// each is a one-line receipt.
    pub perms_open: std::collections::HashSet<String>,
    /// Replaced suggestions cards shown open in the Coordinator (`<slug>:<n>`); folded to one
    /// line otherwise.
    pub replaced_open: std::collections::HashSet<String>,
    /// Each command's log card in the thread view (`<tid>:<n>`): open or folded by hand, its
    /// filter, and where it is paused.
    pub log_cards: HashMap<String, crate::view::log_card::LogCardState>,
    /// Parsed log streams by card (`<tid>:<n>`), fed only their new lines, so a live card parses
    /// each line once (not on every weave frame).
    pub log_streams: std::cell::RefCell<HashMap<String, crate::view::log_card::Parsed>>,
    /// Options picked on an open question card that needs more than one press (several
    /// questions, or a multi-select one), keyed by request id: (question index, label).
    pub question_picks: HashMap<String, Vec<(usize, String)>>,
    /// Uncommitted option picks on an in-thread decision card, keyed by `decision:{tid}:{n}`.
    pub decision_picks: HashMap<String, Vec<usize>>,
    /// Spawned follow-up thread id -> parent research thread id (for "Back to research" breadcrumb).
    pub decision_parents: HashMap<String, String>,
    /// Optional deny-with-feedback note drafts on open thread permission cards, keyed by request id.
    pub perm_deny_notes: HashMap<String, TextEdit>,
    empty_edit: TextEdit,
    /// The "Needs you" queue's own state (its hold and its floating panel).
    pub queue: crate::view::queue::QueueState,
    /// Local UI surface open counters (`UiPrefs::surface_opens`), persisted in `state.json`.
    pub surface_opens: std::collections::BTreeMap<String, u64>,
    /// Per project, folded `catch_up` Away Summary entry numbers (`UiPrefs::away_folded`).
    pub away_folded: std::collections::BTreeMap<String, Vec<u64>>,
    /// `catch_up` Away Summary cards expanded past the top-5 disclosure cap (`(slug, entry_n)`).
    pub away_expanded: std::collections::HashSet<(String, u64)>,
    /// Phase 2 disposable Tour sandbox simulation state (`is_tour: true`, 0 tokens).
    pub tour: Option<loom_core::tour::TourSim>,
    pub tour_guide: TourGuideVis,
    pub tour_completed: std::collections::BTreeSet<u8>,
    pub tour_saved: Option<TourSaved>,
    // ----
    /// The laid-out widths of the two composers: anchored popups size to the one they open from.
    pub composer_w: f32,
    pub thread_composer_w: f32,
    /// The global command palette (Cmd+K): open flag, its query, scope, search state, and highlighted row.
    pub palette_open: bool,
    pub palette_query: TextEdit,
    pub palette_sel: usize,
    pub palette_scope: PaletteScope,
    pub palette_search: PaletteSearch,
    /// 14-day half-life frecency tiebreak for ⌘K picks (`UiPrefs::palette_frecency`).
    pub frecency: loom_core::search::FrecencyTable,
    pub frecency_persisted: std::collections::BTreeMap<String, loom_core::search::FrecencyEntry>,
    pub frecency_dirty_at: Option<f64>,
    /// Deferred scroll target for a `⌘K` `Messages` jump whose transcript is still loading.
    pub pending_reveal: Option<PendingReveal>,
    /// In-flight `Command::OpenProject` slugs sent by `select_project` so stale `ProjectOpened`
    /// replies from rapid cross-project `⌘]` / `⌥⌘]` switches never bounce `current` or clear `open_thread`.
    pub pending_project_opens: VecDeque<String>,
    /// The slash-skill picker on the composers, and the skill list it shows.
    pub slash: crate::view::slash::SlashState,
    /// The `@` thread picker on the composers.
    pub mention: crate::view::mention::MentionState,
    /// The Review page's new safeguard field.
    pub check_edit: TextEdit,
    /// Safeguard evidence lines expanded on Review, keyed by `(tid, id)`.
    pub expanded_checks: std::collections::HashSet<(String, u64)>,
    /// Long user message bubbles (>10 lines) expanded via Show more, keyed by bubble state key.
    pub expanded_user_bubbles: std::collections::HashSet<String>,
    /// Collapsible project memory diff disclosures expanded in the Coordinator transcript.
    pub expanded_memory_diffs: std::collections::HashSet<String>,
    /// Where desktop notifications go (the system; a recorder in tests).
    pub poster: Arc<dyn crate::notify::Poster>,
    /// What the last "Send test notification" did, said in Settings.
    pub notify_test: Option<crate::notify::TestResult>,
    /// What Settings last heard about the notification permission (None: not read yet).
    pub notify_permission: Option<crate::notify::Permission>,
    /// The system's answer, handed over from whatever thread gave it.
    pub permission_answer: Arc<Mutex<Option<crate::notify::Permission>>>,
    /// When Settings last asked the system (None: ask on the next frame Settings shows).
    pub permission_checked_at: Option<f64>,
    /// A fixture scene's request to scroll an element into view on its first frame.
    pub reveal: Option<&'static str>,
    /// A fixture scene's request to scroll an element's top to the top of its view.
    pub reveal_top: Option<&'static str>,
    /// A fixture scene's request to select text (element key, byte range) on its first frame.
    pub scene_select: Option<(&'static str, std::ops::Range<usize>)>,
    /// Images waiting in the coordinator composer and the thread composer, already staged in
    /// the project's `attachments/` folder; sent as paths under the text.
    pub draft_images: Vec<PathBuf>,
    pub thread_draft_images: Vec<PathBuf>,
    /// Large pasted text blocks held as removable chips above each composer until sent or removed.
    pub draft_pastes: Vec<crate::compose::PasteChunk>,
    pub thread_draft_pastes: Vec<crate::compose::PasteChunk>,
    next_paste_id: u64,
    /// Stashed drafts (Ctrl+S): one for the coordinator composer and one per thread id.
    pub draft_stash: Option<crate::compose::DraftStash>,
    pub thread_draft_stash: HashMap<String, crate::compose::DraftStash>,
    /// Decoded images for tiles and the viewer.
    pub thumbs: crate::images::Thumbs,
    /// The image viewer, when one is open.
    pub viewer: Option<crate::view::viewer::Viewer>,
    /// Writes that failed, shown beside the control that asked for them.
    pub writes: WriteTracker,
    /// The conversation and the open thread's transcript show their latest line. Only whether,
    /// never the offset: Rune reports a change of it, not every frame. False shows "Latest".
    pub follow: ScrollFollow,
    /// Shared readiness UI state for the right rail's Ready to land section (open details
    /// drawer, pagination toggle, and optimistic safeguard ticks not yet confirmed by the hub).
    pub board: crate::view::board::BoardState,
    /// A fixture scene's hub events, each applied once the app clock reaches its time, so a
    /// `--script` or `--at` capture can show a change (a turn ending) as it happens.
    pub scene_events: Vec<(f64, UiEvent)>,
    /// T2.3: citations of agent prose, waiting for the next send of the coordinator composer
    /// and of each thread's composer (by thread id); the Cite chip over a selection; the Cite
    /// popover; the last citation id.
    pub conv_notes: Vec<loom_core::comments::ProseNote>,
    pub thread_notes: HashMap<String, Vec<loom_core::comments::ProseNote>>,
    pub cite_chip: Option<CiteChip>,
    pub cite: Option<CiteDraft>,
    pub note_seq: u64,
    /// The bottom terminal pane: its sessions, screens and focus bookkeeping.
    pub terminal: crate::terminal::Terminal,
    /// Per-scope listening TCP ports monitor and off-thread PID stopper.
    pub ports: crate::ports::PortMonitor,
    /// macOS window focus & quit-confirm flags.
    pub window: WindowFlags,
    /// Clock time of the last focus-triggered `Command::Recheck` (debounced).
    pub focus_recheck_at: f64,
    /// Settings > Advanced > Developer: Local ToT build & swap + release revert state.
    pub tot: crate::totbuild::TotState,
    /// Latest `loomctl` PATH symlink probe shown in Loom Settings > General.
    pub loomctl_status: Option<crate::cli_install::LoomctlStatus>,
    /// Slot filled by off-thread `cli_install::refresh_async`, drained in `bridge::poll`.
    pub loomctl_answer: Arc<Mutex<Option<crate::cli_install::LoomctlStatus>>>,
    /// First-run inline onboarding checklist state.
    pub onboarding: OnboardingState,
    pub genui_cards: crate::genui::GenUiStore,
    pub genui_expanded: Option<crate::genui::ExpandedGenUi>,
    /// Ephemeral `127.0.0.1:0` HTML prototype review server, bound lazily on first HTML open.
    pub html_review: Option<crate::html_review::HtmlReviewServer>,
    /// Optional isolated state slot used by `loom-playground` Tier 1 labs (`None` in `loom`).
    pub lab: Option<Box<dyn std::any::Any>>,
}

impl UiState {
    pub fn blank() -> UiState {
        let waker: Arc<Mutex<Option<rune::Waker>>> = Arc::new(Mutex::new(None));
        UiState {
            hub: None, dev: None, inbox: Arc::new(Mutex::new(VecDeque::new())), waker: waker.clone(), home: PathBuf::new(),
            projects: Vec::new(), archived: Vec::new(), probes: Vec::new(), startup: StartupFlags::default(),
            current: None, views: HashMap::new(), want_project: None, activity: HashMap::new(),
            sidebar: crate::rail::sidebar_pane(), inspector: crate::rail::rail_pane(), rail: crate::rail::RailMemory::default(),
            entry_seq: 0, screen: Screen::Main, tab: OverviewTab::Plan, overview_open: false, whats_new: WhatsNewState::default(),
            files: Default::default(), schedule_form: ScheduleFormState::default(), settings_tab: SettingsTab::General, loom_tab: LoomTab::General,
            disclosures: UiDisclosures::default(), loom_back: Screen::Main, app_settings: None, usage_all: None, usage_windows: Vec::new(), usage_window: 0, pr_comments_skipped: Default::default(),
            open_thread: None, checkpoints: None, prompt_snapshot_sheet: None,
            sidebar_ui: SidebarUi::default(), sidebar_mode: loom_core::model::SidebarMode::Expanded,
            collapsed_sidebar: crate::rail::collapsed_sidebar_pane(), customize_project: None,
            pinned: Vec::new(), project_sort: ProjectSort::default(),
            project_filter: TextEdit::new(""), sidebar_order: Default::default(), project_menu: None,
            draft: TextEdit::new(""), thread_draft: TextEdit::new(""), thread_draft_for: None, thread_drafts: HashMap::new(),
            pending_sends: Vec::new(), merge_press: None, answering: HashMap::new(), press_seq: 0, review_load: ReviewLoad::Idle,
            new_project: NewProject { explore: true, ..NewProject::default() },
            fork_dialog: ForkDialog::default(), checkout_pr_dialog: CheckoutPrDialog::default(), confirm: None,
            toasts: Vec::new(), toast_seq: 0, review: None, diff: { let mut d = DiffState::default(); d.set_wrap(true); d },
            diff_order: loom_core::review::DiffOrder::ExplainFirst, diff_fade: DiffFadeState::new(),
            comment_draft: None, comment_edit: TextEdit::new(""), nit_edit: None, open_menu: None,
            advisor_open: Default::default(), expanded_friction: Default::default(), principles_ui: PrinciplesUi::default(), conv_seen: Default::default(), route_pick: None,
            project_query_trust: Default::default(), project_query_open: Default::default(), coord_reply: None,
            instr_edit: TextEdit::new(""), instr_loaded_for: None, name_edit: TextEdit::new(""), goal_edit: TextEdit::new(""),
            memory_file: None, memory_edit: TextEdit::new(""), routing_rules_edit: TextEdit::new(""), dirty: EditorDirty::default(),
            env_edit: TextEdit::new(""), app_instr_edit: TextEdit::new(""), app_env_edit: TextEdit::new(""),
            pre_tool_edit: TextEdit::new(""), perm_guardrail_edit: TextEdit::new(""), setup_edits: Default::default(), settings_saved: None,
            saved_prefs: None, prefs_saved_at: 0.0, harness: HarnessFlags::default(), clock: 0.0,
            field: crate::dither::Field::default(), field_live: crate::dither::LiveFrame::default(), field_published_at: f64::NEG_INFINITY,
            motion: MotionFlags::default(), scope_clock: 1.2, scope_phases: crate::scope::PhaseTracker::default(),
            scope_live: crate::scope::LiveClock::default(), scope_published_at: f64::NEG_INFINITY,
            landing_pulse: None, tangle_hover: None, tangle_ease: 0.0, strand_palette: StrandPalette::Indigo,
            notes: Vec::new(), reduced_motion: std::cell::Cell::new(false), launch: None, last_seen_whats_new: None,
            plan_seen: Default::default(), cards_seen: Default::default(), plan_baseline: None, plan_toggled: Default::default(),
            plan_minute: 0, plan_goal_mode: PlanGoalMode::Viewing, plan_goal_draft: TextEdit::default(),
            plan_quick_add: TextEdit::default(), plan_op_seq: 0, plan_undo: None, materialize: None, named_home: None,
            badge: 0, strip_said: Vec::new(), strip_shown: String::new(),
            packets_open: Default::default(), replaced_open: Default::default(), tool_runs_open: Default::default(), perms_open: Default::default(),
            log_cards: HashMap::new(), log_streams: Default::default(), question_picks: HashMap::new(), decision_picks: HashMap::new(), decision_parents: HashMap::new(),
            perm_deny_notes: HashMap::new(), empty_edit: TextEdit::new(""), queue: Default::default(),
            surface_opens: Default::default(), away_folded: Default::default(), away_expanded: Default::default(),
            tour: None, tour_guide: TourGuideVis::Shown, tour_completed: Default::default(), tour_saved: None,
            composer_w: 0.0, thread_composer_w: 0.0, palette_open: false, palette_query: TextEdit::new(""),
            palette_sel: 0, palette_scope: PaletteScope::All, palette_search: PaletteSearch::default(),
            frecency: loom_core::search::FrecencyTable::default(), frecency_persisted: Default::default(), frecency_dirty_at: None,
            pending_reveal: None, pending_project_opens: VecDeque::new(), slash: Default::default(), mention: Default::default(),
            check_edit: TextEdit::new(""), expanded_checks: Default::default(),
            expanded_user_bubbles: Default::default(), expanded_memory_diffs: Default::default(),
            poster: Arc::new(crate::notify::System), notify_test: None, notify_permission: None,
            permission_answer: Arc::new(Mutex::new(None)), permission_checked_at: None,
            reveal: None, reveal_top: None, scene_select: None,
            draft_images: Vec::new(), thread_draft_images: Vec::new(), draft_pastes: Vec::new(), thread_draft_pastes: Vec::new(),
            next_paste_id: 0, draft_stash: None, thread_draft_stash: HashMap::new(),
            thumbs: crate::images::Thumbs::new(waker), viewer: None, writes: WriteTracker::default(),
            follow: ScrollFollow { conv: true, thread: true }, board: Default::default(), scene_events: Vec::new(),
            conv_notes: Vec::new(), thread_notes: HashMap::new(), cite_chip: None, cite: None, note_seq: 0,
            terminal: Default::default(), ports: Default::default(), window: WindowFlags { focused: true, quit_confirmed: false },
            focus_recheck_at: f64::NEG_INFINITY, tot: crate::totbuild::TotState::default(),
            loomctl_status: None, loomctl_answer: Arc::new(Mutex::new(None)), onboarding: OnboardingState::default(), genui_cards: crate::genui::GenUiStore::default(), genui_expanded: None, html_review: None, lab: None,
        }
    }

    /// Attach playground-only lab state (`loom-playground`). Unused in `loom`.
    #[inline]
    pub fn set_lab<T: 'static>(&mut self, state: T) {
        self.lab = Some(Box::new(state));
    }

    /// Read playground-only lab state (`loom-playground`).
    #[inline]
    pub fn lab<T: 'static>(&self) -> Option<&T> {
        self.lab.as_deref()?.downcast_ref()
    }

    /// Mutate playground-only lab state (`loom-playground`).
    #[inline]
    pub fn lab_mut<T: 'static>(&mut self) -> Option<&mut T> {
        self.lab.as_deref_mut()?.downcast_mut()
    }

    /// Unix seconds "now": fixed in fixture scenes so captures are reproducible.
    pub fn now(&self) -> i64 {
        if self.harness.fixture { crate::scenes::NOW } else { loom_core::now() }
    }

    /// Hand a command to the hub. A keyed write (`write_key`) clears that control's last error
    /// first, since this is its retry; if the hub cannot take it, the control says so instead of
    /// passing for saved.
    pub fn send(&mut self, cmd: Command) {
        self.dispatch(cmd);
    }

    /// True when the active project is the disposable Tour sandbox (`is_tour: true`).
    pub fn is_tour_active(&self) -> bool {
        self.project().is_some_and(|p| p.is_tour)
    }

    /// True when `slug` belongs to the disposable Tour sandbox (keyed strictly on `is_tour`).
    pub fn is_tour_slug(&self, slug: &str) -> bool {
        self.projects.iter().any(|p| p.slug == slug && p.is_tour)
    }

    /// [`UiState::send`], saying whether the hub took the command (no hub, as in a scene, counts
    /// as taken).
    fn dispatch(&mut self, cmd: Command) -> bool {
        if cmd.project_slug().is_some_and(|slug| self.is_tour_slug(slug)) {
            crate::view::tour::handle_command(self, cmd);
            return true;
        }
        let key = loom_core::hub::write_key(&cmd);
        if let Some(k) = &key {
            self.writes.clear(k);
        }
        if let Command::LoadReview { tid, .. } = &cmd
            && self.screen == Screen::Review {
                self.begin_review(tid);
            }
        let Some(h) = &self.hub else { return true };
        if let Err(e) = h.try_send(cmd) {
            match key {
                Some(k) => self.writes.record_error(k, e),
                None => self.toast(e),
            }
            return false;
        }
        true
    }

    /// Open PR (or Push to PR) pressed: the button goes busy on this frame, before the hub
    /// answers. A press while one is in flight does nothing (the hub ignores it too).
    pub fn press_open_pr(&mut self, slug: &str, tid: &str) {
        let progress = &mut self.views.entry(slug.to_owned()).or_default().pr_progress;
        if progress.get(tid).is_some_and(loom_core::pr::PrProgress::in_flight) {
            return;
        }
        progress.insert(tid.to_owned(), loom_core::pr::PrProgress::Pushing);
        self.send(Command::Pr { slug: slug.to_owned(), op: loom_core::hub::PrOp::Open { tid: tid.to_owned() } });
    }

    /// Sign & push PR pressed (two-step PR landing mode): goes busy on this frame, then asks the
    /// hub to run hard Safeguards gate -> sign commits -> lease push -> open/mark-ready PR.
    pub fn press_sign_and_push_pr(&mut self, slug: &str, tid: &str) {
        let progress = &mut self.views.entry(slug.to_owned()).or_default().pr_progress;
        if progress.get(tid).is_some_and(loom_core::pr::PrProgress::in_flight) {
            return;
        }
        progress.insert(tid.to_owned(), loom_core::pr::PrProgress::Pushing);
        self.send(Command::SignAndPushPr { slug: slug.to_owned(), tid: tid.to_owned() });
    }

    /// A thread's merge checks in project `slug`.
    pub fn checks_in(&self, slug: &str, tid: &str) -> &[loom_core::checks::Check] {
        self.views.get(slug).and_then(|v| v.checks.get(tid)).map_or(&[], Vec::as_slice)
    }

    /// A thread's merge checks in the current project.
    pub fn checks(&self, tid: &str) -> &[loom_core::checks::Check] {
        self.current.as_deref().map_or(&[], |slug| self.checks_in(slug, tid))
    }

    /// A thread's latest pre-land Advisor review in the current project.
    pub fn advisor(&self, tid: &str) -> Option<&loom_core::advisor::AdvisorRecord> {
        self.view()?.advisors.get(tid)
    }

    /// The last Open PR press of a thread in project `slug`.
    pub fn pr_progress_in(&self, slug: &str, tid: &str) -> Option<&loom_core::pr::PrProgress> {
        self.views.get(slug)?.pr_progress.get(tid)
    }

    /// The last Open PR press of a thread in the current project.
    pub fn pr_progress(&self, tid: &str) -> Option<&loom_core::pr::PrProgress> {
        self.current.as_deref().and_then(|slug| self.pr_progress_in(slug, tid))
    }

    /// Whether the coordinator wrote since the user last looked at its conversation (the unread
    /// dot on a thread's path and on the queue's Coordinator row).
    pub fn coordinator_unread(&self) -> bool {
        let Some(slug) = self.current.as_ref() else { return false };
        let replies = self.views.get(slug).map_or(0, |v| v.conv.iter().filter(|e| matches!(e.body, ConvBody::Coordinator { .. })).count());
        self.conv_seen.get(slug).is_some_and(|&seen| replies > seen)
    }

    /// The thread whose Checkpoints sheet is on screen: one is open, and it is the thread open on
    /// the main screen. A sheet left for another thread, or under Review, shows nothing.
    pub fn checkpoints_open(&self) -> Option<&str> {
        self.checkpoints.as_deref().filter(|tid| self.screen == Screen::Main && self.open_thread.as_deref() == Some(*tid))
    }

    pub fn prompt_snapshot_open(&self) -> Option<&str> {
        self.prompt_snapshot_sheet.as_deref().filter(|tid| self.screen == Screen::Main && self.open_thread.as_deref() == Some(*tid))
    }

    pub fn project(&self) -> Option<&Project> {
        let slug = self.current.as_deref()?;
        self.projects.iter().find(|p| p.slug == slug)
    }

    /// The Loom defaults a project inherits (Loom Settings), as the hub last reported them.
    pub fn project_defaults(&self) -> loom_core::model::Settings {
        self.app_settings.as_ref().map(|a| a.defaults()).unwrap_or_default()
    }

    /// A project's settings with the Loom defaults filled in: what Loom acts on.
    pub fn effective(&self, p: &Project) -> loom_core::model::Settings {
        p.effective(&self.project_defaults())
    }

    pub fn view(&self) -> Option<&ProjectView> {
        self.views.get(self.current.as_deref()?)
    }

    pub fn view_mut(&mut self) -> Option<&mut ProjectView> {
        let slug = self.current.clone()?;
        self.views.get_mut(&slug)
    }

    pub fn thread_in(&self, slug: &str, tid: &str) -> Option<&ThreadMeta> {
        self.views.get(slug)?.threads.iter().find(|t| t.id == tid)
    }

    pub fn thread(&self, tid: &str) -> Option<&ThreadMeta> {
        self.current.as_deref().and_then(|slug| self.thread_in(slug, tid))
    }

    /// The pi CLI's probe.
    pub fn pi(&self) -> Option<&Probe> {
        self.probe("pi")
    }

    /// A provider's CLI probe (`"pi"`).
    pub fn probe(&self, provider: &str) -> Option<&Probe> {
        self.probes.iter().find(|p| p.provider == provider)
    }

    /// Every model `provider` lists from its probe.
    pub fn listed_models(&self, provider: &str) -> Vec<String> {
        self.probe(provider).map(|p| p.models.clone()).unwrap_or_default()
    }

    /// The models a model picker offers for `provider`: its probe less the models hidden in Loom
    /// Settings > Agents > Models. Each model in `keep` stays, and a picker never goes empty.
    pub fn picker_models_for(&self, provider: &str, keep: &[&str]) -> Vec<String> {
        let all = self.listed_models(provider);
        match &self.app_settings {
            Some(a) => a.cfg.visible_models(&all, keep),
            None => all,
        }
    }

    /// A problem with a CLI the current project depends on, once probing has finished.
    pub fn cli_problem(&self) -> Option<String> {
        if !self.startup.probed {
            return None;
        }
        let (coord, threads) = match self.project() {
            Some(p) => {
                let e = self.effective(p);
                (e.coordinator.provider, e.threads.provider)
            }
            None => {
                let d = self.project_defaults();
                (d.coordinator.provider, d.threads.provider)
            }
        };
        let mut want = vec![coord];
        if threads != want[0] {
            want.push(threads);
        }
        for id in want {
            match self.probe(&id) {
                Some(p) if p.usable() => {}
                Some(p) => return Some(format!("{id}: {}", if p.problems.is_empty() { "not found".to_owned() } else { p.problems.join("; ") })),
                None => return Some(format!("{id}: not found")),
            }
        }
        None
    }

    /// The empty-project rule for the project in view, once its thread list is known (R6.23).
    pub fn fit_rail(&mut self) {
        let Some(v) = self.current.as_deref().and_then(|c| self.views.get(c)) else { return };
        if v.threads_load != ThreadsLoad::Loaded {
            return;
        }
        let has = !v.threads.is_empty();
        self.rail.entered(&mut self.inspector, self.entry_seq, has);
    }

    /// Increment the local UI surface open counter (persisted in `state.json`).
    pub fn record_surface_open(&mut self, surface: &str) {
        *self.surface_opens.entry(surface.to_owned()).or_insert(0) += 1;
    }

    /// Opens the Overview sheet on `tab`.
    pub fn open_overview(&mut self, tab: OverviewTab) {
        self.tab = tab;
        self.overview_open = true;
        if self.is_tour_active() { loom_core::tour::mark_completed(&mut self.tour_completed, 5); }
        self.record_surface_open(tab.surface_key());
    }

    /// Switches the Overview sheet tab and records the open.
    pub fn set_overview_tab(&mut self, tab: OverviewTab) {
        if self.tab != tab {
            self.tab = tab;
            self.record_surface_open(tab.surface_key());
        }
    }

    pub fn toggle_rail(&mut self) {
        self.rail.toggled(&mut self.inspector);
    }

    /// Whether the "Needs you" queue is on screen: docked in the rail, or floating when the
    /// window is too narrow to dock it.
    pub fn queue_visible(&self) -> bool {
        if self.queue.narrow.get() { self.queue.overlay } else { self.inspector.is_open() }
    }

    /// The queue's toggle (the toolbar button, the badge, Cmd+Option+I): the rail when the queue
    /// is docked, the floating panel when the window is too narrow to dock it. Opening it
    /// answers the attention dot.
    pub fn toggle_queue(&mut self) {
        if self.queue.narrow.get() {
            self.queue.overlay = !self.queue.overlay;
        } else {
            self.toggle_rail();
        }
        if let Some(v) = self.view_mut() {
            v.attention = false;
        }
    }

    pub fn is_away_folded(&self, slug: &str, n: u64) -> bool { self.away_folded.get(slug).is_some_and(|l| l.contains(&n)) }

    pub fn set_away_folded(&mut self, slug: &str, n: u64, folded: bool) {
        if folded { let l = self.away_folded.entry(slug.to_owned()).or_default(); if !l.contains(&n) { l.push(n); } }
        else if let Some(l) = self.away_folded.get_mut(slug) { l.retain(|&x| x != n); if l.is_empty() { self.away_folded.remove(slug); } }
    }

    pub fn open_whats_new(&mut self) { self.open_menu = None; self.project_menu = None; self.whats_new = WhatsNewState { open: true, ..WhatsNewState::default() }; }

    pub fn close_whats_new(&mut self) { self.whats_new.open = false; self.last_seen_whats_new = Some(crate::view::whats_new::CURRENT_RELEASE.key.to_owned()); }

    pub fn set_veridian_strand(&mut self, on: bool) {
        self.strand_palette = StrandPalette::from_veridian(on);
        self.prefs_saved_at = f64::NEG_INFINITY;
    }

    pub fn set_tangle_hover(&mut self, tid: &str, inside: bool) {
        if inside {
            self.tangle_hover = Some(tid.to_owned());
        } else if self.tangle_hover.as_deref() == Some(tid) {
            self.tangle_hover = None;
        }
    }

    /// The layout and project worth remembering for the next launch.
    pub fn prefs(&self) -> UiPrefs {
        let last_project = self.current.clone().filter(|s| !self.is_tour_slug(s));
        let terminal_open = if self.is_tour_active() { self.tour_saved.as_ref().is_some_and(|st| st.terminal_open) } else { self.terminal.open };
        let inspector_open = if self.is_tour_active() { self.tour_saved.as_ref().map_or_else(|| self.rail.saved_open(&self.inspector), |st| st.inspector_open) } else { self.rail.saved_open(&self.inspector) };
        let sidebar_mode = self.effective_sidebar_mode();
        UiPrefs { last_project, sidebar_width: self.sidebar.width(), sidebar_open: sidebar_mode != loom_core::model::SidebarMode::Hidden, sidebar_mode: Some(sidebar_mode), inspector_width: self.inspector.width(), inspector_open, welcomed: self.startup.welcomed, plan_seen: self.plan_seen.clone(), cards_seen: self.cards_seen.clone(), pinned: self.pinned.clone(), project_sort: self.project_sort, terminal_height: if self.terminal.height == crate::theme::TERM_HEIGHT { 0.0 } else { self.terminal.height }, terminal_open, terminal_option_as_alt: self.terminal.option_as_alt, drafts: self.drafts(), surface_opens: self.surface_opens.clone(), away_folded: self.away_folded.clone(), last_seen_whats_new: self.last_seen_whats_new.clone(), onboarding_phase2_dismissed: self.tour_guide == TourGuideVis::Dismissed, onboarding_phase2_completed: self.tour_completed.clone(), palette_frecency: self.frecency_persisted.clone(), veridian_strand: self.strand_palette.is_veridian() }
    }

    /// The unsent text of every composer, as `state.json` keeps it (text only, never blank).
    pub fn drafts(&self) -> loom_core::model::Drafts {
        let mut d = loom_core::model::Drafts::default();
        let coord = if self.is_tour_active() { self.tour_saved.as_ref().map(|st| st.draft.text.clone()).unwrap_or_default() } else { crate::view::mention::wire(&self.draft) };
        if !coord.trim().is_empty() { d.coordinator = coord; }
        let open = if self.is_tour_active() { self.tour_saved.as_ref().and_then(|st| st.thread_draft_for.as_ref().map(|k| (k, st.thread_draft.text.clone()))) } else { self.thread_draft_for.as_ref().map(|key| (key, crate::view::mention::wire(&self.thread_draft))) };
        for ((slug, tid), text) in self.thread_drafts.iter().map(|(k, st)| (k, st.text.clone())).chain(open) {
            if !text.trim().is_empty() && !self.is_tour_slug(slug) {
                d.threads.entry(slug.clone()).or_default().insert(tid.clone(), text);
            }
        }
        d
    }

    pub fn is_pinned(&self, slug: &str) -> bool {
        self.pinned.iter().any(|p| p == slug)
    }

    /// Pin a project to the top of the sidebar, or unpin it: the same control undoes it.
    pub fn toggle_pin(&mut self, slug: &str) {
        match self.pinned.iter().position(|p| p == slug) {
            Some(i) => {
                self.pinned.remove(i);
            }
            None => self.pinned.push(slug.to_owned()),
        }
    }

    /// Effective sidebar mode, accounting for `SplitView` grip drags collapsing the active pane
    /// below half its minimum width (`!pane.is_open()`) into 0 pt Hidden mode.
    pub fn effective_sidebar_mode(&self) -> loom_core::model::SidebarMode {
        use loom_core::model::SidebarMode;
        match self.sidebar_mode {
            SidebarMode::Expanded if !self.sidebar.is_open() => SidebarMode::Hidden,
            SidebarMode::Collapsed if !self.collapsed_sidebar.is_open() => SidebarMode::Hidden,
            SidebarMode::Expanded => SidebarMode::Expanded,
            SidebarMode::Collapsed => SidebarMode::Collapsed,
            SidebarMode::Hidden => SidebarMode::Hidden,
        }
    }

    /// Commit a completed drag-to-close gesture into `sidebar_mode = Hidden` once the pointer
    /// releases the resize grip. Returns `true` if `sidebar_mode` changed.
    pub fn sync_sidebar_drag_collapse(&mut self) -> bool {
        use loom_core::model::SidebarMode;
        let collapsed_by_drag = match self.sidebar_mode {
            SidebarMode::Expanded => !self.sidebar.is_open() && !self.sidebar.is_resizing(),
            SidebarMode::Collapsed => !self.collapsed_sidebar.is_open() && !self.collapsed_sidebar.is_resizing(),
            SidebarMode::Hidden => false,
        };
        if collapsed_by_drag {
            self.set_sidebar_mode(SidebarMode::Hidden);
            true
        } else {
            false
        }
    }

    /// Set the sidebar mode (Expanded, Collapsed 56 pt rail, or Hidden 0 pt).
    pub fn set_sidebar_mode(&mut self, mode: loom_core::model::SidebarMode) {
        self.sidebar_mode = mode;
        self.sidebar.set_open(mode != loom_core::model::SidebarMode::Hidden);
        self.collapsed_sidebar.set_open(mode == loom_core::model::SidebarMode::Collapsed);
        if mode != loom_core::model::SidebarMode::Collapsed {
            self.sidebar_ui.rail_hover = None;
        }
    }

    /// Default sidebar toggle (toolbar button and Cmd+Shift+B): Expanded <-> 56 pt Icon-Only Rail
    /// (and restores Expanded if previously Hidden completely or dragged closed).
    pub fn toggle_sidebar(&mut self) {
        use loom_core::model::SidebarMode;
        let next = match self.effective_sidebar_mode() {
            SidebarMode::Expanded => SidebarMode::Collapsed,
            SidebarMode::Collapsed | SidebarMode::Hidden => SidebarMode::Expanded,
        };
        self.set_sidebar_mode(next);
    }

    /// Optional full-hide toggle (View > Hide Sidebar Completely, Option+Cmd+Shift+B).
    pub fn hide_sidebar_completely(&mut self) {
        use loom_core::model::SidebarMode;
        let next = match self.effective_sidebar_mode() {
            SidebarMode::Hidden => SidebarMode::Expanded,
            SidebarMode::Expanded | SidebarMode::Collapsed => SidebarMode::Hidden,
        };
        self.set_sidebar_mode(next);
    }

    /// Mutable handle to the Customize Project modal's name field (fallback to scratch edit).
    pub fn customize_name_mut(&mut self) -> &mut TextEdit {
        match self.customize_project.as_mut() {
            Some(m) => &mut m.name,
            None => &mut self.empty_edit,
        }
    }

    /// Open the Claude Duet-style Customize Project modal for `slug`.
    pub fn open_customize_project(&mut self, slug: &str, tx: &mut rune::Tx) {
        let Some(p) = self.projects.iter().find(|p| p.slug == slug) else { return };
        let resolved = loom_core::icons::resolve(&p.icon);
        self.customize_project = Some(CustomizeProjectModal {
            slug: p.slug.clone(),
            name: TextEdit::new(&p.name),
            symbol: resolved.symbol.id,
            color: resolved.color.id,
        });
        tx.focus_when_shown("customize-name", false);
    }

    /// Show the sidebar's filter field and put the caret in it (Option-Cmd-F).
    pub fn focus_project_filter(&mut self, tx: &mut rune::Tx) {
        if self.sidebar_mode != loom_core::model::SidebarMode::Expanded {
            self.set_sidebar_mode(loom_core::model::SidebarMode::Expanded);
        }
        self.sidebar_ui.filter_mode = FilterVisibility::Summoned;
        self.open_menu = None;
        tx.focus_when_shown("sidebar-filter", true);
    }

    /// Empty the filter. A field that was only asked for goes away again.
    pub fn clear_project_filter(&mut self) {
        self.project_filter = TextEdit::new("");
        self.sidebar_ui.filter_mode = FilterVisibility::Auto;
    }

    pub fn toast(&mut self, text: impl Into<String>) {
        self.toast_seq += 1;
        self.toasts.push(Toast { id: self.toast_seq, text: text.into(), due: self.clock + 5.0, undo: None, local_undo: None, error_loc: None, copy_error: None });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    /// A failure toast with an optional middle-truncated `file:line` and a "Copy error" button.
    pub fn toast_copy_error(&mut self, text: impl Into<String>, error_loc: Option<String>, full_error: impl Into<String>, secs: f64) {
        self.toast(text);
        if let Some(t) = self.toasts.last_mut() {
            t.due = self.clock + secs;
            t.error_loc = error_loc;
            t.copy_error = Some(full_error.into());
        }
    }

    /// A toast with Undo, kept 10 s: pressing Undo sends `undo`.
    pub fn toast_undo(&mut self, text: impl Into<String>, undo: Command) {
        self.toast(text);
        if let Some(t) = self.toasts.last_mut() {
            t.due = self.clock + 10.0;
            t.undo = Some(undo);
        }
    }

    /// A toast with a local UI Undo action, kept 10 s (no hub command needed).
    pub fn toast_local_undo(&mut self, text: impl Into<String>, undo: LocalUndo) {
        self.toast(text);
        if let Some(t) = self.toasts.last_mut() { t.due = self.clock + 10.0; t.local_undo = Some(undo); }
    }

    /// A toast with both a hub Undo command and a local UI Undo action, kept 10 s.
    pub fn toast_combined_undo(&mut self, text: impl Into<String>, undo: Command, local_undo: LocalUndo) {
        self.toast(text);
        if let Some(t) = self.toasts.last_mut() {
            t.due = self.clock + 10.0;
            t.undo = Some(undo);
            t.local_undo = Some(local_undo);
        }
    }

    /// Put a named moment on a thread's chip, replacing any earlier one for that thread.
    pub fn note(&mut self, n: StripNote) {
        self.notes.retain(|x| !(x.slug == n.slug && x.tid == n.tid));
        self.notes.push(n);
    }

    /// Why a thread cannot start a new session from a handoff packet right now ("Start fresh" on
    /// `pi`), in words (`None` = it can). The hub checks again when asked; this is what the control
    /// says beside itself.
    pub fn handoff_block(&self, t: &ThreadMeta) -> Option<String> {
        if !self.startup.probed {
            return Some("Checking whether pi is available…".to_owned());
        }
        let probe = match self.pi() {
            Some(p) if p.usable() => None,
            Some(p) => Some(if p.problems.is_empty() { "not found".to_owned() } else { p.problems.join("; ") }),
            None => Some("not found".to_owned()),
        };
        if let Some(why) = probe {
            return Some(format!("pi is not available here ({why}), so no new pi session can start."));
        }
        if self.handoff_preparing(&t.id) {
            return Some("A handoff packet is being prepared.".to_owned());
        }
        if matches!(t.state, ThreadState::Working | ThreadState::Landing) {
            return Some("Stop the thread or wait for its turn to end first.".into());
        }
        None
    }

    /// Is a handoff of this thread being prepared (its newest handoff item says so)?
    pub fn handoff_preparing(&self, tid: &str) -> bool {
        let newest = self.view().and_then(|v| v.transcripts.get(tid)).and_then(|items| {
            items.iter().rev().find_map(|i| if let Item::Handoff { status, .. } = i.body { Some(status) } else { None })
        });
        newest == Some(HandoffStatus::Preparing)
    }

    /// The comments on the thread under review.
    pub fn review_comments(&self) -> &[loom_core::comments::DiffComment] {
        let Some(r) = &self.review else { return &[] };
        self.view().and_then(|v| v.comments.get(&r.tid)).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Sort `files` by [`Self::diff_order`], install them into `self.diff` (preserving wrap),
    /// auto-collapse muted files in `ExplainFirst` when at least one primary file exists, and
    /// re-sync inline annotations.
    pub fn apply_diff_files(&mut self, mut files: Vec<rune_kit::diff::FileDiff>) {
        use loom_core::review::{has_primary, should_auto_collapse, sort_by_order};
        sort_by_order(&mut files, self.diff_order, rune_kit::diff::FileDiff::path);
        let primary = has_primary(&files, rune_kit::diff::FileDiff::path);
        self.diff.set_files(files);
        if self.diff_order == loom_core::review::DiffOrder::ExplainFirst && primary {
            for fi in 0..self.diff.files().len() {
                if should_auto_collapse(self.diff.files()[fi].path(), primary, self.diff_order) {
                    self.diff.set_collapsed(fi, true);
                }
            }
        }
        self.sync_annotations();
    }

    /// Switch Review file ordering between `ExplainFirst` and `Alphabetical`, re-sorting `self.diff`
    /// and re-anchoring annotations.
    pub fn toggle_diff_order(&mut self) {
        self.diff_order = match self.diff_order {
            loom_core::review::DiffOrder::ExplainFirst => loom_core::review::DiffOrder::Alphabetical,
            loom_core::review::DiffOrder::Alphabetical => loom_core::review::DiffOrder::ExplainFirst,
        };
        let files = self.diff.take_files();
        self.apply_diff_files(files);
    }

    /// Where a comment sits in the diff as it is now (`Exact`, `Moved`, or `Adrift`).
    pub fn comment_place(&self, c: &loom_core::comments::DiffComment) -> loom_core::review::CommentAnchor {
        use loom_core::review::{CommentAnchor, DiffLineProbe, anchor_comment};
        let Some(file) = self.diff.file_index(&c.path) else {
            return CommentAnchor::Adrift;
        };
        let side = diff_side(c.side);
        let probes: Vec<DiffLineProbe<'_>> = self.diff.files()[file]
            .hunks
            .iter()
            .flat_map(|h| h.lines.iter())
            .filter_map(|l| l.number(side).map(|line| DiffLineProbe { side: c.side, line, text: &l.text }))
            .collect();
        anchor_comment(c, file, &probes)
    }

    /// File index if `(path, side, line)` is currently shown in `self.diff`.
    pub fn diff_has_line(&self, path: &str, side: rune_kit::diff::Side, line: u32) -> Option<usize> {
        let file = self.diff.file_index(path)?;
        self.diff.files()[file]
            .hunks
            .iter()
            .flat_map(|h| h.lines.iter())
            .any(|l| l.number(side) == Some(line))
            .then_some(file)
    }

    /// Resolve Advisor finding `idx` against `self.diff`: returns `(file_idx, LineRef, approx)`.
    /// Prefers exact `(Side::New, line)` then `(Side::Old, line)`, falling back to the nearest hunk
    /// line (`approx = true`) or the file's first diff line when `line` is `None`.
    pub fn finding_place(&self, idx: usize) -> Option<(usize, rune_kit::diff::LineRef, bool)> {
        use rune_kit::diff::{LineRef, Side};
        let r = self.review.as_ref()?;
        let finding = self.advisor(&r.tid)?.findings.get(idx)?;
        let (path, target_line) = loom_core::review::parse_location(&finding.location)?;
        let fi = self.diff.file_index(&path).or_else(|| {
            let suffix = format!("/{path}");
            self.diff.files().iter().position(|f| {
                let fp = f.path();
                fp.ends_with(&suffix)
                    || path.ends_with(&format!("/{fp}"))
                    || f.old_path.as_deref().is_some_and(|op| op.ends_with(&suffix) || path.ends_with(&format!("/{op}")))
            })
        })?;
        let file = self.diff.files().get(fi)?;
        let Some(target) = target_line else {
            let first = file.hunks.iter().flat_map(|h| h.lines.iter()).find_map(|l| {
                l.new.map(|n| LineRef::new(Side::New, n)).or_else(|| l.old.map(|o| LineRef::new(Side::Old, o)))
            })?;
            return Some((fi, first, false));
        };
        if file.hunks.iter().flat_map(|h| h.lines.iter()).any(|l| l.new == Some(target)) {
            return Some((fi, LineRef::new(Side::New, target), false));
        }
        if file.hunks.iter().flat_map(|h| h.lines.iter()).any(|l| l.old == Some(target)) {
            return Some((fi, LineRef::new(Side::Old, target), false));
        }
        let nearest = file
            .hunks
            .iter()
            .flat_map(|h| h.lines.iter())
            .filter_map(|l| {
                l.new
                    .map(|n| (n.abs_diff(target), 0u8, n, LineRef::new(Side::New, n)))
                    .or_else(|| l.old.map(|o| (o.abs_diff(target), 1u8, o, LineRef::new(Side::Old, o))))
            })
            .min_by_key(|&(dist, side_rank, num, _)| (dist, side_rank, num))
            .map(|(_, _, _, lr)| lr)?;
        Some((fi, nearest, true))
    }

    /// Step the Review Advisor walkthrough to finding `idx`, expanding the Review Advisor findings
    /// card, syncing inline annotations, and scrolling either the target diff line or the active
    /// finding row (when its target file is outside the current diff) into view.
    pub fn step_advisor_finding(&mut self, idx: usize, tx: &mut rune::Tx) {
        let Some(tid) = self.review.as_ref().map(|r| r.tid.clone()) else { return };
        let total = self.advisor(&tid).map_or(0, |rec| rec.findings.len());
        if total == 0 {
            return;
        }
        let idx = idx % total;
        self.advisor_open.insert(format!("review:{tid}"));
        if let Some(r) = &mut self.review {
            r.advisor_step = Some(idx);
        }
        self.advisor_open.insert(format!("review:{tid}"));
        let place = self.finding_place(idx);
        self.sync_annotations();
        if let Some((file, at, _)) = place {
            self.diff.scroll_to_line(file, at, tx);
        } else {
            tx.scroll_into_view(format!("review-advisor-finding:{idx}"));
        }
    }

    /// Step backward (`-1`) or forward (`+1`) through Review Advisor findings.
    pub fn step_advisor_delta(&mut self, delta: isize, tx: &mut rune::Tx) {
        let Some(r) = &self.review else { return };
        let total = self.advisor(&r.tid).map_or(0, |rec| rec.findings.len());
        if total == 0 {
            return;
        }
        let cur = r.advisor_step.unwrap_or(0) as isize;
        let next = (cur + delta).rem_euclid(total as isize) as usize;
        self.step_advisor_finding(next, tx);
    }

    /// Close the active Advisor walkthrough card in the Review diff.
    pub fn close_advisor_walkthrough(&mut self) {
        if let Some(r) = &mut self.review {
            r.advisor_step = None;
        }
        self.sync_annotations();
    }

    /// Dispatch a scoped `Fix this` prompt for Advisor finding `idx` to the thread under review.
    pub fn send_advisor_fix(&mut self, slug: &str, tid: &str, idx: usize) {
        let Some(t) = self.thread(tid) else { return };
        if matches!(t.state.kind(), StateKind::Working | StateKind::Landing) || crate::view::review::merged(t) {
            return;
        }
        if self.review.as_ref().is_some_and(|r| r.tid == tid && r.sent_findings.contains(&idx)) {
            return;
        }
        let Some(finding) = self.advisor(tid).and_then(|rec| rec.findings.get(idx)).cloned() else { return };
        let text = loom_core::review::advisor_fix_prompt(&finding);
        if let Some(r) = &mut self.review
            && r.tid == tid
        {
            r.sent_findings.insert(idx);
        }
        self.send(Command::Send {
            slug: slug.to_owned(),
            target: Target::Thread(tid.to_owned()),
            text,
            mode: loom_core::hub::SendMode::Now,
        });
    }

    /// Put every comment, active draft, active Advisor finding, and open nit edit under its line in the diff.
    pub fn sync_annotations(&mut self) {
        use rune_kit::diff::{Annotation, LineRef};
        let mut notes: Vec<Annotation> = self
            .review_comments()
            .iter()
            .filter_map(|c| {
                self.comment_place(c)
                    .placement()
                    .map(|(file, side, line)| Annotation::new(file, LineRef::new(diff_side(side), line), format!("c{}", c.id)))
            })
            .collect();
        if let Some(d) = &self.comment_draft {
            let side = diff_side(d.side);
            match self.diff.file_index(&d.path) {
                Some(file) => notes.push(Annotation::new(file, LineRef::new(side, d.end_line), "draft")),
                None => self.comment_draft = None,
            }
        }
        if let Some(idx) = self.review.as_ref().and_then(|r| r.advisor_step)
            && let Some((file, at, _)) = self.finding_place(idx)
        {
            notes.push(Annotation::new(file, at, format!("adv:{idx}")));
        }
        if let Some(ne) = &self.nit_edit {
            match self.diff_has_line(&ne.path, rune_kit::diff::Side::New, ne.line) {
                Some(file) => notes.push(Annotation::new(file, LineRef::new(rune_kit::diff::Side::New, ne.line), "nit-edit")),
                None => {
                    self.nit_edit = None;
                    self.writes.clear("nit-edit");
                }
            }
        }
        self.diff.set_annotations(notes);
    }

    /// Start a comment on the lines the diff's "+" stands for.
    pub fn begin_comment(&mut self, range: rune_kit::diff::LineRange) {
        let Some(f) = self.diff.files().get(range.file) else { return };
        let (a, b) = if range.start.line <= range.end.line { (range.start, range.end) } else { (range.end, range.start) };
        let line_text = f.hunks.iter().flat_map(|h| h.lines.iter()).find(|l| l.number(a.side) == Some(a.line)).map(|l| l.text.clone()).unwrap_or_default();
        self.nit_edit = None;
        self.writes.clear("nit-edit");
        self.comment_draft = Some(CommentDraft { path: f.path().to_owned(), side: comment_side(a.side), line: a.line, end_line: b.line, line_text });
        self.comment_edit = TextEdit::new("");
        self.sync_annotations();
    }

    pub fn cancel_comment(&mut self) {
        self.comment_draft = None;
        self.comment_edit.clear();
        self.sync_annotations();
    }

    /// Save the comment being written (it is stored with the thread, not sent).
    pub fn save_comment(&mut self) {
        let text = self.comment_edit.text.trim().to_owned();
        let (Some(d), Some(slug), Some(tid)) = (self.comment_draft.clone(), self.current.clone(), self.review.as_ref().map(|r| r.tid.clone())) else { return };
        if text.is_empty() {
            return;
        }
        self.send(Command::Comment {
            slug,
            tid,
            op: loom_core::comments::CommentOp::Add { path: d.path, side: d.side, line: d.line, end_line: d.end_line, line_text: d.line_text, text },
        });
        self.cancel_comment();
    }

    /// Open the 1-line inline nit editor under a `Side::New` line in Review.
    pub fn begin_nit_edit(&mut self, file: usize, line: u32) {
        let Some(f) = self.diff.files().get(file) else { return };
        if f.binary || f.status == rune_kit::diff::FileStatus::Deleted {
            return;
        }
        let Some(raw) = self.diff.line_text(file, rune_kit::diff::LineRef::new(rune_kit::diff::Side::New, line)) else {
            return;
        };
        let (path, expected) = (f.path().to_owned(), raw.to_owned());
        self.comment_draft = None;
        self.comment_edit.clear();
        self.writes.clear("nit-edit");
        self.nit_edit = Some(NitEdit { path, line, expected: expected.clone(), edit: TextEdit::new(expected), saving: false });
        self.sync_annotations();
    }

    pub fn cancel_nit_edit(&mut self) {
        self.nit_edit = None;
        self.writes.clear("nit-edit");
        self.sync_annotations();
    }

    /// Keep the inline nit editor strictly single-line (strip pasted `\r`/`\n`) and clear stale errors.
    pub fn sanitize_nit_edit(&mut self) {
        self.writes.clear("nit-edit");
        if let Some(ne) = &mut self.nit_edit
            && (ne.edit.text.contains('\n') || ne.edit.text.contains('\r'))
        {
            let clean = ne.edit.text.replace(['\r', '\n'], "");
            ne.edit = TextEdit::new(clean);
        }
    }

    /// Dispatch the edited line to the hub for off-actor CAS write and `ReviewEdit` checkpoint.
    pub fn save_nit_edit(&mut self) {
        let (Some(slug), Some(tid)) = (self.current.clone(), self.review.as_ref().map(|r| r.tid.clone())) else {
            return;
        };
        let Some(ne) = self.nit_edit.as_mut() else { return };
        if ne.saving || ne.edit.text == ne.expected {
            return;
        }
        if ne.edit.text.contains('\n') || ne.edit.text.contains('\r') {
            self.writes.record_error("nit-edit".to_owned(), "Inline edit supports a single line without line breaks.".to_owned());
            return;
        }
        let (path, line, expected, replacement) = (ne.path.clone(), ne.line, ne.expected.clone(), ne.edit.text.clone());
        ne.saving = true;
        if !self.dispatch(Command::EditDiffLine { slug, tid, path, line, expected, replacement })
            && let Some(ne) = &mut self.nit_edit
        {
            ne.saving = false;
        }
    }

    /// Ask the hub to revert a thread to a checkpoint. Any earlier "stopped" explanation goes.
    pub fn revert(&mut self, tid: &str, id: u64, what: loom_core::checkpoint::RevertWhat) {
        let Some(slug) = self.current.clone() else { return };
        self.disclosures.revert_details = false;
        if let Some(v) = self.view_mut() {
            v.revert_blocked = None;
        }
        self.send(Command::Revert { slug, tid: tid.to_owned(), id, what });
    }

    /// Open the command palette (Cmd+K or the sidebar button) with an empty query and focus it.
    pub fn open_palette(&mut self, tx: &mut rune::Tx) {
        tx.instant();
        self.palette_open = true;
        self.palette_query = TextEdit::new("");
        self.palette_sel = 0;
        self.palette_scope = PaletteScope::All;
        self.palette_search = PaletteSearch { seq: self.palette_search.seq + 1, ..PaletteSearch::default() };
        tx.focus_when_shown("palette-input", false);
        tx.scroll_to_y("palette-scroll", 0.0);
    }

    pub fn close_palette(&mut self) {
        self.palette_open = false;
    }

    /// Another project came into view: nothing about the last one's writes or scroll applies.
    fn entered_project(&mut self) {
        self.writes.clear_all();
        self.board.left_project();
        self.queue.clear_holds();
        self.follow.conv = true;
        self.follow.thread = true;
        self.pending_reveal = None;
        self.conv_notes.clear();
        self.thread_notes.clear();
        self.cite_chip = None;
        self.cite = None;
        self.nit_edit = None;
    }

    pub fn select_project(&mut self, slug: &str) {
        if self.current.as_deref() != Some(slug) {
            if self.viewer.is_some() { crate::view::viewer::close(self); }
            let (was_tour, next_tour) = (self.is_tour_active(), self.is_tour_slug(slug));
            if was_tour && !next_tour { crate::view::tour::restore_real_state(self); } else if !was_tour && next_tour { crate::view::tour::stash_real_state(self); }
            self.current = Some(slug.to_owned());
            self.entry_seq += 1;
            self.fit_rail();
            self.open_thread = None;
            self.review = None;
            self.screen = Screen::Main;
            self.instr_loaded_for = None;
            self.memory_file = None;
            self.coord_reply = None;
            self.entered_project();
        }
        self.slash.close();
        self.mention.close();
        self.pending_project_opens.push_back(slug.to_owned());
        self.send(Command::OpenProject { slug: slug.to_owned() });
    }

    pub fn open_thread(&mut self, tid: &str) {
        if self.screen == Screen::Review {
            self.cancel_comment();
            self.screen = Screen::Main;
        }
        let before = self.open_thread.clone();
        if self.open_thread.as_deref() != Some(tid) {
            self.checkpoints = None;
            self.prompt_snapshot_sheet = None;
            (self.disclosures.thread_details_checks, self.disclosures.thread_details_steps) = (Disclosure::Closed, Disclosure::Closed);
            self.follow.thread = true;
            if self.pending_reveal.as_ref().is_some_and(|r| !matches!(r, PendingReveal::Thread { tid: rt, .. } if rt == tid)) {
                self.pending_reveal = None;
            }
            self.writes.clear_prefix("thread-");
            self.writes.clear_prefix("perm:");
            if self.cite.as_ref().is_some_and(|d| matches!(&d.target, Target::Thread(t) if t != tid)) {
                self.cite = None;
            }
            self.cite_chip = None;
        }
        self.open_thread = Some(tid.to_owned());
        self.overview_open = false;
        self.close_constellation();
        self.tab = OverviewTab::Plan;
        self.swap_thread_draft(before.as_deref(), tid);
        self.slash.close();
        self.mention.close();
        if let Some(slug) = self.current.clone() {
            self.send(Command::OpenThread { slug, tid: tid.to_owned() });
        }
        if let Some(v) = self.view_mut() {
            v.attention = false;
        }
    }

    /// Swap the active thread draft buffer to `tid` without navigating away from the current screen.
    pub fn focus_thread_draft(&mut self, tid: &str) {
        let before = self.open_thread.clone();
        self.swap_thread_draft(before.as_deref(), tid);
    }

    /// Ask the hub for `tid`'s transcript without navigating the UI away from the current screen.
    pub fn load_thread_transcript(&mut self, tid: &str) {
        if let Some(slug) = self.current.clone() {
            self.send(Command::OpenThread { slug, tid: tid.to_owned() });
        }
    }

    /// The thread composer follows the open thread: what was typed for the last one is put away
    /// under it, and what was typed for `tid` comes back. Reopening the same thread keeps it.
    fn swap_thread_draft(&mut self, before: Option<&str>, tid: &str) {
        let Some(slug) = self.current.clone() else { return };
        let want = (slug.clone(), tid.to_owned());
        // A draft with no owner yet (set by a scene, or typed before any open) belongs to the
        // thread that was open.
        let owner = self.thread_draft_for.clone().or_else(|| before.map(|b| (slug, b.to_owned())));
        if owner.as_ref() == Some(&want) {
            self.thread_draft_for = Some(want);
            return;
        }
        let stash = crate::compose::DraftStash { text: crate::view::mention::wire(&self.thread_draft), images: std::mem::take(&mut self.thread_draft_images), pastes: std::mem::take(&mut self.thread_draft_pastes) };
        if let Some(owner) = owner {
            if stash.text.trim().is_empty() && stash.images.is_empty() && stash.pastes.is_empty() {
                self.thread_drafts.remove(&owner);
            } else {
                self.thread_drafts.insert(owner, stash);
            }
        }
        match self.thread_drafts.remove(&want) {
            Some(st) => {
                self.thread_draft = crate::view::mention::draft_from(self, &st.text);
                self.thread_draft_images = st.images;
                self.thread_draft_pastes = st.pastes;
            }
            None => self.thread_draft.clear(),
        }
        self.thread_draft_for = Some(want);
    }

    /// The optional deny-note draft for an open permission card, or an empty edit.
    pub fn perm_deny_note(&self, req: &str) -> &TextEdit {
        self.perm_deny_notes.get(req).unwrap_or(&self.empty_edit)
    }

    /// Deny an open permission request, carrying any optional feedback note typed on its card.
    pub fn answer_permission_deny(&mut self, slug: String, tid: String, req: String) {
        let note = self.perm_deny_notes.remove(&req).map(|e| e.text.trim().to_owned()).unwrap_or_default();
        let choice = loom_core::hub::PermChoice::Deny((!note.is_empty()).then_some(note));
        self.answer_card(&req.clone(), "Deny", Command::AnswerPermission { slug, tid, req, choice });
    }

    /// The open project's folder (`LOOM_HOME/projects/<slug>`).
    pub fn project_dir(&self) -> Option<PathBuf> {
        self.current.as_ref().map(|slug| self.home.join("projects").join(slug))
    }

    /// A composer's draft text editor.
    pub fn draft(&self, target: crate::compose::Target) -> &rune::TextEdit {
        match target {
            crate::compose::Target::Coordinator => &self.draft,
            crate::compose::Target::Thread => &self.thread_draft,
        }
    }

    /// A composer's draft text editor, mutably.
    pub fn draft_mut(&mut self, target: crate::compose::Target) -> &mut rune::TextEdit {
        match target {
            crate::compose::Target::Coordinator => &mut self.draft,
            crate::compose::Target::Thread => &mut self.thread_draft,
        }
    }

    /// The images in a composer's draft.
    pub fn draft_images_mut(&mut self, target: crate::compose::Target) -> &mut Vec<PathBuf> {
        match target {
            crate::compose::Target::Coordinator => &mut self.draft_images,
            crate::compose::Target::Thread => &mut self.thread_draft_images,
        }
    }

    /// Large pasted text chips held above a composer.
    pub fn draft_pastes(&self, target: crate::compose::Target) -> &[crate::compose::PasteChunk] {
        match target {
            crate::compose::Target::Coordinator => &self.draft_pastes,
            crate::compose::Target::Thread => &self.thread_draft_pastes,
        }
    }

    pub fn draft_pastes_mut(&mut self, target: crate::compose::Target) -> &mut Vec<crate::compose::PasteChunk> {
        match target {
            crate::compose::Target::Coordinator => &mut self.draft_pastes,
            crate::compose::Target::Thread => &mut self.thread_draft_pastes,
        }
    }

    pub fn push_paste(&mut self, target: crate::compose::Target, raw: &str) {
        self.next_paste_id += 1;
        let chunk = crate::compose::PasteChunk::new(self.next_paste_id, raw);
        match target {
            crate::compose::Target::Coordinator => self.draft_pastes.push(chunk),
            crate::compose::Target::Thread => self.thread_draft_pastes.push(chunk),
        }
        self.note_composer_edit(target);
    }

    pub fn remove_paste(&mut self, target: crate::compose::Target, id: u64) {
        match target {
            crate::compose::Target::Coordinator => self.draft_pastes.retain(|p| p.id != id),
            crate::compose::Target::Thread => self.thread_draft_pastes.retain(|p| p.id != id),
        }
        self.note_composer_edit(target);
    }

    /// Whether a composer currently has no typed text, images, or paste chips.
    pub fn composer_is_empty(&self, target: crate::compose::Target) -> bool {
        match target {
            crate::compose::Target::Coordinator => self.draft.text.trim().is_empty() && self.draft_images.is_empty() && self.draft_pastes.is_empty(),
            crate::compose::Target::Thread => self.thread_draft.text.trim().is_empty() && self.thread_draft_images.is_empty() && self.thread_draft_pastes.is_empty(),
        }
    }

    /// Pre-fill the Coordinator composer with `text` and clear any stale images/pastes,
    /// returning the replaced unsent draft (if non-empty) so the caller can attach Undo.
    pub fn take_and_prefill_coordinator_draft(&mut self, text: String) -> Option<crate::compose::DraftStash> {
        let prev = (!self.composer_is_empty(crate::compose::Target::Coordinator)).then(|| crate::compose::DraftStash {
            text: crate::view::mention::wire(&self.draft),
            images: std::mem::take(&mut self.draft_images),
            pastes: std::mem::take(&mut self.draft_pastes),
        });
        self.draft_images.clear();
        self.draft_pastes.clear();
        self.draft = TextEdit::new(text);
        self.slash.close();
        self.mention.close();
        prev
    }

    /// Pre-fill the Coordinator composer with `text`, clearing any stale images/pastes and offering
    /// an Undo toast when an unsent Coordinator draft (text, images, or pastes) was replaced.
    pub fn prefill_coordinator_draft(&mut self, text: String) {
        if let Some(stash) = self.take_and_prefill_coordinator_draft(text) {
            self.toast_local_undo("Replaced Coordinator draft", LocalUndo::RestoreCoordinatorDraft(Box::new(stash)));
        }
    }

    /// Restore a Coordinator composer draft captured by [`Self::prefill_coordinator_draft`].
    pub fn restore_coordinator_draft(&mut self, stash: crate::compose::DraftStash) {
        self.draft = crate::view::mention::draft_from(self, &stash.text);
        self.draft_images = stash.images;
        self.draft_pastes = stash.pastes;
        self.slash.close();
        self.mention.close();
    }

    /// Whether a stashed draft exists for `target`.
    pub fn has_stash(&self, target: crate::compose::Target) -> bool {
        match target {
            crate::compose::Target::Coordinator => self.draft_stash.is_some(),
            crate::compose::Target::Thread => self.open_thread.as_ref().is_some_and(|tid| self.thread_draft_stash.contains_key(tid)),
        }
    }

    /// Stash a non-empty composer draft (Ctrl+S), or restore the stashed draft when empty.
    pub fn toggle_draft_stash(&mut self, target: crate::compose::Target) {
        let empty = self.composer_is_empty(target);
        match target {
            crate::compose::Target::Coordinator => {
                if !empty {
                    let stash = crate::compose::DraftStash {
                        text: crate::view::mention::wire(&self.draft),
                        images: std::mem::take(&mut self.draft_images),
                        pastes: std::mem::take(&mut self.draft_pastes),
                    };
                    self.draft.clear();
                    self.slash.close();
                    self.mention.close();
                    let replaced = self.draft_stash.replace(stash).is_some();
                    self.toast(if replaced { "Draft stashed (replaced earlier stash) · ⌃S restores" } else { "Draft stashed · ⌃S restores" });
                } else if let Some(stash) = self.draft_stash.take() {
                    self.draft = crate::view::mention::draft_from(self, &stash.text);
                    self.draft_images = stash.images;
                    self.draft_pastes = stash.pastes;
                    self.toast("Draft restored");
                } else {
                    self.toast("Nothing stashed");
                }
            }
            crate::compose::Target::Thread => {
                let Some(tid) = self.open_thread.clone() else { return };
                if !empty {
                    let stash = crate::compose::DraftStash {
                        text: crate::view::mention::wire(&self.thread_draft),
                        images: std::mem::take(&mut self.thread_draft_images),
                        pastes: std::mem::take(&mut self.thread_draft_pastes),
                    };
                    self.thread_draft.clear();
                    self.slash.close();
                    self.mention.close();
                    let replaced = self.thread_draft_stash.insert(tid, stash).is_some();
                    self.toast(if replaced { "Draft stashed (replaced earlier stash) · ⌃S restores" } else { "Draft stashed · ⌃S restores" });
                } else if let Some(stash) = self.thread_draft_stash.remove(&tid) {
                    self.thread_draft = crate::view::mention::draft_from(self, &stash.text);
                    self.thread_draft_images = stash.images;
                    self.thread_draft_pastes = stash.pastes;
                    self.toast("Draft restored");
                } else {
                    self.toast("Nothing stashed");
                }
            }
        }
    }

    /// Send the conversation composer's draft to the coordinator: Enter (`Steer`), Cmd+Enter
    /// (`Interrupt`) or Option+Enter (`Queue`). The message shows at once, marked as sending; if
    /// the hub refuses it, the composer gets all of it back.
    pub fn submit(&mut self, mode: loom_core::hub::SendMode) {
        // Large pasted text chips expand verbatim before images ride along as paths; a thread
        // chip goes out as its `@t-0025` mention.
        let expanded = crate::compose::with_pastes(&crate::view::mention::wire(&self.draft), &self.draft_pastes);
        let mut text = crate::images::with_images(&expanded, &self.draft_images);
        let Some(slug) = self.current.clone() else { return };
        if text.is_empty() && self.conv_notes.is_empty() {
            return;
        }
        // Intercept leading `/btw <question>` on Coordinator: strictly isolated from main
        // conversation (`PendingSend`, `conversation.jsonl`, `dispatch.jsonl`, and `p.coord`).
        if self.conv_notes.is_empty()
            && self.draft_images.is_empty()
            && let Some(parsed) = parse_btw_input(&expanded)
        {
            match parsed {
                Some(q) => {
                    let question = q.to_owned();
                    self.draft.clear();
                    self.draft_pastes.clear();
                    self.slash.close();
                    self.mention.close();
                    self.views.entry(slug.clone()).or_default().btw = Some(BtwCard { busy: true, folded: false, question: question.clone(), answer: String::new(), error: None });
                    self.send(Command::Btw { slug, op: loom_core::hub::BtwOp::Ask(question) });
                }
                None => self.toast("Type a question after /btw"),
            }
            return;
        }
        // Intercept leading `/better [prompt]` on Coordinator: launches non-blocking Depth Slip.
        if self.conv_notes.is_empty()
            && self.draft_images.is_empty()
            && let Some(arg) = parse_better_input(&expanded)
        {
            self.start_improve(crate::compose::Target::Coordinator, Some(arg.to_owned()));
            return;
        }
        // Direct cross-project follow-up reply (`depth = 1`, read-only) or quoted local reply.
        if self.coord_reply.as_ref().is_some_and(|r| r.target_slug.is_some()) {
            if !self.draft_images.is_empty() { self.toast("Remove image attachments before sending a cross-project reply"); return; }
            let question = loom_core::comments::prepend_prose_notes(&self.conv_notes, &expanded);
            if question.trim().is_empty() { return; }
            let Some(reply) = self.coord_reply.take() else { return };
            let Some(target) = reply.target_slug else { return };
            let local_threads = self.view().map_or(&[][..], |v| v.threads.as_slice());
            let clean = |s: &str| loom_core::coordinator::envelope::scrub_thread_ids(&crate::view::mention::with_titles(local_threads, s), |_| None);
            let (question, quote) = (clean(&question), clean(&reply.quote));
            self.on_composer_submitted(&slug, &Target::Coordinator);
            self.conv_notes.clear(); self.draft.clear(); self.draft_pastes.clear(); self.slash.close(); self.mention.close();
            self.send(Command::ProjectQuery { slug, op: loom_core::hub::ProjectQueryOp::FollowUp { target, question, reply_to: reply.reply_to, quote: Some(quote) } });
            return;
        }
        if let Some(reply) = self.coord_reply.take() {
            let quoted = reply.quote.split_whitespace().collect::<Vec<_>>().join(" ");
            if !quoted.is_empty() { text = format!("> \"{quoted}\"\n\n{text}"); }
        }
        self.on_composer_submitted(&slug, &Target::Coordinator);
        // Notes on the agent's prose go first, as a numbered list, and are sent once.
        let notes = std::mem::take(&mut self.conv_notes);
        let text = loom_core::comments::prepend_prose_notes(&notes, &text);
        let draft = crate::compose::DraftStash { text: crate::view::mention::wire(&self.draft), images: std::mem::take(&mut self.draft_images), pastes: std::mem::take(&mut self.draft_pastes) };
        self.draft.clear();
        self.slash.close();
        self.mention.close();
        let pending = PendingSend { slug: slug.clone(), tid: None, text: text.trim().to_owned(), draft, notes, seq: 0, at: 0.0 };
        self.post(pending, Command::Send { slug, target: Target::Coordinator, text, mode });
    }

    pub fn has_btw(&self) -> bool { self.view().is_some_and(|v| v.btw.is_some()) }

    pub fn toggle_btw_fold(&mut self) {
        let Some(slug) = self.current.clone() else { return };
        if let Some(btw) = self.views.get_mut(&slug).and_then(|v| v.btw.as_mut()) { btw.folded = !btw.folded; }
    }

    pub fn retry_btw(&mut self) {
        let Some(slug) = self.current.clone() else { return };
        let Some(q) = self.views.get(&slug).and_then(|v| v.btw.as_ref()).map(|b| b.question.trim().to_owned()).filter(|q| !q.is_empty()) else { return };
        self.views.entry(slug.clone()).or_default().btw = Some(BtwCard { busy: true, folded: false, question: q.clone(), answer: String::new(), error: None });
        self.send(Command::Btw { slug, op: loom_core::hub::BtwOp::Ask(q) });
    }

    /// Dismiss the Coordinator `/btw` side-question card (cancelling an in-flight request first).
    pub fn dismiss_btw(&mut self) {
        let Some(slug) = self.current.clone() else { return };
        let was_busy = self.views.get(&slug).and_then(|v| v.btw.as_ref()).is_some_and(|b| b.busy);
        if let Some(v) = self.views.get_mut(&slug) {
            v.btw = None;
        }
        if was_busy {
            self.send(Command::Btw { slug, op: loom_core::hub::BtwOp::Cancel });
        }
    }

    /// Move the `/btw` question into the Coordinator composer so the user can turn it into a real
    /// Coordinator message, preserving any replaced draft via Undo toast.
    pub fn move_btw_to_composer(&mut self) {
        let Some(slug) = self.current.clone() else { return };
        let Some(btw) = self.views.get(&slug).and_then(|v| v.btw.clone()) else { return };
        let q = btw.question.trim().to_owned();
        self.dismiss_btw();
        if q.is_empty() {
            return;
        }
        let had_draft = !self.draft.text.trim().is_empty() || !self.draft_images.is_empty() || !self.draft_pastes.is_empty();
        let prev = had_draft.then(|| crate::compose::DraftStash {
            text: crate::view::mention::wire(&self.draft),
            images: std::mem::take(&mut self.draft_images),
            pastes: std::mem::take(&mut self.draft_pastes),
        });
        self.draft = crate::view::mention::draft_from(self, &q);
        self.slash.close();
        self.mention.close();
        if let Some(stash) = prev {
            self.toast_local_undo("Moved question to composer", LocalUndo::RestoreCoordinatorDraft(Box::new(stash)));
        }
    }

    pub fn constellation_open(&self) -> bool {
        self.view().is_some_and(|v| v.constellation.open)
    }

    /// Open the Loom Constellation sheet, clearing any unseen background arrival and focusing
    /// the newly arrived strand when present. Reopening a cached sheet costs 0 tokens.
    pub fn open_constellation(&mut self) {
        let Some(p) = self.project().cloned() else { return };
        if p.status != ProjectStatus::Active { return; }
        self.open_menu = None;
        let v = self.views.entry(p.slug.clone()).or_default();
        v.constellation.open = true;
        if let Some(arrival) = v.constellation.unseen_arrival.take()
            && let Some(ConstellationPhase::Ready { ideas, focus_idea_id, .. }) = v.constellation.phase.as_mut()
            && let Some(found) = ideas.iter().find(|i| i.id == arrival.idea_id)
        {
            let found_lens = found.lens;
            *focus_idea_id = arrival.idea_id;
            if v.constellation.lens_filter.is_some_and(|l| l != found_lens) {
                v.constellation.lens_filter = None;
            }
        }
        let has_history = !v.threads.is_empty()
            || !v.plan.trim().is_empty()
            || !v.memory_files.is_empty()
            || !v.memory_index.trim().is_empty()
            || !v.conv.is_empty()
            || !v.friction.is_empty();
        let stale_cold_start = matches!(v.constellation.phase, Some(ConstellationPhase::ColdStart { .. })) && has_history;
        let needs_fetch = if v.constellation.phase.is_none() || stale_cold_start {
            v.constellation.phase = Some(ConstellationPhase::Synthesizing { signals: Vec::new(), mode: loom_core::ideas::SynthMode::Default });
            true
        } else {
            false
        };
        if needs_fetch {
            self.send(Command::ProactiveIdeas { slug: p.slug, mode: loom_core::ideas::SynthMode::Default });
        }
    }

    /// Toggle the Loom Constellation sheet (toolbar Nexus pill or `Cmd+Shift+I`).
    /// Triggers `Command::ProactiveIdeas` immediately on first open when active and uncached;
    /// reopening a cached sheet costs 0 tokens.
    pub fn toggle_constellation(&mut self) {
        if self.constellation_open() {
            self.close_constellation();
        } else {
            self.open_constellation();
        }
    }

    pub fn close_constellation(&mut self) {
        if let Some(v) = self.view_mut() {
            v.constellation.open = false;
            v.constellation.hover = ConstellationHover::None;
        }
    }

    /// Esc inside Constellation: first clears any picked weave signals; second closes the sheet.
    /// Returns `true` when the sheet closed (caller should return focus to trigger).
    pub fn constellation_escape(&mut self) -> bool {
        if let Some(v) = self.view_mut()
            && let Some(ConstellationPhase::Ready { weave_pick, .. }) = v.constellation.phase.as_mut()
            && weave_pick.clear()
        {
            v.constellation.hover = ConstellationHover::None;
            self.toast("Cleared picked signals (press Esc again to close)");
            return false;
        }
        self.close_constellation();
        true
    }

    /// Trigger a fresh synthesis pass (`Default` mode). Preserves `Ready` signals while running.
    pub fn constellation_refresh(&mut self) {
        let Some(p) = self.project().cloned() else { return };
        if p.status != ProjectStatus::Active {
            return;
        }
        let mode = loom_core::ideas::SynthMode::Default;
        let can_run = {
            let st = &mut self.views.entry(p.slug.clone()).or_default().constellation;
            st.unseen_arrival = None;
            match &mut st.phase {
                Some(ConstellationPhase::Synthesizing { .. }) => false,
                Some(ConstellationPhase::Ready { in_flight, .. }) => {
                    if in_flight.is_some() {
                        false
                    } else {
                        *in_flight = Some(InFlightOp::Refreshing);
                        true
                    }
                }
                Some(ConstellationPhase::Error { signals, .. }) => {
                    let sigs = std::mem::take(signals);
                    st.phase = Some(ConstellationPhase::Synthesizing { signals: sigs, mode: mode.clone() });
                    true
                }
                Some(ConstellationPhase::ColdStart { .. }) | None => {
                    st.phase = Some(ConstellationPhase::Synthesizing { signals: Vec::new(), mode: mode.clone() });
                    true
                }
            }
        };
        if can_run {
            self.send(Command::ProactiveIdeas { slug: p.slug, mode });
        }
    }

    /// Steer Constellation synthesis using the text in `steer_edit`.
    pub fn constellation_steer(&mut self) {
        let Some(p) = self.project().cloned() else { return };
        if p.status != ProjectStatus::Active {
            return;
        }
        let query = self.views.get(&p.slug).map(|v| v.constellation.steer_edit.text.trim().to_owned()).unwrap_or_default();
        if query.is_empty() {
            self.constellation_refresh();
            return;
        }
        let mode = loom_core::ideas::SynthMode::Steered(query.clone());
        let st = &mut self.views.entry(p.slug.clone()).or_default().constellation;
        st.unseen_arrival = None;
        match &mut st.phase {
            Some(ConstellationPhase::Ready { in_flight, .. }) => {
                *in_flight = Some(InFlightOp::Steering(query));
            }
            Some(ConstellationPhase::Error { signals, .. }) | Some(ConstellationPhase::Synthesizing { signals, .. }) => {
                let sigs = std::mem::take(signals);
                st.phase = Some(ConstellationPhase::Synthesizing { signals: sigs, mode: mode.clone() });
            }
            Some(ConstellationPhase::ColdStart { .. }) | None => {
                st.phase = Some(ConstellationPhase::Synthesizing { signals: Vec::new(), mode: mode.clone() });
            }
        }
        self.send(Command::ProactiveIdeas { slug: p.slug, mode });
    }

    /// Toggle one left-column ProjectSignal in `weave_pick` (keys `1`–`6` or pointer click).
    pub fn constellation_toggle_signal(&mut self, sig_id: String) {
        if let Some(v) = self.view_mut()
            && let Some(ConstellationPhase::Ready { weave_pick, .. }) = v.constellation.phase.as_mut()
        {
            weave_pick.toggle(sig_id);
            if weave_pick.len() < 2 && v.constellation.hover == ConstellationHover::WeaveBtn {
                v.constellation.hover = ConstellationHover::None;
            }
        }
    }

    /// Toggle the `idx`-th signal (0-based, bound to keys `1`–`6`).
    pub fn constellation_toggle_signal_index(&mut self, idx: usize) {
        let sig_id = self.view().and_then(|v| match &v.constellation.phase {
            Some(ConstellationPhase::Ready { signals, .. }) => signals.get(idx).map(|s| s.id.clone()),
            _ => None,
        });
        if let Some(id) = sig_id {
            self.constellation_toggle_signal(id);
        }
    }

    /// Trigger `SynthMode::WeaveCrossover([a, b])` when 2 signals are picked (key `W` or button).
    pub fn constellation_weave(&mut self) {
        let Some(p) = self.project().cloned() else { return };
        if p.status != ProjectStatus::Active {
            return;
        }
        let pair = {
            let Some(v) = self.views.get_mut(&p.slug) else { return };
            let Some(ConstellationPhase::Ready { weave_pick, in_flight, .. }) = v.constellation.phase.as_mut() else { return };
            let Some((a, b)) = weave_pick.pair() else { return };
            let pair = [a.to_owned(), b.to_owned()];
            *in_flight = Some(InFlightOp::Weaving(pair.clone()));
            v.constellation.hover = ConstellationHover::None;
            v.constellation.unseen_arrival = None;
            pair
        };
        self.send(Command::ProactiveIdeas { slug: p.slug, mode: loom_core::ideas::SynthMode::WeaveCrossover(pair) });
    }

    /// Trigger `SynthMode::RemixIdea` on the currently focused strand (key `R` or button).
    pub fn constellation_remix(&mut self) {
        let Some(p) = self.project().cloned() else { return };
        if p.status != ProjectStatus::Active {
            return;
        }
        let target = {
            let Some(v) = self.views.get_mut(&p.slug) else { return };
            let Some(idea) = v.constellation.active_idea().cloned() else { return };
            if let Some(ConstellationPhase::Ready { in_flight, .. }) = v.constellation.phase.as_mut() {
                *in_flight = Some(InFlightOp::Remixing(idea.id.clone()));
            }
            v.constellation.unseen_arrival = None;
            idea.title
        };
        self.send(Command::ProactiveIdeas { slug: p.slug, mode: loom_core::ideas::SynthMode::RemixIdea(target) });
    }

    pub fn constellation_set_lens(&mut self, lens: Option<loom_core::ideas::IdeaLens>) {
        if let Some(v) = self.view_mut() {
            v.constellation.lens_filter = lens;
            let first_visible = v.constellation.visible_ideas().first().map(|i| i.id.clone());
            let keep = v.constellation.active_idea().map(|i| i.id.clone());
            if let Some(ConstellationPhase::Ready { focus_idea_id, .. }) = v.constellation.phase.as_mut()
                && let Some(next) = keep.or(first_visible)
            {
                *focus_idea_id = next;
            }
        }
    }

    pub fn constellation_focus_idea(&mut self, idea_id: String) {
        if let Some(v) = self.view_mut()
            && let Some(ConstellationPhase::Ready { focus_idea_id, .. }) = v.constellation.phase.as_mut()
        {
            *focus_idea_id = idea_id;
        }
    }

    pub fn constellation_step_focus(&mut self, delta: isize) {
        if let Some(v) = self.view_mut() {
            let ids: Vec<String> = v.constellation.visible_ideas().iter().map(|i| i.id.clone()).collect();
            if ids.is_empty() {
                return;
            }
            let cur_id = v.constellation.active_idea().map(|i| i.id.clone()).unwrap_or_default();
            let pos = ids.iter().position(|id| id == &cur_id).unwrap_or(0) as isize;
            let next = (pos + delta).rem_euclid(ids.len() as isize) as usize;
            if let Some(ConstellationPhase::Ready { focus_idea_id, .. }) = v.constellation.phase.as_mut() {
                *focus_idea_id = ids[next].clone();
            }
        }
    }

    pub fn constellation_toggle_prompt(&mut self) {
        if let Some(v) = self.view_mut()
            && let Some(ConstellationPhase::Ready { prompt_expanded, .. }) = v.constellation.phase.as_mut()
        {
            *prompt_expanded = !*prompt_expanded;
        }
    }

    fn remove_focused_idea_for(&mut self, slug: &str) -> Option<(usize, ProactiveIdea)> {
        let v = self.views.get_mut(slug)?;
        let active_id = v.constellation.active_idea()?.id.clone();
        let Some(ConstellationPhase::Ready { ideas, focus_idea_id, .. }) = v.constellation.phase.as_mut() else {
            return None;
        };
        let index = ideas.iter().position(|i| i.id == active_id)?;
        let idea = ideas.remove(index);
        if ideas.is_empty() {
            v.constellation.phase = None;
        } else {
            *focus_idea_id = ideas[index.min(ideas.len() - 1)].id.clone();
        }
        Some((index, idea))
    }

    /// Start a thread directly from the focused Constellation strand (0 Coordinator tokens).
    pub fn constellation_start_focused(&mut self) {
        let Some(p) = self.project().cloned() else { return };
        if p.status != ProjectStatus::Active {
            return;
        }
        let Some((_, idea)) = self.remove_focused_idea_for(&p.slug) else { return };
        let repo = (p.repos.len() == 1).then(|| p.repos[0].name.clone());
        self.close_constellation();
        self.send(Command::StartThread { slug: p.slug, title: idea.title, prompt: idea.prompt, repo });
    }

    /// Pre-fill the Coordinator composer with the focused Constellation strand without auto-sending.
    pub fn constellation_discuss_focused(&mut self) {
        let Some(slug) = self.current.clone() else { return };
        let Some((_, idea)) = self.remove_focused_idea_for(&slug) else { return };
        self.close_constellation();
        let text = if idea.why_now.trim().is_empty() {
            idea.title.clone()
        } else {
            format!("Let's discuss: {}. {}", idea.title, idea.why_now)
        };
        self.prefill_constellation_draft(&text, "Pre-filled composer with strand");
    }

    /// Pre-fill the Coordinator composer with a ColdStart starter spark without auto-sending.
    pub fn constellation_pick_starter(&mut self, starter_id: &str) {
        let starter = self.view().and_then(|v| match &v.constellation.phase {
            Some(ConstellationPhase::ColdStart { starters }) => starters.iter().find(|s| s.id == starter_id).cloned(),
            _ => None,
        });
        let Some(spark) = starter else { return };
        if let Some(v) = self.view_mut() {
            v.constellation.phase = None;
        }
        self.close_constellation();
        self.prefill_constellation_draft(&spark.prompt, "Pre-filled starter spark in Coordinator composer");
    }

    fn prefill_constellation_draft(&mut self, text: &str, undo_msg: &str) {
        self.open_thread = None;
        let had_draft = !self.draft.text.trim().is_empty() || !self.draft_images.is_empty() || !self.draft_pastes.is_empty();
        let prev = had_draft.then(|| crate::compose::DraftStash {
            text: crate::view::mention::wire(&self.draft),
            images: std::mem::take(&mut self.draft_images),
            pastes: std::mem::take(&mut self.draft_pastes),
        });
        self.draft = crate::view::mention::draft_from(self, text);
        self.slash.close();
        self.mention.close();
        if let Some(stash) = prev {
            self.toast_local_undo(undo_msg, LocalUndo::RestoreCoordinatorDraft(Box::new(stash)));
        } else {
            self.toast(undo_msg);
        }
    }

    /// Park the focused strand in Plan → Loose threads with a 1-click Undo toast.
    pub fn constellation_park_focused(&mut self) {
        let Some(slug) = self.current.clone() else { return };
        let Some(v) = self.views.get(&slug) else { return };
        let Some(idea) = v.constellation.active_idea().cloned() else { return };
        let prev_plan = v.plan.clone();
        let prev_rev = v.plan_meta.revision;
        let provenance = Some(format!("Constellation · {}", idea.lens.label()));
        self.send(Command::Plan {
            slug: slug.clone(),
            op_id: 0,
            op: loom_core::plan::PlanOp::AddLooseThread { title: idea.title.clone(), provenance },
        });
        self.toast_undo(
            format!("Parked \"{}\" in Plan", idea.title),
            Command::Plan {
                slug,
                op_id: 0,
                op: loom_core::plan::PlanOp::Restore { markdown: prev_plan, expected_revision: prev_rev + 1 },
            },
        );
    }

    /// Dismiss the focused strand, persist via `Command::DismissIdea`, and show a 1-click Undo toast.
    pub fn constellation_dismiss_focused(&mut self) -> usize {
        let Some(slug) = self.current.clone() else { return 0 };
        if let Some((index, idea)) = self.remove_focused_idea_for(&slug) {
            let title = idea.title.clone();
            self.send(Command::DismissIdea { slug: slug.clone(), title: title.clone(), undo: false });
            self.toast_combined_undo(
                format!("Dismissed \"{title}\""),
                Command::DismissIdea { slug: slug.clone(), title, undo: true },
                LocalUndo::RestoreDismissedIdea { slug: slug.clone(), index, idea: Box::new(idea) },
            );
        }
        let remaining = self.views.get(&slug).map_or(0, |v| match &v.constellation.phase {
            Some(ConstellationPhase::Ready { ideas, .. }) => ideas.len(),
            _ => 0,
        });
        if remaining == 0 && self.constellation_open() {
            self.close_constellation();
        }
        remaining
    }

    /// Restore a dismissed Constellation strand from the 1-click Undo toast.
    pub fn restore_dismissed_idea(&mut self, slug: &str, index: usize, idea: ProactiveIdea) {
        let st = &mut self.views.entry(slug.to_owned()).or_default().constellation;
        let restored_id = idea.id.clone();
        match &mut st.phase {
            Some(ConstellationPhase::Ready { ideas, focus_idea_id, .. }) => {
                if !ideas.iter().any(|e| e.title.eq_ignore_ascii_case(&idea.title)) {
                    let at = index.min(ideas.len());
                    ideas.insert(at, idea);
                }
                *focus_idea_id = restored_id;
            }
            _ => {
                st.phase = Some(ConstellationPhase::Ready {
                    signals: Vec::new(),
                    ideas: vec![idea],
                    focus_idea_id: restored_id,
                    weave_pick: WeavePick::Empty,
                    prompt_expanded: false,
                    in_flight: None,
                });
            }
        }
        if self.current.as_deref() == Some(slug) {
            self.views.entry(slug.to_owned()).or_default().constellation.open = true;
        }
    }

    /// Send words as a new coordinator message without touching the composer (Send again on a
    /// message Loom did not finish). It shows at once, as a typed message does.
    pub fn send_again(&mut self, text: &str) {
        let Some(slug) = self.current.clone() else { return };
        let text = text.trim().to_owned();
        if text.is_empty() {
            return;
        }
        let draft = crate::compose::DraftStash { text: text.clone(), images: Vec::new(), pastes: Vec::new() };
        let pending = PendingSend { slug: slug.clone(), tid: None, text: text.clone(), draft, notes: Vec::new(), seq: 0, at: 0.0 };
        self.post(pending, Command::Send { slug, target: Target::Coordinator, text, mode: loom_core::hub::SendMode::Steer });
    }

    /// Send the thread composer's draft straight to the open thread (never through the
    /// coordinator), in one of the three send modes. It shows at once, as `submit` does.
    pub fn submit_thread(&mut self, mode: loom_core::hub::SendMode) {
        let Some(tid) = self.open_thread.clone() else { return };
        self.submit_thread_for(&tid, mode);
    }

    /// Send `tid`'s thread draft without navigating away from the current screen.
    pub fn submit_thread_for(&mut self, tid: &str, mode: loom_core::hub::SendMode) {
        if self.thread(tid).is_some_and(loom_core::model::ThreadMeta::read_only) {
            return;
        }
        self.focus_thread_draft(tid);
        let expanded = crate::compose::with_pastes(&crate::view::mention::wire(&self.thread_draft), &self.thread_draft_pastes);
        let text = crate::images::with_images(&expanded, &self.thread_draft_images);
        let Some(slug) = self.current.clone() else { return };
        let tid = tid.to_owned();
        if text.is_empty() && self.thread_notes.get(&tid).is_none_or(Vec::is_empty) {
            return;
        }
        // Intercept leading `/better [prompt]` on Thread composer: launches non-blocking Depth Slip.
        if self.thread_notes.get(&tid).is_none_or(Vec::is_empty)
            && self.thread_draft_images.is_empty()
            && let Some(arg) = parse_better_input(&expanded)
        {
            self.start_improve_for(crate::compose::Target::Thread, Target::Thread(tid), Some(arg.to_owned()));
            return;
        }
        self.on_composer_submitted(&slug, &Target::Thread(tid.clone()));
        let notes = self.thread_notes.remove(&tid).unwrap_or_default();
        let text = loom_core::comments::prepend_prose_notes(&notes, &text);
        let draft = crate::compose::DraftStash { text: crate::view::mention::wire(&self.thread_draft), images: std::mem::take(&mut self.thread_draft_images), pastes: std::mem::take(&mut self.thread_draft_pastes) };
        self.thread_draft.clear();
        self.slash.close();
        self.mention.close();
        let pending = PendingSend { slug: slug.clone(), tid: Some(tid.clone()), text: text.trim().to_owned(), draft, notes, seq: 0, at: 0.0 };
        self.post(pending, Command::Send { slug, target: Target::Thread(tid), text, mode });
    }

    /// Resolve a composer target (`Coordinator` or active `Thread`) to its hub `Target`.
    pub fn improve_hub_target(&self, target: crate::compose::Target) -> Option<Target> {
        match target {
            crate::compose::Target::Coordinator => Some(Target::Coordinator),
            crate::compose::Target::Thread => self.open_thread.clone().map(Target::Thread),
        }
    }

    pub fn improve_slip(&self, target: crate::compose::Target) -> Option<&ImproveSlip> {
        let key = self.improve_hub_target(target)?;
        self.view()?.improves.get(&key)
    }

    pub fn has_improve(&self, target: crate::compose::Target) -> bool {
        self.improve_slip(target).is_some()
    }

    fn on_composer_submitted(&mut self, slug: &str, key: &Target) {
        let scope = crate::genui::scope_key_for(slug, match key {
            Target::Coordinator => None,
            Target::Thread(tid) => Some(tid.as_str()),
        });
        self.genui_cards.retire_scope(&scope);
        let Some(v) = self.views.get_mut(slug) else { return };
        if let Some(slip) = v.improves.get_mut(key) {
            if slip.is_running() {
                slip.apply = ImproveApply::NoClobber;
            } else {
                v.improves.remove(key);
            }
        }
    }

    fn composer_snapshot(&self, target: crate::compose::Target) -> ImproveSnapshot {
        ImproveSnapshot {
            text: crate::view::mention::wire(self.draft(target)),
            pastes: self.draft_pastes(target).to_vec(),
        }
    }

    /// Record a user edit (typed text or paste chip change) in `target`'s composer so an in-flight
    /// Depth Slip will not overwrite it.
    pub fn note_composer_edit(&mut self, target: crate::compose::Target) {
        let (Some(slug), Some(key)) = (self.current.clone(), self.improve_hub_target(target)) else { return };
        let current = self.composer_snapshot(target);
        if let Some(slip) = self.views.get_mut(&slug).and_then(|v| v.improves.get_mut(&key))
            && slip.is_running()
            && current != slip.draft_at_start
        {
            slip.apply = ImproveApply::NoClobber;
        }
    }

    /// Start read-only prompt improvement for `target`. When `explicit_draft` is `Some(arg)`
    /// (from `/better`), updates the composer to `arg` (stripping `/better `) before starting.
    pub fn start_improve(&mut self, target: crate::compose::Target, explicit_draft: Option<String>) {
        let Some(key) = self.improve_hub_target(target) else { return };
        self.start_improve_for(target, key, explicit_draft);
    }

    pub fn start_improve_for(&mut self, target: crate::compose::Target, key: Target, explicit_draft: Option<String>) {
        let Some(slug) = self.current.clone() else { return };
        if self.project().is_some_and(|p| p.status != ProjectStatus::Active) {
            self.toast("Paused: resume the project to improve prompts");
            return;
        }
        if let Target::Thread(tid) = &key
            && self.thread(tid).is_some_and(ThreadMeta::read_only)
        {
            return;
        }
        // Capture the full pre-strip snapshot (text + PasteChunks) BEFORE stripping `/better`
        // or clearing pastes so 1-click Undo restores the user's original input verbatim.
        let undo_snapshot = self.composer_snapshot(target);
        let raw_draft = match explicit_draft {
            Some(arg) => {
                *self.draft_mut(target) = crate::view::mention::draft_from(self, &arg);
                self.draft_pastes_mut(target).clear();
                self.slash.close();
                self.mention.close();
                arg
            }
            None => {
                let expanded = crate::compose::with_pastes(&crate::view::mention::wire(self.draft(target)), self.draft_pastes(target));
                if let Some(arg) = parse_better_input(&expanded) {
                    let clean = arg.to_owned();
                    *self.draft_mut(target) = crate::view::mention::draft_from(self, &clean);
                    self.draft_pastes_mut(target).clear();
                    self.slash.close();
                    self.mention.close();
                    clean
                } else {
                    if expanded.trim().is_empty() {
                        self.toast("Type a prompt to improve (⇧⌘P) · or /better to deepen the current task");
                        return;
                    }
                    expanded
                }
            }
        };
        self.launch_improve(slug, key, target, raw_draft, undo_snapshot);
    }

    fn launch_improve(
        &mut self,
        slug: String,
        key: Target,
        target: crate::compose::Target,
        raw_draft: String,
        undo_snapshot: ImproveSnapshot,
    ) {
        let draft_at_start = self.composer_snapshot(target);
        let slip = ImproveSlip {
            original: raw_draft.clone(),
            draft_at_start,
            undo_snapshot,
            phase: loom_core::improve::ImprovePhase::Running {
                phase: loom_core::improve::phase_words(0, false).to_owned(),
                elapsed_secs: 0,
                tool_count: 0,
                receipts: Vec::new(),
            },
            apply: ImproveApply::Pending,
            disclosure: ImproveDisclosure { findings: true, diff: false },
        };
        self.views.entry(slug.clone()).or_default().improves.insert(key.clone(), slip);
        self.send(Command::ImprovePrompt { slug, op: loom_core::hub::ImproveOp::Run { target: key, draft: raw_draft } });
    }

    /// Retry a failed prompt improvement without mutating the composer's draft or paste chips.
    /// Uses the current composer draft when non-empty (preserving post-failure edits), else the stored original.
    pub fn retry_improve(&mut self, target: crate::compose::Target) {
        let (Some(slug), Some(key)) = (self.current.clone(), self.improve_hub_target(target)) else { return };
        if self.project().is_some_and(|p| p.status != ProjectStatus::Active) {
            self.toast("Paused: resume the project to improve prompts");
            return;
        }
        if target == crate::compose::Target::Thread
            && self.open_thread.as_deref().and_then(|tid| self.thread(tid)).is_some_and(ThreadMeta::read_only)
        {
            return;
        }
        let Some((orig, prev_start, prev_undo)) = self.improve_slip(target).map(|i| (i.original.clone(), i.draft_at_start.clone(), i.undo_snapshot.clone())) else { return };
        let current_snap = self.composer_snapshot(target);
        let expanded = crate::compose::with_pastes(&current_snap.text, &current_snap.pastes);
        let current = parse_better_input(&expanded).unwrap_or(&expanded).trim();
        let raw_draft = if current.is_empty() { orig } else { current.to_owned() };
        let undo_snapshot = if current_snap == prev_start { prev_undo } else { current_snap };
        self.launch_improve(slug, key, target, raw_draft, undo_snapshot);
    }

    /// Cancel (if running) and dismiss `target`'s Depth Slip without discarding the composer draft.
    pub fn dismiss_improve(&mut self, target: crate::compose::Target) {
        let (Some(slug), Some(key)) = (self.current.clone(), self.improve_hub_target(target)) else { return };
        let was_running = self.views.get(&slug).and_then(|v| v.improves.get(&key)).is_some_and(ImproveSlip::is_running);
        if let Some(v) = self.views.get_mut(&slug) {
            v.improves.remove(&key);
        }
        if was_running {
            self.send(Command::ImprovePrompt { slug, op: loom_core::hub::ImproveOp::Cancel { target: key } });
        }
    }

    /// Restore the exact original draft (text and paste chips) verbatim and dismiss the Depth Slip.
    pub fn undo_improve(&mut self, target: crate::compose::Target) {
        let (Some(slug), Some(key)) = (self.current.clone(), self.improve_hub_target(target)) else { return };
        let Some(snap) = self.views.get_mut(&slug).and_then(|v| v.improves.remove(&key)).map(|s| s.undo_snapshot) else { return };
        *self.draft_mut(target) = crate::view::mention::draft_from(self, &snap.text);
        *self.draft_pastes_mut(target) = snap.pastes;
        self.slash.close();
        self.mention.close();
        self.toast("Restored original draft");
    }

    /// Replace the composer draft with the improved prompt (after no-clobber), keeping Undo to the prior draft + pastes.
    pub fn apply_improve_replace(&mut self, target: crate::compose::Target) {
        let (Some(slug), Some(key)) = (self.current.clone(), self.improve_hub_target(target)) else { return };
        let Some(improved) = self.views.get(&slug).and_then(|v| v.improves.get(&key)).and_then(|s| match &s.phase {
            loom_core::improve::ImprovePhase::Ready { improved, .. } => Some(improved.clone()),
            loom_core::improve::ImprovePhase::Running { .. } | loom_core::improve::ImprovePhase::Failed { .. } | loom_core::improve::ImprovePhase::Cleared => None,
        }) else { return };
        let prev = self.composer_snapshot(target);
        let prev_expanded = crate::compose::with_pastes(&prev.text, &prev.pastes);
        *self.draft_mut(target) = crate::view::mention::draft_from(self, &improved);
        self.draft_pastes_mut(target).clear();
        self.slash.close();
        self.mention.close();
        if let Some(slip) = self.views.get_mut(&slug).and_then(|v| v.improves.get_mut(&key)) {
            slip.original = prev_expanded;
            slip.undo_snapshot = prev;
            slip.apply = ImproveApply::AppliedInPlace;
        }
        self.toast("Replaced draft with improved prompt");
    }

    /// Append the improved prompt to the user's current composer draft (after no-clobber), keeping Undo + pastes.
    pub fn apply_improve_append(&mut self, target: crate::compose::Target) {
        let (Some(slug), Some(key)) = (self.current.clone(), self.improve_hub_target(target)) else { return };
        let Some(improved) = self.views.get(&slug).and_then(|v| v.improves.get(&key)).and_then(|s| match &s.phase {
            loom_core::improve::ImprovePhase::Ready { improved, .. } => Some(improved.clone()),
            loom_core::improve::ImprovePhase::Running { .. } | loom_core::improve::ImprovePhase::Failed { .. } | loom_core::improve::ImprovePhase::Cleared => None,
        }) else { return };
        let prev = self.composer_snapshot(target);
        let prev_expanded = crate::compose::with_pastes(&prev.text, &prev.pastes);
        let merged = if prev.text.trim().is_empty() { improved } else { format!("{}\n\n{improved}", prev.text.trim_end()) };
        *self.draft_mut(target) = crate::view::mention::draft_from(self, &merged);
        self.slash.close();
        self.mention.close();
        if let Some(slip) = self.views.get_mut(&slug).and_then(|v| v.improves.get_mut(&key)) {
            slip.original = prev_expanded;
            slip.undo_snapshot = prev;
            slip.apply = ImproveApply::AppliedInPlace;
        }
        self.toast("Appended improved prompt");
    }

    pub fn toggle_improve_findings(&mut self, target: crate::compose::Target) {
        let (Some(slug), Some(key)) = (self.current.clone(), self.improve_hub_target(target)) else { return };
        if let Some(slip) = self.views.get_mut(&slug).and_then(|v| v.improves.get_mut(&key)) {
            slip.disclosure.findings = !slip.disclosure.findings;
        }
    }

    pub fn toggle_improve_diff(&mut self, target: crate::compose::Target) {
        let (Some(slug), Some(key)) = (self.current.clone(), self.improve_hub_target(target)) else { return };
        if let Some(slip) = self.views.get_mut(&slug).and_then(|v| v.improves.get_mut(&key)) {
            slip.disclosure.diff = !slip.disclosure.diff;
        }
    }

    /// Draw a message at once and hand it to the hub. A hub that cannot take it puts everything
    /// back in the composer on the same frame.
    fn post(&mut self, mut pending: PendingSend, cmd: Command) {
        let (slug, tid) = (pending.slug.clone(), pending.tid.clone());
        pending.seq = self.next_seq();
        pending.at = self.clock;
        self.pending_sends.push(pending);
        self.redraw_pending(&slug, tid.as_deref());
        if !self.dispatch(cmd) {
            let at = self.pending_sends.len() - 1;
            self.refused(at);
        }
    }

    fn next_seq(&mut self) -> u64 {
        self.press_seq += 1;
        self.press_seq
    }

    /// The hub refused the pending send at `at`: its bubble goes, and the composer it came from
    /// gets its words, images, paste chips and citations back (before anything typed since).
    fn refused(&mut self, at: usize) {
        let p = self.pending_sends.remove(at);
        self.redraw_pending(&p.slug, p.tid.as_deref());
        fn join(old: &str, now: &str) -> String {
            if now.trim().is_empty() { old.to_owned() } else if old.trim().is_empty() { now.to_owned() } else { format!("{old}\n{now}") }
        }
        match &p.tid {
            None => {
                let text = join(&p.draft.text, &crate::view::mention::wire(&self.draft));
                self.draft = crate::view::mention::draft_from(self, &text);
                self.draft_images.splice(0..0, p.draft.images);
                self.draft_pastes.splice(0..0, p.draft.pastes);
                self.conv_notes.splice(0..0, p.notes);
            }
            Some(tid) => {
                let key = (p.slug.clone(), tid.clone());
                if self.thread_draft_for.as_ref() == Some(&key) {
                    let text = join(&p.draft.text, &crate::view::mention::wire(&self.thread_draft));
                    self.thread_draft = crate::view::mention::draft_from(self, &text);
                    self.thread_draft_images.splice(0..0, p.draft.images);
                    self.thread_draft_pastes.splice(0..0, p.draft.pastes);
                } else {
                    let st = self.thread_drafts.entry(key).or_insert_with(|| crate::compose::DraftStash { text: String::new(), images: Vec::new(), pastes: Vec::new() });
                    st.text = join(&p.draft.text, &st.text);
                    st.images.splice(0..0, p.draft.images);
                    st.pastes.splice(0..0, p.draft.pastes);
                }
                if self.current.as_deref() == Some(p.slug.as_str()) {
                    self.thread_notes.entry(tid.clone()).or_default().splice(0..0, p.notes);
                }
            }
        }
    }

    /// Put the pending sends of one conversation (`tid: None`) or one transcript back at its end,
    /// after the hub's own entries, and drop those the hub has written since.
    fn redraw_pending(&mut self, slug: &str, tid: Option<&str>) {
        let mine: Vec<String> = self.pending_sends.iter().filter(|p| p.slug == slug && p.tid.as_deref() == tid).map(|p| p.text.clone()).collect();
        let now = self.now();
        let v = self.views.entry(slug.to_owned()).or_default();
        match tid {
            None => {
                if mine.is_empty() && !v.conv.iter().any(is_local_entry) {
                    return;
                }
                v.conv.retain(|e| !is_local_entry(e));
                let next = v.conv.iter().map(|e| e.n).max().unwrap_or(0) + 1;
                for (i, text) in mine.into_iter().enumerate() {
                    v.conv.push(ConvEntry { n: next + i as u64, ts: now, body: ConvBody::Local { text } });
                }
            }
            Some(tid) => {
                let items = v.transcripts.entry(tid.to_owned()).or_default();
                if mine.is_empty() && !items.iter().any(is_local_item) {
                    return;
                }
                items.retain(|i| !is_local_item(i));
                let next = items.iter().map(|i| i.n).max().unwrap_or(0) + 1;
                for (i, text) in mine.into_iter().enumerate() {
                    items.push(TranscriptItem { n: next + i as u64, ts: now, body: Item::Local { text } });
                }
            }
        }
    }

    /// The hub wrote (or queued) one of the pending sends of a conversation or transcript: the
    /// oldest pending one with these words is settled.
    fn settle_pending(&mut self, slug: &str, tid: Option<&str>, text: &str) -> bool {
        let text = text.trim();
        match self.pending_sends.iter().position(|p| p.slug == slug && p.tid.as_deref() == tid && p.text == text) {
            Some(at) => {
                self.pending_sends.remove(at);
                true
            }
            None => false,
        }
    }

    /// After the hub changed a conversation or transcript: settle the pending sends it now
    /// holds (a user message with the same words, newer than the ones on screen when it was
    /// sent; or a question answered in those words), and draw the rest at its end again.
    fn reconcile(&mut self, slug: &str, tid: Option<&str>, fresh: Vec<(String, bool)>) {
        if !self.pending_sends.iter().any(|p| p.slug == slug && p.tid.as_deref() == tid) {
            return;
        }
        for (text, contains) in fresh {
            if contains {
                // A question answered in the user's words: its text holds what was sent.
                if let Some(at) = self.pending_sends.iter().position(|p| p.slug == slug && p.tid.as_deref() == tid && !p.text.is_empty() && text.contains(&p.text)) {
                    self.pending_sends.remove(at);
                }
            } else {
                self.settle_pending(slug, tid, &text);
            }
        }
        self.redraw_pending(slug, tid);
    }

    /// Merge pressed on Review or Right Rail: the button reads "Merging…" and is locked on this
    /// frame, before the hub answers. A second press while one is in flight does nothing.
    pub fn press_merge(&mut self, slug: &str, tid: &str, target: loom_core::hub::MergeTarget) {
        if self.merge_pending(slug, tid) {
            return;
        }
        let state = self.views.get(slug).and_then(|v| v.threads.iter().find(|t| t.id == tid)).map_or_else(|| StateKind::Idle.into(), |t| t.state.clone());
        self.merge_press = Some(MergePress { slug: slug.to_owned(), tid: tid.to_owned(), state, at: self.clock });
        self.send(Command::Merge { slug: slug.to_owned(), tid: tid.to_owned(), target });
    }

    /// Push local `<base>` to `origin/<base>` (strictly fast-forward; never forces).
    pub fn press_push_base(&mut self, slug: &str, repo: Option<String>) {
        let v = self.views.entry(slug.to_owned()).or_default();
        if v.push_base == PushBaseState::InFlight {
            return;
        }
        v.push_base = PushBaseState::InFlight;
        v.push_base_error = None;
        self.send(Command::PushBase { slug: slug.to_owned(), repo });
    }

    /// Approve or dismiss a gated remote op (`push`, `merge_pr`, `land`, `sync_base`).
    pub fn press_respond_remote(&mut self, slug: &str, op_id: &str, approve: bool) {
        self.send(Command::RespondRemote { slug: slug.to_owned(), op_id: op_id.to_owned(), approve });
    }

    /// Approve (`Some(trust_pair)`) or cancel (`None`) a pending cross-project query or action card.
    pub fn press_respond_project_query(&mut self, slug: &str, query_id: &str, decision: Option<bool>) {
        self.project_query_trust.remove(query_id);
        let (approve, trust_pair) = decision.map_or((false, false), |t| (true, t));
        let nav = approve.then(|| {
            let q = self.views.get(slug)?.project_queries.iter().find(|x| x.id == query_id)?;
            let loom_core::model::ProjectQueryAction::OpenThreadInProject { tid, .. } = q.action.as_ref()? else { return None; };
            let ok = |sl: &str| self.projects.iter().find(|p| p.slug == sl).is_some_and(|p| p.status != loom_core::model::ProjectStatus::Archived && p.effective_cross_project_policy() != loom_core::model::CrossProjectPolicy::Off);
            (ok(slug) && ok(&q.to_slug)).then(|| (q.to_slug.clone(), tid.clone()))
        }).flatten();
        if self.hub.is_none()
            && let Some(q) = self.views.get_mut(slug).and_then(|v| v.project_queries.iter_mut().find(|x| x.id == query_id))
            && q.status == loom_core::model::ProjectQueryStatus::Pending
        {
            q.status = if !approve { loom_core::model::ProjectQueryStatus::Cancelled } else if q.action.is_some() { loom_core::model::ProjectQueryStatus::Done } else { loom_core::model::ProjectQueryStatus::Running };
        }
        self.send(Command::ProjectQuery { slug: slug.to_owned(), op: loom_core::hub::ProjectQueryOp::Respond { query_id: query_id.to_owned(), approve, trust_pair } });
        if let Some((to_slug, tid)) = nav { self.select_project(&to_slug); self.open_thread(&tid); }
    }
    pub fn start_coord_reply(&mut self, target: CoordReplyTarget) { self.coord_reply = Some(target); }
    pub fn clear_coord_reply(&mut self) { self.coord_reply = None; }
    /// Quote Coordinator message `n` into the composer (routing `project_query_done` to its exact query).
    pub fn reply_to_conv_entry(&mut self, n: u64) {
        let Some(v) = self.view() else { return };
        let Some(e) = v.conv.iter().find(|e| e.n == n) else { return };
        let ConvBody::Coordinator { text: said, .. } = &e.body else { return };
        let raw_quote = said.split_whitespace().collect::<Vec<_>>().join(" ");
        let quote = loom_core::coordinator::envelope::scrub_thread_ids(&crate::view::mention::with_titles(&v.threads, &raw_quote), |_| None);
        let target = if let Some(q) = v.project_queries.iter().find(|p| p.direction == loom_core::model::ProjectQueryDirection::Outgoing && p.synthesized_entry == Some(n)) {
            CoordReplyTarget { target_slug: Some(q.to_slug.clone()), target_name: q.to_name.clone(), target_icon: q.to_icon.clone(), reply_to: Some(q.id.clone()), quote }
        } else {
            CoordReplyTarget { target_slug: None, target_name: "Coordinator".into(), target_icon: String::new(), reply_to: None, quote }
        };
        self.coord_reply = Some(target);
    }
    /// Switch to `slug` and open remote thread `tid` in one click.
    pub fn open_remote_thread(&mut self, slug: &str, tid: &str) {
        if !slug.is_empty() && !tid.is_empty() { self.select_project(slug); self.open_thread(tid); }
    }

    /// Open Project Settings › Workflow for `slug` (used by blocked cross-project cards).
    pub fn open_project_workflow_settings(&mut self, slug: &str) {
        if !slug.is_empty() && self.projects.iter().any(|p| p.slug == slug) {
            self.select_project(slug);
        }
        self.settings_tab = SettingsTab::Workflow;
        self.open_project_settings();
    }

    /// Apply a project's cross-project messaging policy (with immediate local reflection).
    pub fn set_cross_project_policy(&mut self, slug: &str, policy: loom_core::model::CrossProjectPolicy) {
        if let Some(p) = self.projects.iter_mut().find(|p| p.slug == slug) {
            p.cross_project_policy = Some(policy);
        }
        self.send(Command::UpdateProject { slug: slug.to_owned(), edit: loom_core::hub::ProjectEdit::CrossProjectPolicy(policy) });
        self.mark_saved("settings-cross-project-policy");
    }

    /// 1-click revoke a trusted cross-project query pair with an Undo toast.
    pub fn revoke_trusted_pair(&mut self, owner_slug: &str, from_slug: &str, to_slug: &str, from_name: &str, to_name: &str) {
        let Some(prev) = self.projects.iter().find(|p| p.slug == owner_slug).map(|p| p.trusted_query_pairs.clone()) else { return };
        let next: Vec<_> = prev.iter().filter(|x| !(x.from == from_slug && x.to == to_slug)).cloned().collect();
        if next.len() == prev.len() { return; }
        if let Some(p) = self.projects.iter_mut().find(|p| p.slug == owner_slug) {
            p.trusted_query_pairs = next.clone();
        }
        self.send(Command::UpdateProject { slug: owner_slug.to_owned(), edit: loom_core::hub::ProjectEdit::TrustedQueryPairs(next) });
        self.toast_combined_undo(
            format!("Revoked {from_name} → {to_name}"),
            Command::UpdateProject { slug: owner_slug.to_owned(), edit: loom_core::hub::ProjectEdit::TrustedQueryPairs(prev.clone()) },
            LocalUndo::RestoreTrustedPairs { slug: owner_slug.to_owned(), pairs: prev },
        );
    }

    /// Open or refresh the in-place Land preview for a Ready to land thread.
    pub fn press_preview_land(&mut self, slug: &str, tid: &str) {
        self.send(Command::PreviewLand { slug: slug.to_owned(), tid: tid.to_owned() });
    }

    /// Mark a Draft PR ready for review (gated on thread done + all safeguards settled).
    pub fn press_mark_pr_ready(&mut self, slug: &str, tid: &str) {
        self.send(Command::Pr { slug: slug.to_owned(), op: loom_core::hub::PrOp::MarkReady { tid: tid.to_owned() } });
    }

    /// Confirm `Move <base> to origin…` after all four D7 safety checks pass.
    pub fn press_move_base_to_origin(&mut self, slug: &str, repo: &str, expected_local: &str, expected_remote: &str) {
        if let Some(v) = self.views.get_mut(slug) {
            v.move_base_confirm = None;
        }
        self.send(Command::MoveBaseToOrigin {
            slug: slug.to_owned(),
            repo: repo.to_owned(),
            expected_local: expected_local.to_owned(),
            expected_remote: expected_remote.to_owned(),
        });
    }

    /// Merge was pressed for this project's thread and the hub has not answered yet.
    pub fn merge_pending(&self, slug: &str, tid: &str) -> bool {
        self.merge_press.as_ref().is_some_and(|m| m.slug == slug && m.tid == tid && self.clock - m.at < MERGE_PRESS_SECS)
    }

    /// A permission or question card was answered by a press: it settles on this frame (its
    /// buttons go, a line says what was sent) until the hub records the answer.
    pub fn answer_card(&mut self, req: &str, said: impl Into<String>, cmd: Command) {
        let question = matches!(cmd, Command::AnswerQuestion { .. } | Command::AnswerDecision { .. } | Command::Decision { .. });
        let press = CardPress { said: said.into(), question, seq: self.next_seq(), at: self.clock };
        self.answering.insert(req.to_owned(), press);
        self.send(cmd);
    }

    /// What the press on this card said, while the hub has not recorded it.
    pub fn answering(&self, req: &str) -> Option<&str> {
        self.answering
            .get(req)
            .filter(|p| self.clock - p.at < MERGE_PRESS_SECS && self.writes.error(&format!("perm:{req}")).is_none())
            .map(|p| p.said.as_str())
    }

    /// A toast from the hub that refuses something shown at once puts that one back: the oldest
    /// pending message (or pressed question card) it can be about, and a pressed Merge for a
    /// toast about merging. Any other toast leaves them alone; the timeouts in
    /// [`UiState::expire_presses`] catch a refusal no toast names.
    fn on_refusal(&mut self, text: &str) {
        if let Some(r) = refusal(text) {
            let send = self
                .pending_sends
                .iter()
                .enumerate()
                .filter(|(_, p)| match &r {
                    Refusal::Project => true,
                    Refusal::Thread | Refusal::Question => p.tid.is_some(),
                })
                .min_by_key(|(_, p)| p.seq)
                .map(|(i, p)| (i, p.seq));
            let card = matches!(r, Refusal::Question | Refusal::Project).then(|| self.answering.iter().filter(|(_, p)| p.question).min_by_key(|(_, p)| p.seq).map(|(req, p)| (req.clone(), p.seq))).flatten();
            match (send, card) {
                (Some((_, a)), Some((req, b))) if b < a => {
                    self.answering.remove(&req);
                }
                (Some((i, _)), _) => self.refused(i),
                (None, Some((req, _))) => {
                    self.answering.remove(&req);
                }
                (None, None) => {}
            }
        }
        if is_merge_refusal(text) {
            self.merge_press = None;
        }
    }

    /// What the hub never answered goes back after a while: a message still "Sending…" returns
    /// to its composer (before anything typed since), and a pressed Merge or card is live again.
    /// Returns whether anything changed and when to look again.
    pub fn expire_presses(&mut self) -> (bool, Option<f64>) {
        let clock = self.clock;
        let mut changed = false;
        // Newest first: each goes back before the composer's text, so the oldest ends up first.
        for i in (0..self.pending_sends.len()).rev() {
            if clock - self.pending_sends[i].at >= SEND_SETTLE_SECS {
                self.refused(i);
                changed = true;
            }
        }
        if self.merge_press.as_ref().is_some_and(|m| clock - m.at >= MERGE_PRESS_SECS) {
            self.merge_press = None;
            changed = true;
        }
        let before = self.answering.len();
        self.answering.retain(|_, p| clock - p.at < MERGE_PRESS_SECS);
        changed |= self.answering.len() != before;
        let next = self
            .pending_sends
            .iter()
            .map(|p| p.at + SEND_SETTLE_SECS)
            .chain(self.merge_press.iter().map(|m| m.at + MERGE_PRESS_SECS))
            .chain(self.answering.values().map(|p| p.at + MERGE_PRESS_SECS))
            .reduce(f64::min);
        (changed, next)
    }

    /// Open the Review page for a thread at once: the header, Back and a loading line show on
    /// this frame, and the hub's diff fills it in (`UiEvent::Review`).
    fn begin_review(&mut self, tid: &str) {
        if self.review.as_ref().is_some_and(|r| r.tid == tid) {
            return;
        }
        self.review = Some(Review { tid: tid.to_owned(), ..Review::default() });
        self.review_load = ReviewLoad::Loading;
        self.comment_draft = None;
        self.nit_edit = None;
        self.writes.clear("nit-edit");
        let wrap = self.diff.wrap();
        self.diff = DiffState::new(Vec::new());
        self.diff.set_wrap(wrap);
    }

    /// The notes waiting in a composer.
    pub fn notes(&self, target: &Target) -> &[loom_core::comments::ProseNote] {
        match target {
            Target::Coordinator => &self.conv_notes,
            Target::Thread(tid) => self.thread_notes.get(tid).map(Vec::as_slice).unwrap_or(&[]),
        }
    }

    fn notes_mut(&mut self, target: &Target) -> &mut Vec<loom_core::comments::ProseNote> {
        match target {
            Target::Coordinator => &mut self.conv_notes,
            Target::Thread(tid) => self.thread_notes.entry(tid.clone()).or_default(),
        }
    }

    /// A selection in agent prose settled (`quote`, empty when it cleared): show the Cite chip
    /// over it, or hide it. Only state changes; focus and the selection stay as they are.
    pub fn select_for_cite(&mut self, target: Target, anchor_key: String, quote: &str) {
        let quote = quote.trim();
        self.cite_chip = (!quote.is_empty()).then(|| CiteChip { target, anchor_key, quote: quote.to_owned() });
    }

    /// Hide the Cite chip (a drag started, or Escape).
    pub fn hide_cite_chip(&mut self) {
        self.cite_chip = None;
    }

    /// The Cite chip was pressed: open the Cite popover on its quote, under its message, and
    /// only now move focus to the commentary field. Commentary typed for the same message
    /// stays.
    pub fn open_cite(&mut self, tx: &mut rune::Tx) {
        let Some(c) = self.cite_chip.take() else { return };
        match &mut self.cite {
            Some(d) if d.target == c.target && d.anchor_key == c.anchor_key => d.quote = c.quote,
            _ => self.cite = Some(CiteDraft { target: c.target, anchor_key: c.anchor_key, quote: c.quote, note: TextEdit::new("") }),
        }
        tx.focus_when_shown("cite-input", false);
    }

    /// Add the popover's citation (with its commentary, if any) to its composer and close it.
    /// The selection it came from is done with, so it clears (a new selection shows the chip).
    pub fn add_citation(&mut self, tx: &mut rune::Tx) {
        let Some(d) = self.cite.take() else { return };
        self.note_seq += 1;
        let note = loom_core::comments::ProseNote { id: self.note_seq, quote: d.quote, note: d.note.text.trim().to_owned() };
        self.notes_mut(&d.target).push(note);
        self.cite_chip = None;
        tx.clear_text_selection();
    }

    pub fn cancel_cite(&mut self) {
        self.cite = None;
    }

    pub fn remove_note(&mut self, target: &Target, id: u64) {
        self.notes_mut(target).retain(|n| n.id != id);
        if let Target::Thread(tid) = target
            && self.thread_notes.get(tid).is_some_and(Vec::is_empty)
        {
            self.thread_notes.remove(tid);
        }
    }

    /// The last saved value of a settings text field, as the field shows it.
    pub fn saved_setting(&self, f: SettingField) -> Option<String> {
        let p = self.project()?;
        Some(match f {
            SettingField::Name => p.name.clone(),
            SettingField::Goal => p.goal.clone(),
            SettingField::Instructions => self.view().map(|v| v.instructions.clone()).unwrap_or_default(),
            SettingField::Setup(i) => p.repos.get(i)?.setup_cmd.clone(),
            SettingField::Env => env_text(&p.env),
            SettingField::PreTool => p.pre_tool.clone().unwrap_or_default(),
            SettingField::PermGuardrail => p.permission_policy.guardrail_note.clone(),
            SettingField::Memory => {
                let file = self.memory_file.as_deref()?;
                self.view()?.memory_files.iter().find(|(f, _)| f == file).map(|(_, t)| t.clone())?
            }
            SettingField::RoutingRules => self.view().map(|v| v.routing.rules.clone()).unwrap_or_default(),
        })
    }

    fn setting_edit(&mut self, f: SettingField) -> &mut TextEdit {
        match f {
            SettingField::Name => &mut self.name_edit,
            SettingField::Goal => &mut self.goal_edit,
            SettingField::Instructions => &mut self.instr_edit,
            SettingField::Setup(i) => {
                let (name, saved) = self.project().and_then(|p| p.repos.get(i)).map(|r| (r.name.clone(), r.setup_cmd.clone())).unwrap_or_default();
                self.setup_edit(&name, &saved)
            }
            SettingField::Env => &mut self.env_edit,
            SettingField::PreTool => &mut self.pre_tool_edit,
            SettingField::PermGuardrail => &mut self.perm_guardrail_edit,
            SettingField::Memory => &mut self.memory_edit,
            SettingField::RoutingRules => &mut self.routing_rules_edit,
        }
    }

    /// The setup command draft of repository `name`, started from its saved value.
    pub fn setup_edit(&mut self, name: &str, saved: &str) -> &mut TextEdit {
        self.setup_edits.entry(name.to_owned()).or_insert_with(|| TextEdit::new(saved))
    }

    /// The element key of a settings field; its "Saved" mark is `settings-saved:<key>`.
    pub fn setting_key(&self, f: SettingField) -> String {
        match f {
            SettingField::Setup(i) => setup_key(self.project().and_then(|p| p.repos.get(i)).map_or("", |r| r.name.as_str())),
            SettingField::Name
            | SettingField::Goal
            | SettingField::Instructions
            | SettingField::Env
            | SettingField::PreTool
            | SettingField::PermGuardrail
            | SettingField::Memory
            | SettingField::RoutingRules => f.key().to_owned(),
        }
    }

    /// Whether a settings text field differs from its saved value (whitespace at the ends of a
    /// one-line value does not count: it is trimmed when saved).
    pub fn setting_dirty(&self, f: SettingField) -> bool {
        let Some(saved) = self.saved_setting(f) else { return false };
        let now = match f {
            SettingField::Name => &self.name_edit.text,
            SettingField::Goal => &self.goal_edit.text,
            SettingField::Instructions => &self.instr_edit.text,
            SettingField::Setup(i) => match self.project().and_then(|p| p.repos.get(i)).and_then(|r| self.setup_edits.get(&r.name)) {
                Some(e) => &e.text,
                None => return false,
            },
            SettingField::Env => &self.env_edit.text,
            SettingField::PreTool => &self.pre_tool_edit.text,
            SettingField::PermGuardrail => &self.perm_guardrail_edit.text,
            SettingField::Memory => &self.memory_edit.text,
            SettingField::RoutingRules => &self.routing_rules_edit.text,
        };
        match f {
            SettingField::Instructions | SettingField::Memory | SettingField::RoutingRules => *now != saved,
            SettingField::Name | SettingField::Goal | SettingField::Setup(_) | SettingField::Env | SettingField::PreTool | SettingField::PermGuardrail => {
                now.trim() != saved.trim()
            }
        }
    }

    /// Show "Saved" beside the setting with this key for a moment.
    pub fn mark_saved(&mut self, key: &str) {
        self.settings_saved = Some((key.to_owned(), self.clock + SAVED_MARK_SECS));
    }

    /// Whether the "Saved" mark of this setting is showing. Never over a write that failed.
    pub fn saved_shown(&self, key: &str) -> bool {
        self.settings_saved.as_ref().is_some_and(|(k, due)| k == key && *due > self.clock) && self.writes.error(setting_write_key(key)).is_none()
    }

    /// Commit a settings text field: send what changed to the hub and say "Saved". A value the
    /// hub would refuse (an empty name, instructions past the limit) is not sent: an empty name
    /// goes back to the saved one, over-long instructions stay as typed beside their error.
    pub fn commit_setting(&mut self, f: SettingField) {
        if !self.setting_dirty(f) {
            return;
        }
        let Some(slug) = self.current.clone() else { return };
        let Some(p) = self.project().cloned() else { return };
        let patch = |edit: ProjectEdit| Command::UpdateProject { slug: slug.clone(), edit };
        let cmd = match f {
            SettingField::Name => {
                let name = self.name_edit.text.trim().to_owned();
                if name.is_empty() {
                    self.restore_setting(f);
                    return;
                }
                patch(ProjectEdit::Name(name))
            }
            SettingField::Goal => patch(ProjectEdit::Goal(self.goal_edit.text.trim().to_owned())),
            SettingField::Instructions => {
                if self.instr_edit.text.chars().count() > INSTRUCTIONS_LIMIT {
                    return;
                }
                Command::SaveInstructions { slug: slug.clone(), text: self.instr_edit.text.clone() }
            }
            SettingField::Setup(i) => {
                let mut repos = p.repos.clone();
                let Some(r) = repos.get_mut(i) else { return };
                r.setup_cmd = self.setup_edits.get(&r.name).map(|e| e.text.trim().to_owned()).unwrap_or_default();
                patch(ProjectEdit::Repos(repos))
            }
            SettingField::Env => {
                let env = parse_env(&self.env_edit.text);
                // The field shows what was stored: one KEY=VALUE per line.
                self.env_edit = TextEdit::new(env_text(&env));
                patch(ProjectEdit::Env(env))
            }
            SettingField::PreTool => {
                // A path the hub would refuse stays as typed, with the reason under it. Empty
                // turns the script off.
                let path = self.pre_tool_edit.text.trim().to_owned();
                if !path.is_empty()
                    && let Err(e) = loom_core::model::check_pre_tool(&path)
                {
                    self.writes.record_error(SettingField::PreTool.key(), e);
                    return;
                }
                self.pre_tool_edit = TextEdit::new(path.clone());
                patch(ProjectEdit::PreTool(path))
            }
            SettingField::PermGuardrail => patch(self.commit_perm_guardrail()),
            SettingField::Memory => { let Some(file) = self.memory_file.clone() else { return }; self.dirty.memory = false; Command::Memory { slug: slug.clone(), op: loom_core::hub::MemoryOp::SaveFile { file, text: self.memory_edit.text.clone() } } }
            SettingField::RoutingRules => { self.dirty.routing_rules = false; Command::Routing { slug: slug.clone(), op: loom_core::routing::RoutingOp::SaveRules(self.routing_rules_edit.text.clone()) } }
        };
        self.send(cmd);
        let key = self.setting_key(f);
        self.mark_saved(&key);
    }

    fn commit_perm_guardrail(&mut self) -> ProjectEdit {
        let note = self.perm_guardrail_edit.text.trim().to_owned();
        self.perm_guardrail_edit = TextEdit::new(note.clone());
        let mut pol = self.project().map(|p| p.permission_policy.clone()).unwrap_or_default();
        pol.guardrail_note = note;
        ProjectEdit::PermissionPolicy(pol)
    }

    /// Escape in a settings text field: put back the last saved value. False when there was
    /// nothing to put back (Escape then does what it does elsewhere: leaves the page).
    pub fn restore_setting(&mut self, f: SettingField) -> bool {
        if !self.setting_dirty(f) {
            return false;
        }
        let Some(saved) = self.saved_setting(f) else { return false };
        *self.setting_edit(f) = TextEdit::new(saved);
        if f == SettingField::PreTool {
            self.writes.clear(f.key());
        }
        if f == SettingField::Memory {
            self.dirty.memory = false;
        }
        if f == SettingField::RoutingRules {
            self.dirty.routing_rules = false;
        }
        true
    }

    /// Leaving the Settings page commits every field still being edited (a field removed from
    /// the view while focused gets no blur).
    pub fn leave_settings(&mut self) {
        for f in SettingField::ALL {
            self.commit_setting(f);
        }
        self.commit_setups();
        // The next visit starts from what is saved then: kept drafts would undo changes made since.
        // Text that was refused stays, to be corrected (`update_projects` keeps the rest fresh).
        let path = self.pre_tool_edit.text.trim();
        let refused = self.instr_edit.text.chars().count() > INSTRUCTIONS_LIMIT || (!path.is_empty() && loom_core::model::check_pre_tool(path).is_err());
        if !refused {
            self.instr_loaded_for = None;
        }
        self.writes.clear_prefix("settings-");
        self.screen = Screen::Main;
    }

    /// Commit every repository's changed setup command in one patch: one patch per repository
    /// would each start from the same saved list, and the last would undo the others.
    fn commit_setups(&mut self) {
        let (Some(slug), Some(p)) = (self.current.clone(), self.project().cloned()) else { return };
        let dirty: Vec<usize> = (0..p.repos.len()).filter(|i| self.setting_dirty(SettingField::Setup(*i))).collect();
        if dirty.is_empty() {
            return;
        }
        let mut repos = p.repos.clone();
        for &i in &dirty {
            repos[i].setup_cmd = self.setup_edits.get(&repos[i].name).map(|e| e.text.trim().to_owned()).unwrap_or_default();
        }
        self.send(Command::UpdateProject { slug, edit: ProjectEdit::Repos(repos) });
    }

    /// The saved value of a Loom Settings text field, as the field shows it.
    pub fn saved_loom_field(&self, f: LoomField) -> String {
        let c = self.app_settings.as_ref().map(|a| a.cfg.clone()).unwrap_or_default();
        match f {
            LoomField::Instructions => c.instructions,
            LoomField::Env => env_text(&c.env),
        }
    }

    fn loom_field_edit(&mut self, f: LoomField) -> &mut TextEdit {
        match f {
            LoomField::Instructions => &mut self.app_instr_edit,
            LoomField::Env => &mut self.app_env_edit,
        }
    }

    pub fn loom_field_dirty(&self, f: LoomField) -> bool {
        let saved = self.saved_loom_field(f);
        match f {
            LoomField::Instructions => self.app_instr_edit.text != saved,
            LoomField::Env => self.app_env_edit.text.trim() != saved.trim(),
        }
    }

    /// Commit a Loom Settings text field (blur, Cmd+Enter, leaving the page). Instructions past
    /// the limit stay as typed beside their error and are not sent.
    pub fn commit_loom_field(&mut self, f: LoomField) {
        if !self.loom_field_dirty(f) {
            return;
        }
        let patch = match f {
            LoomField::Instructions => {
                if self.app_instr_edit.text.chars().count() > INSTRUCTIONS_LIMIT {
                    return;
                }
                ConfigEdit::Instructions(self.app_instr_edit.text.clone())
            }
            LoomField::Env => {
                let env = parse_env(&self.app_env_edit.text);
                self.app_env_edit = TextEdit::new(env_text(&env));
                ConfigEdit::Env(env)
            }
        };
        // Shown at once, so the Project Settings notes agree before the hub answers.
        if let Some(a) = self.app_settings.as_mut() {
            patch.apply_to(&mut a.cfg);
        }
        self.send(Command::UpdateConfig(patch));
        self.mark_saved(f.key());
    }

    /// Escape in a Loom Settings text field: put back the saved value. False with nothing to undo.
    pub fn restore_loom_field(&mut self, f: LoomField) -> bool {
        if !self.loom_field_dirty(f) {
            return false;
        }
        let saved = self.saved_loom_field(f);
        *self.loom_field_edit(f) = TextEdit::new(saved);
        true
    }

    /// Change the Project Settings tab and record the surface open.
    pub fn set_settings_tab(&mut self, tab: SettingsTab) {
        if self.settings_tab != tab {
            self.settings_tab = tab;
            self.record_surface_open(tab.surface_key());
        }
    }

    /// Change the Loom Settings tab, reading what it shows afresh.
    pub fn set_loom_tab(&mut self, tab: LoomTab) {
        let changed = self.loom_tab != tab;
        self.loom_tab = tab;
        if changed {
            self.record_surface_open(tab.surface_key());
        }
        self.load_loom_tab();
    }

    /// General probes `loomctl`; Advanced asks the hub for fresh usage totals.
    fn load_loom_tab(&mut self) {
        match self.loom_tab {
            LoomTab::General => crate::cli_install::refresh_async(self),
            LoomTab::Advanced => {
                self.send(Command::LoadUsageAll);
                crate::totbuild::refresh_async(self);
            }
            LoomTab::Agents => {}
        }
    }

    /// Threads working now in all active projects, and in how many projects.
    pub fn running_now(&self) -> (usize, usize) {
        let mut threads = 0;
        let mut projects = 0;
        for p in &self.projects {
            let n = self.views.get(&p.slug).map_or(0, |v| v.threads.iter().filter(|t| matches!(t.display_state(), DisplayState::Working | DisplayState::Merging)).count());
            if n > 0 {
                threads += n;
                projects += 1;
            }
        }
        (threads, projects)
    }

    /// Whether to draw dark: the Loom Settings appearance against what macOS uses now.
    pub fn dark(&self, system_dark: bool) -> bool {
        self.app_settings.as_ref().map_or(Appearance::System, |a| a.cfg.appearance).is_dark(system_dark)
    }

    /// Reading density from Loom Settings > General (Comfortable by default).
    pub fn density(&self) -> loom_core::model::Density {
        self.app_settings.as_ref().map_or(loom_core::model::Density::Comfortable, |a| a.cfg.density)
    }

    /// Open Project Settings (Cmd+;), when a project is open. Leaving Loom Settings commits
    /// nothing: every control on it applies at once.
    pub fn open_project_settings(&mut self) {
        if self.project().is_none() {
            return;
        }
        self.load_settings_drafts();
        self.screen = Screen::Settings;
        self.record_surface_open(self.settings_tab.surface_key());
    }

    /// Open Loom Settings (Cmd+,), with or without a project. Back returns to the page it
    /// opened from; from Project Settings that commits the project's open fields first.
    pub fn open_loom_settings(&mut self) {
        match self.screen {
            Screen::LoomSettings => return,
            Screen::Settings => {
                self.leave_settings();
                self.loom_back = Screen::Main;
            }
            other @ (Screen::Main | Screen::Review) => self.loom_back = other,
        }
        self.open_menu = None;
        // The Overview and Constellation are sheets over the main screen: they would cover the page.
        self.overview_open = false;
        self.close_constellation();
        self.screen = Screen::LoomSettings;
        self.record_surface_open(self.loom_tab.surface_key());
        self.load_loom_tab();
    }

    /// Open Loom Settings > Agents, where the Models list chooses what the model pickers show.
    pub fn open_model_settings(&mut self) {
        self.open_loom_settings();
        self.set_loom_tab(LoomTab::Agents);
    }

    /// Leave Loom Settings for the page it opened from (the main screen when that page is gone).
    pub fn leave_loom_settings(&mut self) {
        self.open_menu = None;
        for f in LoomField::ALL {
            self.commit_loom_field(f);
        }
        self.writes.clear_prefix("loom-settings-");
        self.screen = match self.loom_back {
            Screen::Review if self.review.is_some() => Screen::Review,
            Screen::Main | Screen::Settings | Screen::LoomSettings | Screen::Review => Screen::Main,
        };
    }

    /// Load the settings drafts from the current project (once per visit).
    pub fn load_settings_drafts(&mut self) {
        let Some(p) = self.project().cloned() else { return };
        if self.instr_loaded_for.as_deref() == Some(p.slug.as_str()) {
            return;
        }
        let instructions = self.view().map(|v| v.instructions.clone()).unwrap_or_default();
        let routing_rules = self.view().map(|v| v.routing.rules.clone()).unwrap_or_default();
        self.instr_edit = TextEdit::new(instructions);
        self.routing_rules_edit = TextEdit::new(routing_rules);
        self.dirty.routing_rules = false;
        self.name_edit = TextEdit::new(p.name.clone());
        self.goal_edit = TextEdit::new(p.goal.clone());
        self.env_edit = TextEdit::new(env_text(&p.env));
        self.pre_tool_edit = TextEdit::new(p.pre_tool.clone().unwrap_or_default());
        self.perm_guardrail_edit = TextEdit::new(p.permission_policy.guardrail_note.clone());
        self.setup_edits = p.repos.iter().map(|r| (r.name.clone(), TextEdit::new(r.setup_cmd.clone()))).collect();
        self.instr_loaded_for = Some(p.slug);
    }

    /// Apply one hub event. Returns whether anything visible changed.
    pub fn apply(&mut self, ev: UiEvent) -> bool {
        match ev {
            UiEvent::UiPrefs(prefs) => self.apply_ui_prefs(prefs),
            UiEvent::Projects { active, archived, activity, flags } => self.apply_projects(active, archived, activity, flags),
            UiEvent::Providers(p) => self.apply_providers(p),
            UiEvent::Project(p) => self.apply_project(p),
            UiEvent::ProjectOpened { slug } => self.apply_project_opened(slug),
            UiEvent::DeleteBlocked { slug, failures } => self.apply_delete_blocked(slug, failures),
            UiEvent::ProjectGone { slug } => self.apply_project_gone(slug),
            UiEvent::Conversation { slug, entries } => self.apply_conversation(slug, entries),
            UiEvent::ConvEntry { slug, entry } => self.apply_conv_entry(slug, entry),
            UiEvent::CoordState { slug, busy, stream, stuck, running, status } => self.apply_coord_state(slug, (busy, running, stuck), stream, status),
            UiEvent::BtwState { slug, busy, question, answer, error } => self.apply_btw_state(slug, busy, question, answer, error),
            UiEvent::ImproveState { slug, target, original, state } => self.apply_improve_state(slug, target, original, state),
            UiEvent::Threads { slug, threads } => self.apply_threads(slug, threads),
            UiEvent::Activity { slug, items } => self.views.entry(slug).or_default().activity = items,
            UiEvent::Stalls { slug, items } => self.views.entry(slug).or_default().stalls = items.into_iter().map(|st| (st.tid.clone(), st)).collect(),
            UiEvent::AppSettings(a) => self.apply_app_settings(a),
            UiEvent::UsageAll { rows, total, windows } => { self.usage_all = Some((rows, total)); self.usage_windows = windows; }
            UiEvent::Idle(_) => {}
            UiEvent::Checkpoints { slug, tid, items, files_note, turn_changes } => { self.views.entry(slug).or_default().checkpoints.insert(tid, CheckpointList { items, files_note, turn_changes }); }
            UiEvent::PromptSnapshot { slug, tid, snapshot } => self.apply_prompt_snapshot(slug, tid, snapshot),
            UiEvent::RevertBlocked { slug, tid, text, changed } => { self.disclosures.revert_details = false; self.views.entry(slug).or_default().revert_blocked = Some(RevertBlock { tid, text, changed }); }
            UiEvent::CoordQueue { slug, items } => self.apply_coord_queue(slug, items),
            UiEvent::PrProgress { slug, tid, progress } => self.apply_pr_progress(slug, tid, progress),
            UiEvent::BaseSynced { .. } | UiEvent::BaseAhead { .. } | UiEvent::LandQueue { .. } | UiEvent::BasePushed { .. } | UiEvent::BaseMoved { .. } => self.apply_git_event(ev),
            UiEvent::RemoteOps { slug, ops } => self.views.entry(slug).or_default().remote_ops = ops,
            UiEvent::ProjectQueries { slug, queries } => self.views.entry(slug).or_default().project_queries = queries,
            UiEvent::ThreadNote { slug, tid, text } => self.apply_thread_note(slug, tid, text),
            UiEvent::CoordOutcome { slug, text } => self.views.entry(slug).or_default().outcome = Some((text, self.clock + crate::strip::OUTCOME_SECS)),
            UiEvent::Transcript { slug, tid, items } => self.apply_transcript(slug, tid, items),
            UiEvent::TranscriptItem { slug, tid, item } => self.apply_transcript_item(slug, tid, item),
            UiEvent::ThreadStream { slug, tid, text } => self.apply_thread_stream(slug, tid, text),
            UiEvent::Library { slug, items, clashes } => self.apply_library(slug, items, clashes),
            UiEvent::Memory { slug, index, files, history, lint } => self.apply_memory(slug, index, files, history, lint),
            UiEvent::Plan { slug, text, meta, applied_op } => self.apply_plan(slug, text, meta, applied_op),
            UiEvent::PlanGoalProposal { slug, proposal, pending } => self.apply_plan_goal_proposal(slug, proposal, pending),
            UiEvent::PlanScanState { slug, pending } => self.views.entry(slug).or_default().plan_ops.scanning = pending,
            UiEvent::ProactiveIdeas { slug, mode, pending, signals, ideas, starters, error } => self.apply_constellation_event(slug, mode, pending, signals, ideas, starters, error),
            UiEvent::PlanUndo { slug, label, prev, revision } => self.plan_undo = Some(PlanUndo { label, slug, prev, op_id: 0, confirmed_revision: Some(revision) }),
            UiEvent::Instructions { slug, text } => self.apply_instructions(slug, text),
            ev @ (UiEvent::Usage { .. } | UiEvent::Routing { .. } | UiEvent::Friction { .. } | UiEvent::Principles { .. } | UiEvent::PrincipleDocSaved { .. } | UiEvent::PrinciplesUndo { .. } | UiEvent::Diagnostics { .. } | UiEvent::DiagnosticApplied { .. }) => self.apply_principles_and_diag_event(ev),
            UiEvent::Review { slug, tid, diff, blocker, merge_cmd, modified_tests, declared_writes, verification } => self.apply_review(ReviewEvent { slug, tid, diff, blocker, merge_cmd, modified_tests, declared_writes, verification }),
            UiEvent::Comments { slug, tid, items } => { self.views.entry(slug).or_default().comments.insert(tid, items); self.sync_annotations(); }
            UiEvent::Checks { slug, tid, items } => { self.views.entry(slug).or_default().checks.insert(tid, items); }
            UiEvent::AdvisorReview { slug, tid, record } => self.apply_advisor_review(slug, tid, record),
            UiEvent::WriteError { .. } | UiEvent::WriteOk { .. } | UiEvent::Schedules { .. } => self.apply_aux_event(ev),
            UiEvent::HubLocked { home, holder_pid } => { self.hub = None; self.confirm = Some(Confirm::HubLocked { home, holder_pid }); }
            UiEvent::DecisionResolved { slug, from_tid, pivot_to, spawned } => self.apply_decision_resolved(&slug, &from_tid, pivot_to.as_deref(), &spawned),
            UiEvent::MessageSearch { slug, seq, query, hits, fallback_note } => return self.apply_message_search(slug, seq, query, hits, fallback_note),
            UiEvent::Toast(text) => { self.on_refusal(&text); self.toast(text); }
            UiEvent::Notify { slug, kind, title, body } => crate::bridge::notify(self, &slug, kind, &title, &body),
            UiEvent::Attention { slug } => if !(self.current.as_deref() == Some(slug.as_str()) && self.queue_visible()) { self.views.entry(slug).or_default().attention = true; },
        }
        true
    }

    #[expect(clippy::wildcard_enum_match_arm, reason = "exhaustively narrowed in UiState::apply")]
    fn apply_aux_event(&mut self, ev: UiEvent) {
        match ev {
            UiEvent::WriteError { key, message } => self.apply_write_error(key, message),
            UiEvent::WriteOk { key } => self.apply_write_ok(key),
            UiEvent::Schedules { slug, schedules } => { self.views.entry(slug).or_default().schedules = schedules; }
            _ => {}
        }
    }

    #[expect(clippy::wildcard_enum_match_arm, reason = "exhaustively narrowed in UiState::apply")]
    fn apply_principles_and_diag_event(&mut self, ev: UiEvent) {
        match ev {
            UiEvent::Usage { slug, rows } => self.views.entry(slug).or_default().usage = rows,
            UiEvent::Routing { slug, view } => self.apply_routing(slug, view),
            UiEvent::Friction { slug, entries } => self.apply_friction(slug, entries),
            UiEvent::Principles { slug, entries, digest_bytes, digest_preview } => {
                let v = self.views.entry(slug).or_default();
                v.principles = entries;
                v.principles_digest_bytes = digest_bytes;
                v.principles_digest_preview = digest_preview;
            }
            UiEvent::PrincipleDocSaved { ok, error, .. } => {
                if ok {
                    self.principles_ui.draft = PrincipleDraftState::Closed;
                    self.principles_ui.draft_title.clear();
                    self.principles_ui.draft_file.clear();
                    self.principles_ui.draft_body.clear();
                } else {
                    // Safeguard #18: keep the draft form open and preserve every typed field on failure.
                    let msg = error.unwrap_or_else(|| "Could not save principle.".to_owned());
                    self.principles_ui.draft = PrincipleDraftState::Failed(msg);
                }
            }
            UiEvent::PrinciplesUndo { slug, label, entry, index, doc_content } => {
                self.toast_undo(label, Command::Principles { slug, op: loom_core::principles::PrinciplesOp::RestoreRemoved { entry, index, doc_content } });
            }
            UiEvent::Diagnostics { slug, by_thread } => {
                self.views.entry(slug).or_default().diagnostics = by_thread;
            }
            UiEvent::DiagnosticApplied { slug, tid, toast, undo, restore_friction, already_applied, .. } => {
                if already_applied && restore_friction.is_none() {
                    self.toast(toast);
                } else {
                    let undo_op = if already_applied {
                        loom_core::diagnostics::DiagnosticUndo::None
                    } else {
                        undo
                    };
                    self.toast_undo(toast, Command::Diagnostic { slug, op: loom_core::diagnostics::DiagnosticOp::Undo { tid, undo: Box::new(undo_op), restore_friction } });
                }
            }
            _ => {}
        }
    }

    #[expect(clippy::wildcard_enum_match_arm, reason = "exhaustively narrowed in UiState::apply")]
    fn apply_git_event(&mut self, ev: UiEvent) {
        match ev {
            UiEvent::BaseSynced { slug, results } => self.apply_base_synced(slug, results),
            UiEvent::BaseAhead { slug, repos } => self.apply_base_ahead(slug, repos),
            UiEvent::LandQueue { slug, plan } => self.views.entry(slug).or_default().land_queue = plan,
            UiEvent::BasePushed { slug, results } => self.apply_base_pushed(slug, results),
            UiEvent::BaseMoved { slug, repo, outcome } => self.apply_base_moved(slug, repo, outcome),
            _ => {}
        }
    }

    #[expect(clippy::too_many_arguments, reason = "applies all fields of UiEvent::ProactiveIdeas atomically into ConstellationPhase")]
    fn apply_constellation_event(&mut self, slug: String, mode: loom_core::ideas::SynthMode, pending: bool, signals: Vec<loom_core::ideas::ProjectSignal>, ideas: Option<Vec<ProactiveIdea>>, starters: Vec<loom_core::ideas::StarterSpark>, error: Option<String>) {
        let st = &mut self.views.entry(slug).or_default().constellation;
        if pending {
            Self::apply_constellation_pending(st, mode, signals);
            return;
        }
        if let Some(msg) = error {
            st.unseen_arrival = None;
            let keep = if !signals.is_empty() { signals } else { match st.phase.take() { Some(ConstellationPhase::Ready { signals, .. } | ConstellationPhase::Synthesizing { signals, .. } | ConstellationPhase::Error { signals, .. }) => signals, _ => Vec::new() } };
            st.phase = Some(ConstellationPhase::Error { signals: keep, message: msg, retry: mode });
            return;
        }
        let incoming = ideas.unwrap_or_default();
        if incoming.is_empty()
            && !starters.is_empty()
            && matches!(mode, loom_core::ideas::SynthMode::Default)
            && !matches!(st.phase, Some(ConstellationPhase::Ready { .. }))
        {
            st.phase = Some(ConstellationPhase::ColdStart { starters });
            return;
        }
        if let Some(msg) = Self::apply_constellation_ready(st, &mode, signals, incoming) {
            self.toast(msg);
        }
    }

    fn apply_constellation_pending(st: &mut ConstellationState, mode: loom_core::ideas::SynthMode, signals: Vec<loom_core::ideas::ProjectSignal>) {
        st.unseen_arrival = None;
        if let Some(ConstellationPhase::Ready { signals: cur_sigs, in_flight, .. }) = &mut st.phase {
            if !signals.is_empty() { *cur_sigs = signals; }
            *in_flight = Some(match &mode {
                loom_core::ideas::SynthMode::WeaveCrossover(pair) => InFlightOp::Weaving(pair.clone()),
                loom_core::ideas::SynthMode::RemixIdea(seed) => InFlightOp::Remixing(seed.clone()),
                loom_core::ideas::SynthMode::Steered(q) => InFlightOp::Steering(q.clone()),
                loom_core::ideas::SynthMode::Default => InFlightOp::Refreshing,
            });
        } else {
            st.phase = Some(ConstellationPhase::Synthesizing { signals, mode });
        }
    }

    fn record_arrival_or_toast(st: &mut ConstellationState, kind: ConstellationArrivalKind, idea_id: String, title: String, open_toast: Option<&'static str>) -> Option<&'static str> {
        if st.open {
            open_toast
        } else {
            st.unseen_arrival = Some(ConstellationArrival { kind, idea_id, title });
            None
        }
    }

    fn apply_constellation_ready(st: &mut ConstellationState, mode: &loom_core::ideas::SynthMode, signals: Vec<loom_core::ideas::ProjectSignal>, incoming: Vec<ProactiveIdea>) -> Option<&'static str> {
        match (mode, &mut st.phase) {
            (loom_core::ideas::SynthMode::WeaveCrossover(_), Some(ConstellationPhase::Ready { signals: cur_sigs, ideas: cur_ideas, focus_idea_id, weave_pick, in_flight, .. })) => {
                *in_flight = None;
                weave_pick.clear();
                if !signals.is_empty() { *cur_sigs = signals; }
                let Some(mut woven) = incoming.into_iter().next() else {
                    return st.open.then_some("No new crossover strand found — try another signal pair");
                };
                woven.id = format!("woven-{}", cur_ideas.len() + 1);
                woven.is_woven = true;
                let (new_id, new_title) = (woven.id.clone(), woven.title.clone());
                cur_ideas.retain(|i| !i.is_woven);
                let keep = loom_core::ideas::MAX_IDEAS.saturating_sub(1);
                if cur_ideas.len() > keep { cur_ideas.drain(keep..); }
                cur_ideas.insert(0, woven);
                *focus_idea_id = new_id.clone();
                st.lens_filter = None;
                Self::record_arrival_or_toast(st, ConstellationArrivalKind::Woven, new_id, new_title, Some("Wove crossover strand"))
            }
            (loom_core::ideas::SynthMode::RemixIdea(_), Some(ConstellationPhase::Ready { signals: cur_sigs, ideas: cur_ideas, focus_idea_id, in_flight, .. })) => {
                *in_flight = None;
                if !signals.is_empty() { *cur_sigs = signals; }
                let Some(mut remixed) = incoming.into_iter().next() else {
                    return st.open.then_some("No new remix angle found — try steering a focus");
                };
                let new_title = remixed.title.clone();
                let target_id = if let Some(pos) = cur_ideas.iter().position(|i| i.id == *focus_idea_id) {
                    remixed.id = cur_ideas[pos].id.clone();
                    cur_ideas[pos] = remixed;
                    cur_ideas[pos].id.clone()
                } else {
                    *focus_idea_id = remixed.id.clone();
                    cur_ideas.insert(0, remixed);
                    focus_idea_id.clone()
                };
                Self::record_arrival_or_toast(st, ConstellationArrivalKind::Remixed, target_id, new_title, Some("Remixed strand angle"))
            }
            _ => {
                let first = incoming.first().map(|i| (i.id.clone(), i.title.clone()));
                let focus_idea_id = first.as_ref().map(|(id, _)| id.clone()).unwrap_or_default();
                st.phase = Some(ConstellationPhase::Ready { signals, ideas: incoming, focus_idea_id, weave_pick: WeavePick::Empty, prompt_expanded: false, in_flight: None });
                st.lens_filter = None;
                if let Some((idea_id, title)) = first {
                    let kind = match mode {
                        loom_core::ideas::SynthMode::WeaveCrossover(_) => ConstellationArrivalKind::Woven,
                        loom_core::ideas::SynthMode::RemixIdea(_) => ConstellationArrivalKind::Remixed,
                        loom_core::ideas::SynthMode::Steered(_) => ConstellationArrivalKind::Steered,
                        loom_core::ideas::SynthMode::Default => ConstellationArrivalKind::Refreshed,
                    };
                    Self::record_arrival_or_toast(st, kind, idea_id, title, None);
                }
                None
            }
        }
    }

    fn apply_decision_resolved(&mut self, slug: &str, from_tid: &str, pivot_to: Option<&str>, spawned: &[String]) {
        let prefix = format!("decision:{slug}:{from_tid}:");
        self.decision_picks.retain(|k, _| !k.starts_with(&prefix));
        self.answering.retain(|k, _| !k.starts_with(&prefix));
        for child in spawned {
            self.decision_parents.insert(child.clone(), from_tid.to_owned());
        }
        if let Some(child) = pivot_to
            && self.current.as_deref() == Some(slug)
            && self.open_thread.as_deref() == Some(from_tid)
        {
            self.open_thread(child);
        }
    }

    fn apply_ui_prefs(&mut self, prefs: UiPrefs) {
        if prefs.sidebar_width >= self.sidebar.min_width() {
            self.sidebar = crate::rail::sidebar_pane().with_width(prefs.sidebar_width);
        }
        if prefs.inspector_width >= self.inspector.min_width() {
            self.inspector = crate::rail::rail_pane().with_width(prefs.inspector_width);
        }
        let mode = prefs.sidebar_mode.unwrap_or(if prefs.sidebar_open {
            loom_core::model::SidebarMode::Expanded
        } else {
            loom_core::model::SidebarMode::Hidden
        });
        self.set_sidebar_mode(mode);
        self.inspector.set_open(prefs.inspector_open);
        self.want_project = prefs.last_project.clone();
        self.startup.welcomed = prefs.welcomed;
        self.last_seen_whats_new = prefs.last_seen_whats_new.clone();
        let ctx = if self.harness.fixture || self.harness.suppress_auto_whats_new {
            crate::view::whats_new::LaunchContext::Headless
        } else {
            crate::view::whats_new::LaunchContext::Live { welcomed: self.startup.welcomed }
        };
        match crate::view::whats_new::should_show_on_launch(ctx, self.last_seen_whats_new.as_deref(), env!("CARGO_PKG_VERSION")) {
            crate::view::whats_new::LaunchAction::Show(_) => self.open_whats_new(),
            crate::view::whats_new::LaunchAction::StampSilent(key) => self.last_seen_whats_new = Some(key.to_owned()),
            crate::view::whats_new::LaunchAction::Silent => {}
        }
        self.plan_seen = prefs.plan_seen.clone();
        self.cards_seen = prefs.cards_seen.clone();
        self.pinned = prefs.pinned.clone();
        self.project_sort = prefs.project_sort;
        if prefs.terminal_height >= crate::theme::TERM_MIN {
            self.terminal.height = prefs.terminal_height;
        }
        self.terminal.open = prefs.terminal_open;
        self.terminal.option_as_alt = prefs.terminal_option_as_alt;
        self.strand_palette = StrandPalette::from_veridian(prefs.veridian_strand);
        self.surface_opens = prefs.surface_opens.clone();
        self.away_folded = prefs.away_folded.clone();
        self.tour_guide = if prefs.onboarding_phase2_dismissed { TourGuideVis::Dismissed } else { TourGuideVis::Shown };
        self.tour_completed = prefs.onboarding_phase2_completed.clone();
        self.frecency = loom_core::search::FrecencyTable { entries: prefs.palette_frecency.clone() };
        self.frecency_persisted = prefs.palette_frecency.clone();
        self.frecency_dirty_at = None;
        if self.draft.text.is_empty() && !prefs.drafts.coordinator.is_empty() {
            self.draft = TextEdit::new(prefs.drafts.coordinator.clone());
            let end = self.draft.text.len();
            self.draft.set_caret(end);
        }
        for (slug, threads) in &prefs.drafts.threads {
            for (tid, text) in threads {
                self.thread_drafts.entry((slug.clone(), tid.clone())).or_insert_with(|| crate::compose::DraftStash { text: text.clone(), images: Vec::new(), pastes: Vec::new() });
            }
        }
        self.saved_prefs = Some(prefs);
    }

    fn apply_projects(&mut self, active: Vec<Project>, archived: Vec<Project>, activity: std::collections::BTreeMap<String, i64>, flags: std::collections::BTreeMap<String, ConvFlags>) {
        let kept_tour = self.projects.iter().find(|p| p.is_tour).cloned();
        self.activity = activity.into_iter().collect();
        for (slug, f) in flags {
            self.views.entry(slug).or_default().flags = f;
        }
        self.update_projects(|projects| {
            *projects = active;
            if let Some(tp) = kept_tour && !projects.iter().any(|p| p.slug == tp.slug) {
                projects.insert(0, tp);
            }
        });
        self.archived = archived;
        for p in &self.projects {
            self.views.entry(p.slug.clone()).or_default();
        }
        if self.startup.create_phase != CreatePhase::Creating && !self.projects.is_empty() {
            self.startup.welcomed = true;
        }
        if self.current.as_ref().is_some_and(|c| !self.projects.iter().any(|p| &p.slug == c)) {
            self.current = None;
        }
        if self.current.is_none() {
            let wanted = self.want_project.take().filter(|w| self.projects.iter().any(|p| &p.slug == w));
            if let Some(open) = wanted.or_else(|| self.projects.first().map(|p| p.slug.clone())) {
                self.select_project(&open);
            }
        }
    }

    fn apply_providers(&mut self, p: Vec<Probe>) {
        self.probes = p;
        self.startup.probed = true;
        if self.onboarding.cli_step == OnboardingCliStep::WaitingTerminal {
            self.onboarding.cli_step = OnboardingCliStep::Default;
        }
    }

    fn apply_project(&mut self, p: Project) {
        self.views.entry(p.slug.clone()).or_default();
        self.update_projects(|projects| match projects.iter_mut().find(|x| x.slug == p.slug) {
            Some(x) => *x = p,
            None => projects.insert(0, p),
        });
    }

    /// Change the saved projects while Project Settings may be open. A field the user has not
    /// edited follows its new saved value: left as it was, it would count as an edit and undo the
    /// change on leaving.
    fn update_projects(&mut self, change: impl FnOnce(&mut Vec<Project>)) {
        let clean: Vec<SettingField> = SettingField::ALL.into_iter().filter(|f| !self.setting_dirty(*f)).collect();
        let repos = self.project().map(|p| p.repos.clone()).unwrap_or_default();
        let clean_setups: Vec<String> = repos.into_iter().enumerate().filter(|(i, _)| !self.setting_dirty(SettingField::Setup(*i))).map(|(_, r)| r.name).collect();
        change(&mut self.projects);
        if self.instr_loaded_for.is_none() || self.instr_loaded_for != self.current {
            return;
        }
        for f in clean {
            self.restore_setting(f);
        }
        let setups = self.project().map(|p| p.repos.iter().map(|r| r.name.clone()).collect::<Vec<_>>()).unwrap_or_default();
        for (i, _) in setups.iter().enumerate().filter(|(_, name)| clean_setups.contains(name)) {
            self.restore_setting(SettingField::Setup(i));
        }
    }

    fn apply_project_opened(&mut self, slug: String) {
        let was_creating = std::mem::replace(&mut self.startup.create_phase, CreatePhase::Idle) == CreatePhase::Creating;
        if let Some(pos) = self.pending_project_opens.iter().position(|s| s == &slug) {
            // A new project opens by itself, so that event is not the answer to `select_project`.
            if !was_creating {
                self.pending_project_opens.drain(..=pos);
            }
            // The user has gone on since: to another project, or into the feature tour.
            let elsewhere = !was_creating && !self.pending_project_opens.is_empty();
            if elsewhere || (self.is_tour_active() && !self.is_tour_slug(&slug)) {
                return;
            }
        }
        if was_creating && !self.startup.welcomed {
            self.startup.welcomed = true;
            if self.last_seen_whats_new.is_none() {
                self.last_seen_whats_new = Some(crate::view::whats_new::CURRENT_RELEASE.key.to_owned());
            }
            if !self.reduced_motion.get() {
                self.materialize = Some((slug.clone(), self.clock));
                self.named_home = Some(slug.clone());
            }
        }
        if self.current.as_deref() != Some(slug.as_str()) {
            if self.is_tour_active() && !self.is_tour_slug(&slug) {
                crate::view::tour::restore_real_state(self);
            }
            self.current = Some(slug);
            self.entry_seq += 1;
            self.fit_rail();
            self.open_thread = None;
            self.screen = Screen::Main;
            self.instr_loaded_for = None;
            self.entered_project();
        }
    }

    fn apply_project_gone(&mut self, slug: String) {
        crate::terminal::on_project_gone(self, &slug);
        self.views.remove(&slug);
        self.pinned.retain(|p| p != &slug);
        if self.project_menu.as_ref().is_some_and(|(p, _)| p == &slug) {
            self.project_menu = None;
        }
        if self.current.as_deref() == Some(slug.as_str()) {
            self.current = None;
            self.screen = Screen::Main;
            self.open_thread = None;
        }
        if self.projects.len() < 2 {
            self.queue.scope = crate::view::queue::QueueScope::ThisProject;
        }
    }

    fn apply_conversation(&mut self, slug: String, entries: Vec<ConvEntry>) {
        let v = self.views.entry(slug.clone()).or_default();
        let known = v.conv.iter().filter(|e| !is_local_entry(e)).map(|e| e.n).max().unwrap_or(0);
        let fresh = entries.iter().filter(|e| matches!(e.body, ConvBody::User { .. }) && e.n > known).map(|e| (e.text().to_owned(), false)).collect();
        v.conv = entries;
        self.reconcile(&slug, None, fresh);
    }

    fn apply_conv_entry(&mut self, slug: String, entry: ConvEntry) {
        let v = self.views.entry(slug.clone()).or_default();
        let fresh = if matches!(entry.body, ConvBody::User { .. }) { vec![(entry.text().to_owned(), false)] } else { Vec::new() };
        match v.conv.iter_mut().find(|e| e.n == entry.n && !is_local_entry(e)) {
            Some(e) => *e = entry,
            None => v.conv.push(entry),
        }
        self.reconcile(&slug, None, fresh);
    }

    fn apply_delete_blocked(&mut self, slug: String, failures: Vec<(String, String)>) {
        let name = self.projects.iter().find(|p| p.slug == slug).map_or_else(|| slug.clone(), |p| p.name.clone());
        self.confirm = Some(Confirm::DeleteBlocked { slug, name, failures });
    }

    fn apply_coord_state(&mut self, slug: String, state: (bool, Option<AgentChoice>, Option<String>), stream: String, status: Option<String>) {
        let (busy, running, stuck) = state;
        let paced = !self.harness.fixture && !self.reduced_motion.get();
        let v = self.views.entry(slug).or_default();
        if paced {
            v.stream_pace.track(&v.stream, &stream);
        } else {
            v.stream_pace.stop();
        }
        v.busy = busy;
        v.coord_running = running;
        v.coord_status = status;
        v.stream = stream;
        v.stuck = stuck;
    }

    fn apply_btw_state(&mut self, slug: String, busy: bool, question: String, answer: String, error: Option<String>) {
        let v = self.views.entry(slug).or_default();
        let folded = v.btw.as_ref().is_some_and(|b| b.folded && b.question == question);
        v.btw = if !busy && question.is_empty() && answer.is_empty() && error.is_none() {
            None
        } else {
            Some(BtwCard { busy, folded, question, answer, error })
        };
    }

    fn apply_improve_state(&mut self, slug: String, target: Target, original: String, state: loom_core::improve::ImprovePhase) {
        use loom_core::improve::ImprovePhase;
        if matches!(state, ImprovePhase::Cleared) {
            if let Some(v) = self.views.get_mut(&slug) {
                v.improves.remove(&target);
            }
            return;
        }
        let mounted = self.current.as_deref() == Some(slug.as_str())
            && match &target {
                Target::Coordinator => true,
                Target::Thread(tid) => self.thread_draft_for.as_ref().map(|(sl, t)| (sl.as_str(), t.as_str())) == Some((slug.as_str(), tid.as_str()))
                    || (self.thread_draft_for.is_none() && self.open_thread.as_deref() == Some(tid.as_str())),
            };
        let compose_target = match &target {
            Target::Coordinator => crate::compose::Target::Coordinator,
            Target::Thread(_) => crate::compose::Target::Thread,
        };
        let current_snap = mounted.then(|| self.composer_snapshot(compose_target));
        let fill_in_place = if let ImprovePhase::Ready { ref improved, .. } = state {
            let can_fill = mounted && self.views.get(&slug).and_then(|v| v.improves.get(&target)).is_some_and(|prev| {
                prev.apply != ImproveApply::NoClobber && current_snap.as_ref() == Some(&prev.draft_at_start)
            });
            can_fill.then(|| improved.clone())
        } else {
            None
        };
        if let Some(ref improved) = fill_in_place {
            *self.draft_mut(compose_target) = crate::view::mention::draft_from(self, improved);
            self.draft_pastes_mut(compose_target).clear();
            self.slash.close();
            self.mention.close();
        }
        let v = self.views.entry(slug).or_default();
        let prev = v.improves.get(&target);
        let orig_keep = if original.is_empty() { prev.map(|p| p.original.clone()).unwrap_or_default() } else { original };
        let fallback = || ImproveSnapshot { text: orig_keep.clone(), pastes: Vec::new() };
        let draft_at_start = prev.map(|p| p.draft_at_start.clone()).unwrap_or_else(fallback);
        let undo_snapshot = prev.map(|p| p.undo_snapshot.clone()).unwrap_or_else(|| draft_at_start.clone());
        let disclosure = prev.map(|p| p.disclosure).unwrap_or(ImproveDisclosure { findings: true, diff: false });
        let apply = match &state {
            ImprovePhase::Ready { .. } => if fill_in_place.is_some() { ImproveApply::AppliedInPlace } else { ImproveApply::NoClobber },
            ImprovePhase::Running { .. } => prev.map(|p| p.apply).unwrap_or(ImproveApply::Pending),
            ImprovePhase::Failed { .. } | ImprovePhase::Cleared => ImproveApply::Pending,
        };
        v.improves.insert(target, ImproveSlip { original: orig_keep, draft_at_start, undo_snapshot, phase: state, apply, disclosure });
    }

    fn detect_landing_pulse(&self, slug: &str, old: &[ThreadMeta], new: &[ThreadMeta]) -> Option<crate::scope::LandingPulse> {
        if self.screen != Screen::Main || self.current.as_deref() != Some(slug) || self.reduced_motion.get() || self.motion.force_reduced {
            return None;
        }
        let mut pulse = None;
        for t in new {
            if crate::view::review::merged(t) && old.iter().any(|o| o.id == t.id && !crate::view::review::merged(o)) {
                if self.open_thread.as_deref() == Some(t.id.as_str()) {
                    return Some(crate::scope::LandingPulse { slug: slug.to_owned(), tid: Some(t.id.clone()), started_at: self.clock });
                } else if self.open_thread.is_none() && pulse.is_none() {
                    pulse = Some(crate::scope::LandingPulse { slug: slug.to_owned(), tid: None, started_at: self.clock });
                }
            }
        }
        pulse
    }

    fn apply_threads(&mut self, slug: String, threads: Vec<ThreadMeta>) {
        let clock = self.clock;
        let old = self.views.get(&slug).map(|v| v.threads.as_slice()).unwrap_or(&[]);
        let landed_pulse = self.detect_landing_pulse(&slug, old, &threads);
        let v = self.views.entry(slug.clone()).or_default();
        let mut done = Vec::new();
        for t in &threads {
            let was_working = v.threads.iter().any(|old| old.id == t.id && old.state.kind() == StateKind::Working);
            let text = match &t.state {
                ThreadState::ReadyForReview { .. } => "finished: ready for review",
                ThreadState::Idle { why } if why.is_empty() => "finished",
                ThreadState::Queued { .. } | ThreadState::Idle { .. } | ThreadState::Stopped { .. } | ThreadState::Working | ThreadState::Landing | ThreadState::WaitingOnYou(_) | ThreadState::Failed { .. } | ThreadState::Resolved { .. } => continue,
            };
            if was_working {
                done.push(StripNote { slug: slug.clone(), tid: t.id.clone(), text: text.to_owned(), tone: crate::strip::Tone::Good, finished: true, whole: false, at: clock, until: clock + crate::strip::FINISHED_SECS });
            }
        }
        let first = v.threads_load == ThreadsLoad::Loaded && v.threads.is_empty() && !threads.is_empty();
        if let Some(m) = self.merge_press.as_ref().filter(|m| m.slug == slug)
            && threads.iter().find(|t| t.id == m.tid).is_none_or(|t| t.state != m.state)
        {
            self.merge_press = None;
        }
        let resolved_tids: Vec<String> = threads.iter().filter(|t| t.state.kind() == StateKind::Resolved).map(|t| t.id.clone()).collect();
        v.threads = threads;
        v.threads_load = ThreadsLoad::Loaded;
        if let Some(pulse) = landed_pulse {
            self.landing_pulse = Some(pulse);
        }
        for n in done {
            self.note(n);
        }
        if !resolved_tids.is_empty() {
            crate::terminal::handle_resolved_threads(self, &slug, &resolved_tids);
        }
        if self.current.as_deref() == Some(slug.as_str()) {
            if first {
                self.rail.first_thread(&mut self.inspector);
            }
            self.fit_rail();
        }
    }

    fn apply_app_settings(&mut self, a: loom_core::hub::AppSettings) {
        let old = self.app_settings.as_ref().map(|o| o.cfg.clone()).unwrap_or_default();
        if self.app_instr_edit.text == old.instructions {
            self.app_instr_edit = TextEdit::new(a.cfg.instructions.clone());
        }
        if self.app_env_edit.text.trim() == env_text(&old.env) {
            self.app_env_edit = TextEdit::new(env_text(&a.cfg.env));
        }
        self.app_settings = Some(a);
    }

    fn apply_prompt_snapshot(&mut self, slug: String, tid: String, snapshot: Option<loom_core::coordinator::prompt::PromptSnapshot>) {
        let map = &mut self.views.entry(slug).or_default().prompt_snapshots;
        match snapshot {
            Some(snap) => { map.insert(tid, snap); }
            None => { map.remove(&tid); }
        }
    }

    fn apply_coord_queue(&mut self, slug: String, items: Vec<HeldMessage>) {
        let fresh = items.iter().map(|h| (h.text.clone(), false)).collect();
        self.views.entry(slug.clone()).or_default().held = items;
        self.reconcile(&slug, None, fresh);
    }

    fn apply_pr_progress(&mut self, slug: String, tid: String, progress: loom_core::pr::PrProgress) {
        let map = &mut self.views.entry(slug).or_default().pr_progress;
        if matches!(progress, loom_core::pr::PrProgress::Idle) {
            map.remove(&tid);
        } else {
            map.insert(tid, progress);
        }
    }

    fn apply_base_synced(&mut self, slug: String, results: Vec<(String, loom_core::git::BaseSync)>) {
        let moved = results.iter().any(|(_, r)| matches!(r, loom_core::git::BaseSync::FastForwarded { .. }));
        if moved && self.screen == Screen::Review && self.current.as_deref() == Some(slug.as_str())
            && let Some(tid) = self.review.as_ref().map(|r| r.tid.clone())
        {
            self.send(Command::LoadReview { slug, tid });
        }
    }

    fn apply_base_ahead(&mut self, slug: String, repos: Vec<loom_core::git::BaseAhead>) {
        let v = self.views.entry(slug).or_default();
        if let Some((err_repo, _)) = &v.push_base_error && !repos.iter().any(|r| &r.repo == err_repo) {
            v.push_base_error = None;
        }
        v.base_ahead = repos;
    }

    fn apply_base_pushed(&mut self, slug: String, results: Vec<(String, loom_core::git::PushBaseOutcome)>) {
        let v = self.views.entry(slug).or_default();
        v.push_base = PushBaseState::Idle;
        v.push_base_error = results.iter().find_map(|(name, outcome)| match outcome {
            loom_core::git::PushBaseOutcome::NonFastForward { .. } | loom_core::git::PushBaseOutcome::Failed { .. } => Some((name.clone(), outcome.summary())),
            loom_core::git::PushBaseOutcome::Pushed { .. } | loom_core::git::PushBaseOutcome::UpToDate { .. } => None,
        });
    }

    fn apply_base_moved(&mut self, slug: String, repo: String, outcome: loom_core::git::MoveBaseOutcome) {
        self.views.entry(slug.clone()).or_default().move_base_confirm = None;
        if let loom_core::git::MoveBaseOutcome::Moved { base, to, backup_ref, .. } = outcome {
            self.toast_undo(
                format!("Moved local {base} to origin/{base}"),
                Command::RestoreBaseBackup { slug, repo, base, backup_ref, expected_current: to },
            );
        }
    }

    fn apply_thread_note(&mut self, slug: String, tid: String, text: String) {
        let clock = self.clock;
        let whole = text.starts_with("handed off ") || text.starts_with("started fresh ");
        self.note(StripNote { slug, tid, text, tone: crate::strip::Tone::Normal, finished: false, whole, at: clock, until: clock + crate::strip::NOTE_SECS });
    }

    fn index_decision_parents(&mut self, parent_tid: &str, items: &[TranscriptItem]) {
        for it in items {
            if let Item::Report(TurnReport { decision: Some(DecisionResolution::Chosen { spawned, .. }), .. }) = &it.body {
                for sp in spawned {
                    self.decision_parents.insert(sp.thread.clone(), parent_tid.to_owned());
                }
            }
        }
    }

    fn apply_transcript(&mut self, slug: String, tid: String, items: Vec<TranscriptItem>) {
        self.index_decision_parents(&tid, &items);
        let v = self.views.entry(slug.clone()).or_default();
        let known = v.transcripts.get(&tid).and_then(|xs| xs.iter().filter(|i| !is_local_item(i)).map(|i| i.n).max()).unwrap_or(0);
        let fresh = items.iter().filter_map(|i| sent_words(i).filter(|_| i.n > known || matches!(i.body, Item::Permission(_)))).collect();
        v.transcripts.insert(tid.clone(), items);
        if matches!(&self.pending_reveal, Some(PendingReveal::Thread { slug: rs, tid: rt, .. }) if rs == &slug && rt == &tid) {
            self.follow.thread = false;
        }
        self.reconcile(&slug, Some(&tid), fresh);
    }

    fn apply_transcript_item(&mut self, slug: String, tid: String, item: TranscriptItem) {
        self.index_decision_parents(&tid, std::slice::from_ref(&item));
        let fresh = sent_words(&item).into_iter().collect();
        if let Item::Permission(PermissionAsk { id, status, .. }) = &item.body && *status != ReqStatus::Open {
            self.answering.remove(id);
        }
        if let Item::Report(r) = &item.body && r.is_decided() {
            let prefix = crate::view::thread::decision_key(&slug, &tid, item.n);
            self.answering.retain(|k, _| k != &prefix && !k.starts_with(&format!("{prefix}:")));
        }
        let items = self.views.entry(slug.clone()).or_default().transcripts.entry(tid.clone()).or_default();
        match items.iter_mut().find(|i| i.n == item.n && !is_local_item(i)) {
            Some(i) => *i = item,
            None => items.push(item),
        }
        self.reconcile(&slug, Some(&tid), fresh);
    }

    fn apply_thread_stream(&mut self, slug: String, tid: String, text: String) {
        let paced = !self.harness.fixture && !self.reduced_motion.get();
        let v = self.views.entry(slug).or_default();
        let pace = v.stream_paces.entry(tid.clone()).or_default();
        if paced {
            pace.track(v.streams.get(&tid).map_or("", String::as_str), &text);
        } else {
            pace.stop();
        }
        v.streams.insert(tid, text);
    }

    fn apply_library(&mut self, slug: String, items: Vec<LibItem>, clashes: Vec<String>) {
        self.views.entry(slug).or_default().library = items;
        if !clashes.is_empty() {
            if let Some(Confirm::Replace { names, .. }) = &mut self.confirm {
                *names = clashes;
            } else {
                self.toast(format!("{} already in the library and not replaced.", loom_core::words::plural(clashes.len(), "file")));
            }
        } else if matches!(self.confirm, Some(Confirm::Replace { .. })) {
            self.confirm = None;
        }
    }

    fn apply_memory(&mut self, slug: String, index: String, files: Vec<(String, String)>, history: usize, lint: Option<Vec<loom_core::memory::MemoryLintFinding>>) {
        let v = self.views.entry(slug).or_default();
        v.memory_index = index;
        v.memory_files = files;
        v.memory_history = history;
        if let Some(lint) = lint {
            v.memory_lint = lint;
        }
        if let (Some(open), false) = (self.memory_file.clone(), self.dirty.memory)
            && let Some(text) = self.view().and_then(|v| v.memory_files.iter().find(|(f, _)| *f == open)).map(|(_, t)| t.clone())
            && text != self.memory_edit.text
        {
            self.memory_edit = TextEdit::new(text);
        }
    }

    fn apply_plan(&mut self, slug: String, text: String, meta: loom_core::plan::PlanMeta, applied_op: Option<u64>) {
        if let Some(u) = self.plan_undo.as_mut() && u.slug == slug {
            // An older revision is the hub answering an edit made before this one: its Undo stands.
            let shown = self.views.get(&slug).map_or(0, |v| v.plan_meta.revision);
            if applied_op == Some(u.op_id) {
                u.confirmed_revision = Some(meta.revision);
            } else if meta.revision >= shown {
                self.plan_undo = None;
            }
        }
        let v = self.views.entry(slug).or_default();
        if v.plan != text || v.plan_meta != meta || v.plan.is_empty() {
            v.plan_doc = loom_core::plan::PlanDocument::parse(&text);
            v.plan_outcomes = v.plan_doc.outcomes();
            v.plan = text;
            v.plan_meta = meta;
        }
    }

    fn apply_plan_goal_proposal(&mut self, slug: String, proposal: Option<String>, pending: bool) {
        let v = self.views.entry(slug).or_default();
        v.plan_ops.goal_refreshing = pending;
        if !pending {
            v.plan_goal_proposal = proposal;
        }
    }

    fn apply_instructions(&mut self, slug: String, text: String) {
        self.views.entry(slug.clone()).or_default().instructions = text.clone();
        if self.current.as_deref() == Some(slug.as_str()) && self.instr_loaded_for.is_some() && self.instr_edit.text != text {
            self.instr_edit = TextEdit::new(text);
        }
    }

    fn apply_routing(&mut self, slug: String, view: loom_core::routing::RoutingInspectorView) {
        let is_cur = self.current.as_deref() == Some(slug.as_str());
        let rules = view.rules.clone();
        self.views.entry(slug).or_default().routing = view;
        if is_cur && !self.dirty.routing_rules && self.routing_rules_edit.text != rules {
            self.routing_rules_edit = TextEdit::new(rules);
        }
    }

    fn apply_friction(&mut self, slug: String, entries: Vec<FrictionEntry>) {
        if entries.is_empty() && self.open_menu.as_deref() == Some(crate::view::overview::FRICTION_MENU) {
            self.open_menu = None;
        }
        self.views.entry(slug).or_default().friction = entries;
    }

    fn apply_review(&mut self, ev: ReviewEvent) {
        if self.current.as_deref() != Some(ev.slug.as_str()) {
            return;
        }
        let files = rune_kit::diff::parse(&ev.diff);
        let same = self.review.as_ref().filter(|r| r.tid == ev.tid);
        let keep_open = same.is_some_and(|r| r.sections.modified_tests_open);
        let had_failures = same.is_some_and(|r| !r.verification.failures.is_empty());
        let artifacts_open = match same {
            Some(prev) => prev.sections.artifacts_open || (!had_failures && !ev.verification.failures.is_empty()),
            None => !ev.verification.failures.is_empty(),
        };
        let expanded_failure = same.and_then(|r| r.expanded_failure).filter(|&i| i < ev.verification.failures.len());
        let (advisor_step, sent_findings) = match same {
            Some(prev) => (prev.advisor_step, prev.sent_findings.clone()),
            None => {
                self.comment_draft = None;
                self.nit_edit = None;
                self.writes.clear("nit-edit");
                (None, std::collections::HashSet::new())
            }
        };
        self.review = Some(Review {
            tid: ev.tid,
            empty: files.is_empty(),
            blocker: ev.blocker,
            merge_cmd: ev.merge_cmd,
            modified_tests: ev.modified_tests,
            declared_writes: ev.declared_writes,
            advisor_step,
            sent_findings,
            verification: ev.verification,
            sections: ReviewSections { modified_tests_open: keep_open, artifacts_open },
            expanded_failure,
        });
        self.review_load = ReviewLoad::Idle;
        self.apply_diff_files(files);
    }

    fn apply_advisor_review(&mut self, slug: String, tid: String, record: loom_core::advisor::AdvisorRecord) {
        let is_cur = self.current.as_deref() == Some(slug.as_str());
        let changed = {
            let v = self.views.entry(slug).or_default();
            let prev = v.advisors.get(&tid);
            let diff_run = prev.is_none_or(|p| p.head != record.head || p.started != record.started || p.findings.len() != record.findings.len());
            v.advisors.insert(tid.clone(), record);
            diff_run
        };
        if is_cur && changed && self.review.as_ref().is_some_and(|r| r.tid == tid) {
            if let Some(r) = &mut self.review {
                r.advisor_step = None;
                r.sent_findings.clear();
            }
            self.sync_annotations();
        }
    }

    fn apply_write_error(&mut self, key: String, message: String) {
        self.board.ticks.retain(|(_, k), _| k != &key);
        if let Some(req) = key.strip_prefix("perm:") {
            self.answering.remove(req);
        }
        if key == "nit-edit" && let Some(ne) = &mut self.nit_edit {
            ne.saving = false;
        }
        self.writes.record_error(key, message);
    }

    fn apply_write_ok(&mut self, key: String) {
        self.board.ticks.retain(|(_, k), _| k != &key);
        self.writes.clear(&key);
        if key == "nit-edit" {
            self.nit_edit = None;
            self.sync_annotations();
        }
    }

    fn apply_message_search(&mut self, slug: String, seq: u64, query: String, hits: Vec<loom_core::search::SearchHit>, fallback_note: Option<String>) -> bool {
        if seq != self.palette_search.seq || self.current.as_deref() != Some(slug.as_str()) || self.palette_query.text.trim() != query.trim() {
            return false;
        }
        self.palette_search.pending = false;
        self.palette_search.hits = hits;
        self.palette_search.fallback_note = fallback_note;
        self.palette_search.scroll_reset = true;
        self.palette_sel = 0;
        true
    }
}

struct ReviewEvent {
    slug: String,
    tid: String,
    diff: String,
    blocker: Option<String>,
    merge_cmd: String,
    modified_tests: Vec<String>,
    declared_writes: Vec<String>,
    verification: loom_core::artifacts::VerificationBundle,
}

/// How long the "Saved" mark stays beside a setting, in seconds.
pub const SAVED_MARK_SECS: f64 = 2.0;

/// A conversation entry the app drew itself while its message is being sent. It goes when the
/// hub's copy arrives, or back into the composer if the hub refuses it.
pub fn is_local_entry(e: &ConvEntry) -> bool {
    matches!(e.body, ConvBody::Local { .. })
}

/// A transcript item the app drew itself while its message is being sent.
pub fn is_local_item(i: &TranscriptItem) -> bool {
    matches!(i.body, Item::Local { .. })
}

/// The words a transcript item shows the hub took from the user: a user message (`false`: the
/// same words), or a question answered in their words (`true`: its text holds them).
fn sent_words(i: &TranscriptItem) -> Option<(String, bool)> {
    match &i.body {
        Item::User { text, .. } => Some((text.clone(), false)),
        Item::Permission(PermissionAsk { tool, status: ReqStatus::Answered, text, .. }) if tool == "AskUserQuestion" => Some((text.clone(), true)),
        Item::Assistant { .. }
        | Item::System { .. }
        | Item::Tool(_)
        | Item::Permission(_)
        | Item::Report(_)
        | Item::Handoff { .. }
        | Item::Local { .. }
        | Item::Unknown(_) => None,
    }
}

/// The hub's toasts that refuse a message or a question answer, so nothing was written and what
/// was shown at once goes back: `Hub::accepting`, `send_to_thread`, `send_thread_with`,
/// `answer_question` and `answer_decision`. The hub takes commands in order, so the refused one
/// is the oldest pending one it can be about.
pub fn refusal(text: &str) -> Option<Refusal> {
    if text.starts_with("This project is paused") || text.starts_with("This project is not available") {
        Some(Refusal::Project)
    } else if text == loom_core::hub::THREAD_GONE || text.starts_with("Not sent.") {
        Some(Refusal::Thread)
    } else if text.starts_with("Could not answer the question") || text.starts_with("That question is no longer open") || text.starts_with("That decision is no longer open") || text.starts_with("That staged follow-up is no longer pending") || text.starts_with("Could not start the staged follow-up") || text.starts_with("New threads are paused for release freeze") {
        Some(Refusal::Question)
    } else {
        None
    }
}

/// A toast that answers a pressed Merge without changing the thread (`Hub::merge`, `merge_pr`):
/// open checks, land order, a working or dirty thread, a draft or merged pull request, a failure.
pub fn is_merge_refusal(text: &str) -> bool {
    let t = text.to_lowercase();
    t.contains("merg") || t.contains("uncommitted changes") || t.contains("push to pr first")
}

/// The Settings text fields that save on blur and on Enter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingField {
    Name,
    Goal,
    Instructions,
    /// The setup command of the project's repository at this index.
    Setup(usize),
    Env,
    /// The `pre_tool` policy script path.
    PreTool,
    PermGuardrail,
    Memory,
    RoutingRules,
}

/// The element key of a repository's setup command field.
pub fn setup_key(repo: &str) -> String {
    format!("settings-repo-setup:{repo}")
}

impl SettingField {
    /// Every field but the repositories' setup commands (one per repository).
    pub const ALL: [SettingField; 8] = [SettingField::Name, SettingField::Goal, SettingField::Instructions, SettingField::Env, SettingField::PreTool, SettingField::PermGuardrail, SettingField::Memory, SettingField::RoutingRules];

    /// The field's element key; its "Saved" mark is `settings-saved:<key>`. A setup command's
    /// key names its repository: see [`UiState::setting_key`].
    pub fn key(self) -> &'static str {
        match self {
            SettingField::Name => "settings-name",
            SettingField::Goal => "settings-goal",
            SettingField::Instructions => "settings-instructions-input",
            SettingField::Setup(_) => "settings-repo-setup",
            SettingField::Env => "settings-env",
            SettingField::PreTool => "settings-pre-tool",
            SettingField::PermGuardrail => "settings-perm-guardrail",
            SettingField::Memory => "settings-memory-input",
            SettingField::RoutingRules => "settings-routing-rules",
        }
    }
}

/// The write key (`loom_core::hub::write_key`) a settings control's saves are reported under:
/// controls that change one project field together share it.
pub fn setting_write_key(control: &str) -> &str {
    match control {
        "settings-instructions-input" => "settings-instructions",
        "settings-memory-input" => "settings-memory",
        c if c.starts_with("settings-coord-") => "settings-coordinator",
        c if c.starts_with("settings-thread-") => "settings-threads",
        c if c.starts_with("settings-repo-") => "settings-repos",
        c => c,
    }
}

/// Environment variables as the field shows them: one KEY=VALUE per line.
/// A Loom Settings text field (committed like the Project Settings ones, but to `config.json`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoomField {
    Instructions,
    Env,
}

impl LoomField {
    pub const ALL: [LoomField; 2] = [LoomField::Instructions, LoomField::Env];
    /// The field's element key; its "Saved" mark is `settings-saved:<key>`.
    pub fn key(self) -> &'static str {
        match self {
            LoomField::Instructions => "loom-settings-instructions-input",
            LoomField::Env => "loom-settings-env",
        }
    }
}

/// One `KEY=VALUE` per line into a map: blank keys and lines without `=` are dropped.
pub fn parse_env(text: &str) -> std::collections::BTreeMap<String, String> {
    text.lines().filter_map(|l| l.trim().split_once('=')).filter(|(k, _)| !k.trim().is_empty()).map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned())).collect()
}

/// Active scope inside the global `⌘K` command palette.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PaletteScope {
    #[default]
    All,
    Messages,
}

/// Debounced, `seq`-fenced full-text `Messages` search state inside `⌘K`.
#[derive(Clone, Debug, Default)]
pub struct PaletteSearch {
    pub seq: u64,
    pub typed: (String, f64),
    pub dispatched_for: String,
    pub dispatched_slug: String,
    pub pending: bool,
    pub scroll_reset: bool,
    pub hits: Vec<loom_core::search::SearchHit>,
    pub fallback_note: Option<String>,
}

/// Deferred scroll reveal for a `⌘K` `Messages` jump whose target transcript is not yet loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PendingReveal {
    Conv { slug: String, entry_n: u64 },
    Thread { slug: String, tid: String, entry_n: u64 },
}

pub fn env_text(env: &std::collections::BTreeMap<String, String>) -> String {
    env.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::parse_better_input;

    #[test]
    fn parse_better_input_matches_bare_and_argument_forms_only() {
        assert_eq!(parse_better_input("/better"), Some(""));
        assert_eq!(parse_better_input("  /better   "), Some(""));
        assert_eq!(parse_better_input("/better make errors clearer"), Some("make errors clearer"));
        assert_eq!(parse_better_input("/better\nline two"), Some("line two"));
        assert_eq!(parse_better_input("/better-boomerang hi"), None);
        assert_eq!(parse_better_input("please /better this"), None);
        assert_eq!(parse_better_input("hello"), None);
    }
}
