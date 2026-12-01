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
//! - **Bounded fan-out**: report turns cannot start threads; a hard ceiling caps running workers.

mod away;
mod checkpoints;
mod comments;
mod coord;
mod maint;
mod pr;
mod handoff;
mod fanout;
mod import;
// ---- phase 3 lane A (Q1 handoff, Q2 fan-out, Q3 import): add above this line ----
// ----
mod library2;
// ---- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line ----
mod threads;

pub use away::{IdleProbe, system_idle};
use crate::coordinator::prompt::Event;
use crate::library::Library;
use crate::memory::Memory;
use crate::model::*;
use crate::store::{self, Store};
use loom_engine::{AgentEvent, Cancel, Decision, Probe, Provider, Session, TurnEnd};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How the user resolves the manual routing chooser (shown when the coordinator's envelope fails).
#[derive(Clone, Debug, PartialEq)]
pub enum Route {
    AnswerHere,
    NewThread,
    Existing(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum PermChoice {
    AllowOnce,
    AllowSession,
    Deny,
}

/// How a composer message is sent (Enter, Cmd+Enter, Option+Enter).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendMode {
    /// Idle: send. Turn running: steer it (inject the message into the current turn). Where a
    /// turn cannot be steered (the coordinator's one-shot, a provider without steering) this
    /// falls back to `Queue`, and the composer's hint line says so.
    Steer,
    /// Stop the current turn, then send.
    Interrupt,
    /// Hold the message until the current turn ends, then send it. Listed and removable until then.
    Queue,
}

/// Editable project settings; `None` leaves a field unchanged.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectPatch {
    pub name: Option<String>,
    pub icon: Option<String>,
    pub goal: Option<String>,
    pub coordinator: Option<AgentChoice>,
    pub threads: Option<AgentChoice>,
    pub permission_mode: Option<String>,
    pub max_parallel_threads: Option<usize>,
    pub require_go_ahead: Option<bool>,
    pub auto_continue_on_limit: Option<bool>,
    pub memory_enabled: Option<bool>,
    pub notifications: Option<NotifyMode>,
    pub pull_requests: Option<bool>,
    pub repos: Option<Vec<Repo>>,
    pub env: Option<BTreeMap<String, String>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Re-emit the project list and provider probes.
    Refresh,
    /// Re-probe the CLIs (the "Recheck" button).
    Recheck,
    CreateProject { name: String, goal: String, repos: Vec<PathBuf>, files: Vec<PathBuf>, explore: bool },
    OpenProject { slug: String },
    SendUser { slug: String, text: String },
    RouteChoice { slug: String, entry: u64, choice: Route },
    StopCoordinator { slug: String },
    RestartCoordinator { slug: String },
    /// Start a thread directly, without the coordinator (manual chooser, suggestions, schedules).
    StartThread { slug: String, title: String, prompt: String, repo: Option<String> },
    SendThread { slug: String, tid: String, text: String },
    /// The composers' three send modes. `SendUser` / `SendThread` are `SendMode::Steer` for a
    /// thread and "send or enqueue" for the coordinator, as before.
    SendUserWith { slug: String, text: String, mode: SendMode },
    SendThreadWith { slug: String, tid: String, text: String, mode: SendMode },
    /// Remove a queued message before it is sent: a thread's (`tid`, transcript item `id`) or
    /// the coordinator's (`tid: None`, held id).
    RemoveQueued { slug: String, tid: Option<String>, id: u64 },
    /// Send a thread's queued message now instead of waiting for a turn to end.
    SendQueuedNow { slug: String, tid: String, id: u64 },
    /// Comment on a line (or a range of lines) of a thread's diff.
    AddComment { slug: String, tid: String, path: String, side: String, line: u32, end_line: u32, line_text: String, text: String },
    /// Check a comment off, or reopen it. Resolving is manual.
    SetCommentState { slug: String, tid: String, id: u64, resolved: bool },
    DeleteComment { slug: String, tid: String, id: u64 },
    /// Post the open, unsent comments to the thread as one message of review feedback.
    SendComments { slug: String, tid: String },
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
    StopThread { slug: String, tid: String },
    ResolveThread { slug: String, tid: String },
    ReopenThread { slug: String, tid: String },
    SetThreadModel { slug: String, tid: String, model: String, effort: String },
    /// `index: None` starts every not-yet-started item.
    StartSuggestion { slug: String, entry: u64, index: Option<usize> },
    ApplyProposal { slug: String, entry: u64, apply: bool },
    SaveInstructions { slug: String, text: String },
    UpdateProject { slug: String, patch: ProjectPatch },
    SaveMemoryFile { slug: String, file: String, text: String },
    DeleteMemoryFile { slug: String, file: String },
    UndoMemory { slug: String },
    AddLibrary { slug: String, paths: Vec<PathBuf>, replace: bool },
    RemoveLibrary { slug: String, id: String },
    LoadReview { slug: String, tid: String },
    Merge { slug: String, tid: String },
    /// Push the thread's branch and open its pull request with `gh` (only when the project
    /// turned pull requests on). Pressed again, it pushes new commits to the same PR.
    OpenPr { slug: String, tid: String },
    /// Re-read the state of the thread's pull request from GitHub.
    RefreshPr { slug: String, tid: String },
    AskRebase { slug: String, tid: String },
    ContinueAfterLimit { slug: String, tid: String },
    /// Pick up a failed or stopped thread's session where it ended.
    ResumeThread { slug: String, tid: String },
    Pause { slug: String },
    Resume { slug: String },
    Archive { slug: String },
    Unarchive { slug: String },
    Delete { slug: String, remove_worktrees: bool },
    AddSchedule { slug: String, title: String, prompt: String, cron: String },
    ToggleSchedule { slug: String, id: String },
    DeleteSchedule { slug: String, id: String },
    RunSchedule { slug: String, id: String },
    /// Continue a thread on the other provider (`to: None`) or on `to`, in place: same thread,
    /// worktree and checkpoints, a fresh native session seeded with a handoff packet.
    Handoff { slug: String, tid: String, to: Option<String> },
    /// Dismiss an open conversation card (a handoff suggestion, or another card with a lifecycle).
    DismissCard { slug: String, entry: u64 },
    /// Start `count` (2 to 4) attempts at one prompt, each its own code thread and worktree, all
    /// from one pinned commit. `title` may be empty (taken from the prompt); `entry` is the
    /// suggestion card it came from.
    FanOut { slug: String, title: String, prompt: String, count: u8, repo: Option<String>, entry: Option<u64> },
    /// Re-emit the project's fan-out groups (and which main checkouts are dirty).
    LoadFanouts { slug: String },
    /// Compute and emit a group's compare data.
    LoadCompare { slug: String, group: String },
    /// Merge this attempt through the guarded merge; the others are archived once it has merged.
    PickWinner { slug: String, group: String, tid: String },
    /// End a fan-out without a winner (its attempts stay ordinary threads).
    CloseFanout { slug: String, group: String },
    /// List the CLI sessions that can be imported into this project (answered by `UiEvent::Imports`).
    ListImports { slug: String },
    /// Import one listed session as a thread bound to it. Nothing is sent.
    ImportSession { slug: String, provider: String, session_id: String, file: PathBuf },
    /// A read-only import: start a fresh thread seeded with a handoff packet built from it.
    ContinueImport { slug: String, tid: String },
    // ---- phase 3 lane A (Q1 handoff, Q2 fan-out, Q3 import): add above this line ----
    // ----
    /// Save a prompt to the global library (`slug: None`) or a project's; an empty id adds it.
    SavePrompt { slug: Option<String>, prompt: crate::prompts::Prompt },
    DeletePrompt { slug: Option<String>, id: String },
    AddTodo { slug: String, text: String, blocks_merge: bool },
    /// Check a todo off or reopen it, flag it as blocking the merge or not, or edit its text.
    UpdateTodo { slug: String, id: u64, patch: crate::todos::TodoPatch },
    DeleteTodo { slug: String, id: u64 },
    /// "Make todo" on a diff comment: it becomes a todo keeping its `file:line` reference.
    TodoFromComment { slug: String, tid: String, comment: u64, blocks_merge: bool },
    /// Accept one suggested todo of a `todo_suggestions` card (`index`), or all of them (`None`).
    AcceptTodos { slug: String, entry: u64, index: Option<usize> },
    DismissTodos { slug: String, entry: u64 },
    // ---- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line ----
    /// Remember window layout and the open project for the next launch.
    SaveUi(UiPrefs),
    /// Answer with [`UiEvent::Idle`] (the background runner's "may I stop now?").
    ReportIdle,
    /// Run schedules while Loom is closed (installs or removes the launchd agent).
    SetBackground(bool),
    Shutdown,
}

/// What the hub tells the UI. Coarse on purpose: lists are small and replaced whole; only the hot
/// paths (conversation entries, transcript items, live text) are incremental.
#[derive(Clone, Debug)]
pub enum UiEvent {
    /// Sent once at startup, before the project list.
    UiPrefs(UiPrefs),
    Projects { active: Vec<Project>, archived: Vec<Project> },
    Providers(Vec<Probe>),
    Project(Project),
    /// A project was created or opened: the UI should show it.
    ProjectOpened { slug: String },
    ProjectGone { slug: String },
    Conversation { slug: String, entries: Vec<ConvEntry> },
    /// Append, or replace the entry with the same `n`.
    ConvEntry { slug: String, entry: ConvEntry },
    /// `stream` is the coordinator's reply so far; `stuck` is set when its replies are not getting through.
    CoordState { slug: String, busy: bool, stream: String, stuck: Option<String> },
    Threads { slug: String, threads: Vec<ThreadMeta> },
    Transcript { slug: String, tid: String, items: Vec<TranscriptItem> },
    /// Append, or replace the item with the same `n`.
    TranscriptItem { slug: String, tid: String, item: TranscriptItem },
    /// Live assistant text for the turn in flight (`""` clears it).
    ThreadStream { slug: String, tid: String, text: String },
    Library { slug: String, items: Vec<LibItem>, clashes: Vec<String> },
    Memory { slug: String, index: String, files: Vec<(String, String)>, history: usize },
    Instructions { slug: String, text: String },
    Usage { slug: String, rows: Vec<UsageRow>, meters: RateMeters },
    Schedules { slug: String, items: Vec<Schedule> },
    Review { slug: String, tid: String, diff: String, blocker: Option<String>, merge_cmd: String },
    Toast(String),
    /// A desktop-notification candidate; the app decides by project setting and focus.
    Notify { slug: String, kind: &'static str, title: String, body: String },
    /// Something needs attention while the Overview may be closed (the dot).
    Attention { slug: String },
    /// Every thread of the project with a turn in flight and what it is doing (replaces the list).
    Activity { slug: String, items: Vec<crate::activity::ThreadActivity> },
    /// What the coordinator just did, as one sentence for the activity strip.
    CoordOutcome { slug: String, text: String },
    /// A named event on a thread worth showing on its strip chip ("Resumed after the limit reset").
    ThreadNote { slug: String, tid: String, text: String },
    /// The plan-limit meters of each signed-in CLI that reports them (replaces the list).
    Limits(Vec<RateMeters>),
    /// Messages queued behind the coordinator's current turn (replaces the list).
    CoordQueue { slug: String, items: Vec<HeldMessage> },
    /// A thread's checkpoints, oldest first. `files_note` says why file snapshots are unavailable
    /// for this thread, when they are.
    Checkpoints { slug: String, tid: String, items: Vec<crate::checkpoint::Checkpoint>, files_note: Option<String> },
    /// A thread's diff comments (replaces the list).
    Comments { slug: String, tid: String, items: Vec<crate::comments::DiffComment> },
    /// A revert was stopped before anything changed; `text` is the plain explanation. `changed`
    /// lists the files changed outside the thread when that is why (empty otherwise).
    RevertBlocked { slug: String, tid: String, text: String, changed: Vec<String> },
    /// The project's fan-out groups (replaces the list), the repositories whose main checkout has
    /// uncommitted changes, and how many workers run app-wide right now.
    Fanouts { slug: String, groups: Vec<FanoutGroup>, dirty: Vec<String>, running: usize },
    /// One group's candidates as the compare view shows them (replaces that group's list).
    Compare { slug: String, group: String, candidates: Vec<crate::fanout::Candidate> },
    /// The project's importable CLI sessions, newest first (`loading` while they are being read).
    Imports { slug: String, rows: Vec<ImportRow>, loading: bool },
    // ---- phase 3 lane A (Q1 handoff, Q2 fan-out, Q3 import): add above this line ----
    // ----
    /// Saved prompts: the global list (`slug: None`) or a project's (replaces the list).
    Prompts { slug: Option<String>, items: Vec<crate::prompts::Prompt> },
    /// A project's todo list (replaces the list).
    Todos { slug: String, items: Vec<crate::todos::Todo> },
    // ---- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line ----
    /// Nothing is in flight or about to start: no coordinator turn or queued event, no thread
    /// queued, working or landing. A thread waiting on the user counts as quiet.
    Idle(bool),
    /// Whether schedules also run while Loom is closed.
    Background(bool),
}

pub(crate) enum HubMsg {
    Cmd(Command),
    Agent { slug: String, tid: String, run: u64, ev: AgentEvent },
    Coord { slug: String, epoch: u64, ev: AgentEvent },
    CoordSpawned { slug: String, epoch: u64, cancel: Arc<dyn Cancel> },
    CoordDone { slug: String, epoch: u64, result: Result<TurnEnd, String> },
    /// `Ok(Some((base_oid, base)))` for a new worktree: the hub, not the worker thread, persists it.
    Prepared { slug: String, tid: String, result: Result<Option<(String, String)>, String> },
    Merged { slug: String, tid: String, result: Result<crate::git::MergeOutcome, String> },
    /// Open PR or a PR refresh finished (`opened`: it was the push-and-open, not a refresh).
    PrDone { slug: String, tid: String, opened: bool, result: Result<crate::pr::PullRequest, String> },
    Curated { slug: String, result: Result<TurnEnd, String> },
    /// The handoff summary one-shot answered; `n` is the handoff item it belongs to.
    HandoffSummary { slug: String, tid: String, n: u64, result: Result<TurnEnd, String> },
    /// The import list was read off the hub thread (`seq` fences older listings).
    ImportList { slug: String, seq: u64, rows: Vec<ImportRow> },
    /// One session was read for import.
    ImportRead { slug: String, session_id: String, result: Result<import::ImportReady, String> },
    // ---- phase 3 lane A (Q1 handoff, Q2 fan-out, Q3 import): add above this line ----
    // ----
    // ---- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line ----
    SessionClosed { pgid: i32 },
    Tick,
}

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
pub type Sink = Box<dyn Fn(UiEvent) + Send>;

pub struct HubOptions {
    pub home: PathBuf,
    pub sink: Sink,
    /// Unix-seconds clock; tests inject a fake one.
    pub clock: Option<Clock>,
    /// Providers to use instead of resolving the real CLIs (tests).
    pub providers: Option<Vec<Arc<dyn Provider>>>,
    /// Ticker period. 100 ms in the app.
    pub tick: Duration,
    /// Seconds since the person's last input (the app passes [`system_idle`]). Without it nobody
    /// is ever away and thread results are never held.
    pub idle: Option<IdleProbe>,
    /// Take the home's hub lock before starting, waiting while another hub holds it (the app).
    /// False when the caller already holds it (the background runner).
    pub exclusive: bool,
}

impl HubOptions {
    pub fn new(home: impl Into<PathBuf>, sink: Sink) -> HubOptions {
        HubOptions { home: home.into(), sink, clock: None, providers: None, tick: Duration::from_millis(100), idle: None, exclusive: true }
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
    /// Stop every child process and wait for the hub thread to finish.
    pub fn shutdown(&self) {
        let _ = self.tx.send(HubMsg::Cmd(Command::Shutdown));
        if let Some(j) = self.join.lock().unwrap().take() {
            let _ = j.join();
        }
    }
}

pub fn spawn(opts: HubOptions) -> HubHandle {
    let (tx, rx) = mpsc::channel::<HubMsg>();
    let tick_tx = tx.clone();
    let period = opts.tick;
    std::thread::Builder::new()
        .name("loom-tick".into())
        .spawn(move || {
            while tick_tx.send(HubMsg::Tick).is_ok() {
                std::thread::sleep(period);
            }
        })
        .expect("spawn ticker");
    let hub_tx = tx.clone();
    let join = std::thread::Builder::new()
        .name("loom-hub".into())
        .spawn(move || {
            // Held for the hub's life: one hub per Loom home (a background schedule run may be
            // finishing; it is asked to hand over and the UI is told why it waits).
            let _lock = if opts.exclusive { crate::background::acquire_waiting(&opts.home, crate::background::ROLE_APP, &|m| (opts.sink)(UiEvent::Toast(m))) } else { None };
            let mut hub = Hub::new(opts, hub_tx);
            hub.startup();
            hub.run(rx);
        })
        .expect("spawn hub");
    HubHandle { tx, join: Arc::new(Mutex::new(Some(join))) }
}

/// A running (or being-prepared) worker process for one thread.
pub(crate) struct Live {
    pub session: Option<Box<dyn Session>>,
    pub run: u64,
    pub pgid: i32,
    pub in_turn: bool,
    pub idle_since: Option<Instant>,
    /// Assistant text of the message being streamed.
    pub stream: String,
    pub stream_dirty: bool,
    pub last_emit: Instant,
    /// Open permission requests by request id: the tool asked for.
    pub rules: HashMap<String, String>,
    pub stderr_tail: VecDeque<String>,
    /// The worktree is still being created; messages wait in `ThreadRt::outbox`.
    pub preparing: bool,
    /// Turns the process still owes: +1 per delivered message, -1 per ended turn. claude runs a
    /// message that arrives mid-turn as its own turn afterwards, so the first `TurnEnded` is not
    /// the end of the work and the worker slot is held until this reaches zero.
    pub pending_turns: u32,
    /// When the last turn ended with turns still owed (a bounded wait for the next to start).
    pub gap_since: Option<Instant>,
    /// Transcript numbers of messages written mid-turn that the provider has not taken yet.
    pub steering: VecDeque<u64>,
    /// The current action in plain words, when it became current, when the turn started and when
    /// the last event of any kind arrived (unix seconds): the activity strip's source.
    pub action: String,
    pub action_since: i64,
    pub turn_started: i64,
    pub last_event: i64,
}

impl Live {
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
/// whether a `start_thread` may run without the user's go-ahead (bounded fan-out).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    User,
    Schedule,
    /// Thread reports, first-run exploration: the app, not the user, asked for this turn.
    App,
}

/// Per-thread runtime state that is not persisted in `thread.json`.
#[derive(Default)]
pub(crate) struct ThreadRt {
    pub items: Vec<TranscriptItem>,
    pub loaded: bool,
    /// Messages accepted (and persisted as `pending`) but not yet delivered: `(transcript n, text)`.
    pub outbox: VecDeque<(u64, String)>,
    /// Messages queued by the user until the current turn ends (persisted as `queued`).
    pub held: VecDeque<(u64, String)>,
    /// The turn in flight was interrupted to send what is in the outbox.
    pub after_interrupt: bool,
    /// How deep in a thread-to-thread chain the latest message to this thread was: 0 when the
    /// user or the coordinator sent it. Caps ping-pong between threads (not persisted).
    pub peer_hops: u8,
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
}

pub(crate) struct CoordRun {
    pub epoch: u64,
    pub turn: u64,
    pub q: QueuedEvent,
    pub cancel: Option<Arc<dyn Cancel>>,
    pub partial: String,
    pub text: String,
    pub last_emit: Instant,
    pub dirty: bool,
    pub prompt: String,
    pub provider: String,
    pub model: String,
}

pub(crate) struct Proj {
    pub meta: Project,
    pub conv: Vec<ConvEntry>,
    pub threads: BTreeMap<String, ThreadMeta>,
    pub rt: HashMap<String, ThreadRt>,
    pub live: HashMap<String, Live>,
    pub queue: Vec<QueuedEvent>,
    pub coord: Option<CoordRun>,
    pub epoch: u64,
    pub seq: u64,
    pub turn_seq: u64,
    /// Reports waiting to be batched into one `thread_reports` turn, and when the batch is due (ms).
    pub pending_reports: Vec<String>,
    pub reports_due: Option<Instant>,
    /// When the batch started, whether it needs the person, and whether it is a catch-up.
    pub batch: away::Batch,
    pub stuck: Option<String>,
    /// A memory-tidying one-shot is running (at most one at a time).
    pub curating: bool,
    pub last_curated: i64,
    /// The activity list last handed to the UI.
    pub activity_sent: Vec<crate::activity::ThreadActivity>,
    /// User messages queued behind the coordinator's current turn (`coordinator/held.json`).
    pub held: Vec<HeldMessage>,
    /// Handoffs whose summary is being written, by thread.
    pub handoffs: HashMap<String, handoff::HandoffRun>,
    /// Fan-out groups (`fanouts.json`), oldest first.
    pub fanouts: Vec<FanoutGroup>,
    /// Import listings asked for (fences the answers), sessions being read for import, and the
    /// packet a thread being created from a read-only import gets before anything is sent.
    pub import_seq: u64,
    pub importing: std::collections::HashSet<String>,
    pub pending_seed: Option<String>,
    // ---- phase 3 lane A (Q1 handoff, Q2 fan-out, Q3 import): add above this line ----
    // ----
    // ---- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line ----
}

pub(crate) struct Hub {
    pub store: Store,
    pub cfg: Config,
    pub tx: Sender<HubMsg>,
    pub sink: Sink,
    pub clock: Clock,
    pub providers: HashMap<String, Arc<dyn Provider>>,
    pub probes: Vec<Probe>,
    discover_providers: bool,
    pub projects: HashMap<String, Proj>,
    pub caffeinate: Option<std::process::Child>,
    pub last_sweep: i64,
    pub stopping: bool,
    /// Plan-limit meters by provider, as last reported by that CLI. Account-wide, persisted in
    /// `limits.json` so the Overview can show them before the first turn of a launch.
    pub limits: BTreeMap<String, RateMeters>,
    /// Whether the person is at the Mac (hold-while-away).
    pub presence: away::Presence,
}

/// Resolve the user's installed CLIs using both project-independent configuration and the environment.
pub fn installed_providers(cfg: &Config) -> Vec<Arc<dyn Provider>> {
    fn path(bin: &Option<String>) -> Option<&std::path::Path> {
        bin.as_deref().filter(|b| !b.is_empty()).map(std::path::Path::new)
    }
    vec![
        Arc::new(loom_engine::claude::Claude::resolve_with_config(path(&cfg.claude_bin))),
        Arc::new(loom_engine::pi::Pi::resolve_with_config(path(&cfg.pi_bin))),
        Arc::new(loom_engine::codex::Codex::resolve_with_config(path(&cfg.codex_bin))),
    ]
}

impl Hub {
    fn new(opts: HubOptions, tx: Sender<HubMsg>) -> Hub {
        let store = Store::new(opts.home);
        let _ = std::fs::create_dir_all(store.projects_dir());
        let cfg = store.load_config();
        let discover_providers = opts.providers.is_none();
        let providers = opts.providers.unwrap_or_else(|| installed_providers(&cfg))
            .into_iter().map(|p| (p.id().to_owned(), p)).collect();
        Hub {
            store,
            cfg,
            tx,
            sink: opts.sink,
            clock: opts.clock.unwrap_or_else(|| Arc::new(crate::now)),
            providers,
            probes: Vec::new(),
            discover_providers,
            projects: HashMap::new(),
            caffeinate: None,
            last_sweep: 0,
            stopping: false,
            limits: BTreeMap::new(),
            presence: away::Presence::new(opts.idle),
        }
    }

    pub(crate) fn now(&self) -> i64 {
        (self.clock)()
    }

    pub(crate) fn emit(&self, ev: UiEvent) {
        (self.sink)(ev);
    }

    pub(crate) fn toast(&self, msg: impl Into<String>) {
        self.emit(UiEvent::Toast(msg.into()));
    }

    fn run(&mut self, rx: Receiver<HubMsg>) {
        while let Ok(msg) = rx.recv() {
            match msg {
                HubMsg::Cmd(Command::Shutdown) => break,
                HubMsg::Cmd(cmd) => self.command(cmd),
                HubMsg::Agent { slug, tid, run, ev } => self.on_agent(&slug, &tid, run, ev),
                HubMsg::Coord { slug, epoch, ev } => self.on_coord_event(&slug, epoch, ev),
                HubMsg::CoordSpawned { slug, epoch, cancel } => {
                    if let Some(run) = self.projects.get_mut(&slug).and_then(|p| p.coord.as_mut()).filter(|r| r.epoch == epoch) {
                        run.cancel = Some(cancel);
                    } else {
                        // The turn was restarted before its process existed: stop the orphan.
                        cancel.cancel();
                    }
                }
                HubMsg::CoordDone { slug, epoch, result } => self.on_coord_done(&slug, epoch, result),
                HubMsg::Prepared { slug, tid, result } => self.on_prepared(&slug, &tid, result),
                HubMsg::Merged { slug, tid, result } => self.on_merged(&slug, &tid, result),
                HubMsg::PrDone { slug, tid, opened, result } => self.on_pr_done(&slug, &tid, opened, result),
                HubMsg::Curated { slug, result } => self.on_curated(&slug, result),
                HubMsg::HandoffSummary { slug, tid, n, result } => self.on_handoff_summary(&slug, &tid, n, result),
                HubMsg::ImportList { slug, seq, rows } => self.on_import_list(&slug, seq, rows),
                HubMsg::ImportRead { slug, session_id, result } => self.on_import_read(&slug, &session_id, result),
                // ---- phase 3 lane A (Q1 handoff, Q2 fan-out, Q3 import): add above this line ----
                // ----
                // ---- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line ----
                HubMsg::SessionClosed { pgid } => self.unregister_child(pgid),
                HubMsg::Tick => self.tick(),
            }
        }
        self.stop_everything();
    }

    fn startup(&mut self) {
        self.reap_stale_children();
        self.probes = self.providers.values().map(|p| p.probe()).collect();
        self.probes.sort_by(|a, b| a.provider.cmp(&b.provider));
        for p in self.store.list_projects() {
            self.load_project(&p.slug);
        }
        if let Ok(prefs) = store::read_json::<UiPrefs>(&self.store.home.join("state.json")) {
            self.emit(UiEvent::UiPrefs(prefs));
        }
        self.limits = store::read_json(&self.store.home.join("limits.json")).unwrap_or_default();
        self.emit_projects();
        self.emit(UiEvent::Providers(self.probes.clone()));
        self.emit(UiEvent::Limits(self.limits.values().cloned().collect()));
        self.emit(UiEvent::Background(self.cfg.background_schedules));
    }

    /// A CLI reported its plan-limit meters: remember them for the account and tell the UI.
    /// A field the event leaves out keeps its last known value.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_limits(&mut self, provider: &str, status: String, resets_at: Option<i64>, five_hour: Option<f32>, seven_day: Option<f32>, five_hour_resets_at: Option<i64>, seven_day_resets_at: Option<i64>) {
        let now = self.now();
        let old = self.limits.get(provider).cloned().unwrap_or_default();
        let new = RateMeters {
            status,
            resets_at: resets_at.or(old.resets_at),
            five_hour: five_hour.or(old.five_hour),
            seven_day: seven_day.or(old.seven_day),
            seen_at: now,
            provider: provider.to_owned(),
            five_hour_resets_at: five_hour_resets_at.or(old.five_hour_resets_at),
            seven_day_resets_at: seven_day_resets_at.or(old.seven_day_resets_at),
        };
        let same = RateMeters { seen_at: old.seen_at, ..new.clone() } == old;
        self.limits.insert(provider.to_owned(), new);
        // Every turn reports its meters: only a change is written and announced.
        if !same {
            let _ = store::write_json(&self.store.home.join("limits.json"), &self.limits);
            self.emit(UiEvent::Limits(self.limits.values().cloned().collect()));
        }
    }

    pub(crate) fn emit_projects(&self) {
        let mut active: Vec<Project> = self.projects.values().map(|p| p.meta.clone()).collect();
        active.sort_by(|a, b| b.created.cmp(&a.created).then(a.slug.cmp(&b.slug)));
        self.emit(UiEvent::Projects { active, archived: self.store.list_archived() });
    }

    /// Load a project from disk into memory and reconcile anything a crash left uncertain.
    fn load_project(&mut self, slug: &str) {
        let Ok(meta) = self.store.load_project(slug) else { return };
        let conv = self.store.conversation(slug);
        let threads: BTreeMap<String, ThreadMeta> = self.store.list_threads(slug).into_iter().map(|t| (t.id.clone(), t)).collect();
        let turn_seq = std::fs::read_dir(self.store.project_dir(slug).join("coordinator/turns")).map(|r| r.count() as u64).unwrap_or(0);
        // Results held while the person was away when Loom quit: they flush once it is safe.
        let pending_reports = away::load_pending(&self.store, slug);
        let reports_due = (!pending_reports.is_empty()).then(Instant::now);
        let proj = Proj {
            meta,
            conv,
            threads,
            rt: HashMap::new(),
            live: HashMap::new(),
            queue: Vec::new(),
            coord: None,
            epoch: 0,
            seq: 0,
            turn_seq,
            pending_reports,
            reports_due,
            batch: away::Batch::default(),
            stuck: None,
            curating: false,
            last_curated: 0,
            activity_sent: Vec::new(),
            held: store::read_json(&self.store.project_dir(slug).join("coordinator/held.json")).unwrap_or_default(),
            handoffs: HashMap::new(),
            fanouts: self.store.fanouts(slug),
            import_seq: 0,
            importing: Default::default(),
            pending_seed: None,
            // ---- phase 3 lane A (Q1 handoff, Q2 fan-out, Q3 import): add above this line ----
            // ----
            // ---- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line ----
        };
        self.projects.insert(slug.to_owned(), proj);
        self.recover_project(slug);
    }

    pub(crate) fn save_project(&self, slug: &str) {
        if let Some(p) = self.projects.get(slug) {
            if let Err(e) = self.store.save_project(&p.meta) {
                self.toast(format!("Could not save project: {e}"));
            }
        }
    }

    pub(crate) fn memory(&self, slug: &str) -> Memory {
        Memory::new(self.store.memory_dir(slug))
    }
    pub(crate) fn library(&self, slug: &str) -> Library {
        Library::new(self.store.library_dir(slug))
    }

    /// Append a conversation entry: disk first, then memory, then the UI.
    pub(crate) fn conv_push(&mut self, slug: &str, kind: &str, text: impl Into<String>, f: impl FnOnce(&mut ConvEntry)) -> u64 {
        let now = self.now();
        let Some(p) = self.projects.get_mut(slug) else { return 0 };
        let n = p.conv.last().map(|e| e.n + 1).unwrap_or(1);
        let mut entry = ConvEntry { n, ts: now, kind: kind.to_owned(), text: text.into(), thread: None, items: Vec::new(), turn: None, status: String::new(), asked: String::new() };
        f(&mut entry);
        if let Err(e) = store::append_jsonl(&self.store.conversation_path(slug), &entry) {
            self.emit(UiEvent::Toast(format!("Could not save the conversation: {e}")));
        }
        let p = self.projects.get_mut(slug).unwrap();
        p.conv.push(entry.clone());
        self.emit(UiEvent::ConvEntry { slug: slug.to_owned(), entry });
        n
    }

    pub(crate) fn note(&mut self, slug: &str, text: impl Into<String>) {
        self.conv_push(slug, "system", text, |_| {});
    }

    /// Change an existing conversation entry (a card's status) and rewrite the file atomically.
    pub(crate) fn conv_update(&mut self, slug: &str, n: u64, f: impl FnOnce(&mut ConvEntry)) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        let Some(e) = p.conv.iter_mut().find(|e| e.n == n) else { return };
        f(e);
        let entry = e.clone();
        let _ = store::write_jsonl(&self.store.conversation_path(slug), &p.conv);
        self.emit(UiEvent::ConvEntry { slug: slug.to_owned(), entry });
    }

    pub(crate) fn emit_threads(&self, slug: &str) {
        if let Some(p) = self.projects.get(slug) {
            self.emit(UiEvent::Threads { slug: slug.to_owned(), threads: p.threads.values().cloned().collect() });
        }
    }

    pub(crate) fn emit_memory(&self, slug: &str) {
        let m = self.memory(slug);
        let files = m.files().into_iter().map(|f| (f.clone(), m.read(&f))).collect();
        self.emit(UiEvent::Memory { slug: slug.to_owned(), index: m.index(), files, history: m.history_len() });
    }

    pub(crate) fn emit_library(&self, slug: &str, clashes: Vec<String>) {
        self.emit(UiEvent::Library { slug: slug.to_owned(), items: self.library(slug).items(), clashes });
    }

    pub(crate) fn emit_usage(&self, slug: &str) {
        // Settings > Usage shows the meters of the CLI this project's threads run on.
        let provider = self.projects.get(slug).map(|p| p.meta.threads.provider.clone()).unwrap_or_default();
        let meters = match provider.as_str() {
            // Pi's existing Anthropic-backed usage view can fall back to Claude's meters.
            "pi" => self.limits.get("pi").or_else(|| self.limits.get("claude")),
            id => self.limits.get(id),
        }.cloned().unwrap_or_default();
        self.emit(UiEvent::Usage { slug: slug.to_owned(), rows: self.store.usage(slug), meters });
    }

    pub(crate) fn emit_coord(&self, slug: &str) {
        if let Some(p) = self.projects.get(slug) {
            let (busy, stream) = match &p.coord {
                Some(r) => (true, crate::coordinator::envelope::partial_say(&r.partial).unwrap_or_default()),
                None => (!p.queue.is_empty(), String::new()),
            };
            self.emit(UiEvent::CoordState { slug: slug.to_owned(), busy, stream, stuck: p.stuck.clone() });
        }
    }

/// A thread waiting on a decision card shows that card in the conversation, so its transcript
    /// has to be in the view after a restart even if the thread is never opened.
    fn emit_open_decisions(&mut self, slug: &str) {
        let waiting: Vec<String> = self.projects.get(slug).map(|p| p.threads.values().filter(|t| t.state == ThreadState::WaitingOnYou && !t.archived).map(|t| t.id.clone()).collect()).unwrap_or_default();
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
        self.emit_threads(slug);
        self.emit_open_decisions(slug);
        self.emit_coord(slug);
        self.emit_coord_queue(slug);
        self.emit(UiEvent::Instructions { slug: slug.to_owned(), text: self.store.instructions(slug) });
        self.emit_memory(slug);
        self.emit_library(slug, Vec::new());
        self.emit_usage(slug);
        self.emit(UiEvent::Schedules { slug: slug.to_owned(), items: self.store.schedules(slug) });
        self.emit_fanouts(slug);
        // ---- phase 3 lane A (Q1 handoff, Q2 fan-out, Q3 import): add above this line ----
        // ----
        self.emit_prompts(Some(slug));
        self.emit_prompts(None);
        self.emit_todos(slug);
        // ---- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line ----
        self.emit(UiEvent::ProjectOpened { slug: slug.to_owned() });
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
                    repo_list.push(Repo { name: rname, path: top.to_string_lossy().into_owned(), base, use_worktree: true, setup_cmd: String::new() });
                }
                Err(e) => self.toast(format!("{} was not added: {e}", path.display())),
            }
        }
        let meta = Project {
            id: uuid::Uuid::new_v4().to_string(),
            slug: slug.clone(),
            name,
            icon: String::new(),
            goal: goal.trim().to_owned(),
            status: ProjectStatus::Active,
            created: now,
            coordinator: self.cfg.default_coordinator.clone(),
            threads: self.cfg.default_threads.clone(),
            permission_mode: crate::model::DEFAULT_PERMISSION_MODE.into(),
            max_parallel_threads: HARD_MAX_PARALLEL,
            require_go_ahead: false,
            auto_continue_on_limit: true,
            memory_enabled: true,
            notifications: NotifyMode::Default,
            pull_requests: false,
            repos: repo_list,
            env: BTreeMap::new(),
            next_thread: 1,
            fuse_day: 0,
            fuse_count: 0,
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

    fn command(&mut self, cmd: Command) {
        match cmd {
            Command::Refresh => {
                self.emit_projects();
                self.emit(UiEvent::Providers(self.probes.clone()));
            }
            Command::Recheck => {
                if self.discover_providers {
                    let cfg = self.store.load_config();
                    for provider in installed_providers(&cfg) {
                        self.providers.insert(provider.id().to_owned(), provider);
                    }
                }
                self.probes = self.providers.values().map(|p| p.probe()).collect();
                self.probes.sort_by(|a, b| a.provider.cmp(&b.provider));
                self.emit(UiEvent::Providers(self.probes.clone()));
            }
            Command::CreateProject { name, goal, repos, files, explore } => self.create_project(name, goal, repos, files, explore),
            Command::OpenProject { slug } => self.open_project(&slug),
            Command::SendUser { slug, text } => self.send_user(&slug, text),
            Command::RouteChoice { slug, entry, choice } => self.route_choice(&slug, entry, choice),
            Command::StopCoordinator { slug } => self.stop_coordinator(&slug, "Stopped."),
            Command::RestartCoordinator { slug } => self.restart_coordinator(&slug),
            Command::StartThread { slug, title, prompt, repo } => {
                if self.accepting(&slug) {
                    self.start_thread(&slug, &title, &prompt, repo.as_deref(), None, None, None, None, None, "user");
                }
            }
            Command::SendThread { slug, tid, text } => {
                if self.accepting(&slug) && !self.answer_question_with_text(&slug, &tid, &text) {
                    self.send_to_thread(&slug, &tid, &text);
                }
            }
            Command::SendUserWith { slug, text, mode } => self.send_user_with(&slug, text, mode),
            Command::SendThreadWith { slug, tid, text, mode } => {
                if self.accepting(&slug) {
                    self.send_thread_with(&slug, &tid, &text, mode);
                }
            }
            Command::RemoveQueued { slug, tid: Some(tid), id } => self.remove_queued(&slug, &tid, id),
            Command::RemoveQueued { slug, tid: None, id } => self.remove_held(&slug, id),
            Command::SendQueuedNow { slug, tid, id } => {
                if self.accepting(&slug) {
                    self.send_queued_now(&slug, &tid, id);
                }
            }
            Command::AddComment { slug, tid, path, side, line, end_line, line_text, text } => self.add_comment(&slug, &tid, path, side, line, end_line, line_text, text),
            Command::SetCommentState { slug, tid, id, resolved } => self.set_comment_state(&slug, &tid, id, resolved),
            Command::DeleteComment { slug, tid, id } => self.delete_comment(&slug, &tid, id),
            Command::SendComments { slug, tid } => {
                if self.accepting(&slug) {
                    self.send_comments(&slug, &tid);
                }
            }
            Command::LoadCheckpoints { slug, tid } => self.emit_checkpoints(&slug, &tid),
            Command::Revert { slug, tid, id, what } => self.revert(&slug, &tid, id, what),
            Command::OpenThread { slug, tid } => self.open_thread(&slug, &tid),
            Command::AnswerPermission { slug, tid, req, choice } => self.answer_permission(&slug, &tid, &req, choice),
            Command::AnswerQuestion { slug, tid, req, answers } => self.answer_question(&slug, &tid, &req, answers),
            Command::AnswerDecision { slug, tid, n, pick } => {
                if self.accepting(&slug) {
                    self.answer_decision(&slug, &tid, n, pick);
                }
            }
            Command::StopThread { slug, tid } => self.stop_thread(&slug, &tid),
            Command::ResolveThread { slug, tid } => self.set_state(&slug, &tid, &crate::thread_fsm::Ev::Resolve("Marked done".into())),
            Command::ReopenThread { slug, tid } => self.reopen_thread(&slug, &tid),
            Command::SetThreadModel { slug, tid, model, effort } => self.set_thread_model(&slug, &tid, model, effort),
            Command::StartSuggestion { slug, entry, index } => self.start_suggestion(&slug, entry, index),
            Command::ApplyProposal { slug, entry, apply } => self.apply_proposal(&slug, entry, apply),
            Command::SaveInstructions { slug, text } => match self.store.save_instructions(&slug, &text) {
                Ok(()) => self.emit(UiEvent::Instructions { slug, text }),
                Err(e) => self.toast(e.to_string()),
            },
            Command::UpdateProject { slug, patch } => self.update_project(&slug, patch),
            Command::SaveMemoryFile { slug, file, text } => {
                let now = self.now();
                if let Err(e) = self.memory(&slug).write_file(&file, &text, now) {
                    self.toast(format!("Could not save memory: {e}"));
                }
                self.emit_memory(&slug);
            }
            Command::DeleteMemoryFile { slug, file } => {
                let now = self.now();
                let _ = self.memory(&slug).delete_file(&file, now);
                self.emit_memory(&slug);
            }
            Command::UndoMemory { slug } => {
                match self.memory(&slug).undo() {
                    Ok(Some(f)) => self.toast(format!("Restored {f}")),
                    Ok(None) => self.toast("Nothing to undo"),
                    Err(e) => self.toast(format!("Undo failed: {e}")),
                }
                self.emit_memory(&slug);
            }
            Command::AddLibrary { slug, paths, replace } => {
                let now = self.now();
                match self.library(&slug).add_paths(&paths, replace, now) {
                    Ok(out) => {
                        if !out.skipped.is_empty() {
                            self.toast(format!("Skipped {} item(s): {}", out.skipped.len(), clip(&out.skipped.join(", "), 160)));
                        }
                        self.emit_library(&slug, out.clashes);
                    }
                    Err(e) => self.toast(format!("Could not add context: {e}")),
                }
            }
            Command::RemoveLibrary { slug, id } => {
                let _ = self.library(&slug).remove(&id);
                self.emit_library(&slug, Vec::new());
            }
            Command::LoadReview { slug, tid } => self.load_review(&slug, &tid),
            Command::Merge { slug, tid } => self.merge(&slug, &tid),
            Command::OpenPr { slug, tid } => self.open_pr(&slug, &tid),
            Command::RefreshPr { slug, tid } => self.refresh_pr(&slug, &tid),
            Command::AskRebase { slug, tid } => {
                let base = self.projects.get(&slug).and_then(|p| p.threads.get(&tid)).and_then(|t| t.base.clone()).unwrap_or_else(|| "the base branch".into());
                let msg = format!("Merging your branch into `{base}` hit conflicts. Rebase your branch onto the current local `{base}` (do not fetch or push), resolve the conflicts, run the checks again, and report.");
                self.send_to_thread(&slug, &tid, &msg);
            }
            Command::ContinueAfterLimit { slug, tid } => {
                if self.accepting(&slug) {
                    self.continue_after_limit(&slug, &tid, false);
                }
            }
            Command::ResumeThread { slug, tid } => {
                if self.accepting(&slug) {
                    self.resume_thread(&slug, &tid);
                }
            }
            Command::Pause { slug } => self.pause(&slug),
            Command::Resume { slug } => self.resume(&slug),
            Command::Archive { slug } => self.archive(&slug),
            Command::Unarchive { slug } => self.unarchive(&slug),
            Command::Delete { slug, remove_worktrees } => self.delete(&slug, remove_worktrees),
            Command::AddSchedule { slug, title, prompt, cron } => self.add_schedule(&slug, &title, &prompt, &cron),
            Command::ToggleSchedule { slug, id } => self.edit_schedules(&slug, |s| {
                if let Some(x) = s.iter_mut().find(|x| x.id == id) {
                    x.enabled = !x.enabled;
                }
            }),
            Command::DeleteSchedule { slug, id } => self.edit_schedules(&slug, |s| s.retain(|x| x.id != id)),
            Command::RunSchedule { slug, id } => self.fire_schedule(&slug, &id),
            Command::Handoff { slug, tid, to } => self.start_handoff(&slug, &tid, to),
            Command::DismissCard { slug, entry } => self.dismiss_card(&slug, entry),
            Command::FanOut { slug, title, prompt, count, repo, entry } => self.fan_out(&slug, &title, &prompt, count, repo.as_deref(), entry),
            Command::LoadFanouts { slug } => self.emit_fanouts(&slug),
            Command::LoadCompare { slug, group } => self.emit_compare(&slug, &group),
            Command::PickWinner { slug, group, tid } => self.pick_winner(&slug, &group, &tid),
            Command::CloseFanout { slug, group } => self.close_fanout(&slug, &group),
            Command::ListImports { slug } => self.list_imports(&slug),
            Command::ImportSession { slug, provider, session_id, file } => self.import_session(&slug, &provider, &session_id, &file),
            Command::ContinueImport { slug, tid } => self.continue_import(&slug, &tid),
            // ---- phase 3 lane A (Q1 handoff, Q2 fan-out, Q3 import): add above this line ----
            // ----
            Command::SavePrompt { slug, prompt } => self.save_prompt(slug.as_deref(), prompt),
            Command::DeletePrompt { slug, id } => self.delete_prompt(slug.as_deref(), &id),
            Command::AddTodo { slug, text, blocks_merge } => {
                self.add_todo(&slug, &text, blocks_merge);
            }
            Command::UpdateTodo { slug, id, patch } => self.update_todo(&slug, id, patch),
            Command::DeleteTodo { slug, id } => self.delete_todo(&slug, id),
            Command::TodoFromComment { slug, tid, comment, blocks_merge } => self.todo_from_comment(&slug, &tid, comment, blocks_merge),
            Command::AcceptTodos { slug, entry, index } => self.accept_todos(&slug, entry, index),
            Command::DismissTodos { slug, entry } => self.dismiss_todos(&slug, entry),
            // ---- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line ----
            Command::SaveUi(prefs) => {
                let _ = store::write_json(&self.store.home.join("state.json"), &prefs);
            }
            Command::ReportIdle => self.emit(UiEvent::Idle(self.is_idle())),
            Command::SetBackground(on) => self.set_background(on),
            Command::Shutdown => {}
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

    fn update_project(&mut self, slug: &str, patch: ProjectPatch) {
        if patch.coordinator.as_ref().is_some_and(|choice| choice.provider == "codex") {
            self.toast("Codex can run worker threads. Choose Claude or Pi for the coordinator.");
            return;
        }
        let Some(p) = self.projects.get_mut(slug) else { return };
        let m = &mut p.meta;
        if let Some(v) = patch.name.filter(|v| !v.trim().is_empty()) {
            m.name = v.trim().to_owned();
        }
        if let Some(v) = patch.icon {
            // Only an icon from the built-in set is stored; anything else means the default.
            m.icon = crate::icons::validate(&v);
        }
        if let Some(v) = patch.goal {
            m.goal = v;
        }
        if let Some(v) = patch.coordinator {
            m.coordinator = v;
        }
        if let Some(v) = patch.threads {
            m.threads = v;
        }
        if let Some(v) = patch.permission_mode {
            // Bypass is never offered; anything unknown falls back to the safe default.
            m.permission_mode = if ["auto", "acceptEdits", "manual", "plan", "dontAsk"].contains(&v.as_str()) { v } else { crate::model::DEFAULT_PERMISSION_MODE.into() };
        }
        if let Some(v) = patch.max_parallel_threads {
            m.max_parallel_threads = v.clamp(1, HARD_MAX_PARALLEL);
        }
        if let Some(v) = patch.require_go_ahead {
            m.require_go_ahead = v;
        }
        if let Some(v) = patch.auto_continue_on_limit {
            m.auto_continue_on_limit = v;
        }
        if let Some(v) = patch.memory_enabled {
            m.memory_enabled = v;
        }
        if let Some(v) = patch.notifications {
            m.notifications = v;
        }
        if let Some(v) = patch.pull_requests {
            m.pull_requests = v;
        }
        if let Some(v) = patch.repos {
            m.repos = v;
        }
        if let Some(v) = patch.env {
            m.env = v;
        }
        let meta = m.clone();
        self.save_project(slug);
        self.emit(UiEvent::Project(meta));
        self.emit_projects();
        self.start_queued();
    }
}

/// Test and tooling support: a sink that collects events for inspection.
pub fn channel_sink() -> (Sink, Receiver<UiEvent>) {
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    (Box::new(move |ev| drop(tx.lock().unwrap().send(ev))), rx)
}
