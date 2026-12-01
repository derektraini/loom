//! UI state: a mirror of what the hub reports, plus purely visual state (panes, drafts, dialogs).
//! The UI thread never touches project files; every change goes to the hub as a `Command`.

use loom_core::hub::{Command, HubHandle, ProjectPatch, UiEvent};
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
    Settings,
    Review,
    /// Q2: a fan-out's candidates side by side.
    Compare,
    // ---- phase 3 lane A (Q1 handoff, Q2 fan-out, Q3 import): add above this line ----
    // ----
    // ---- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line ----
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum OverviewTab {
    #[default]
    Threads,
    Context,
    Scheduled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    General,
    Memory,
    Prompts,
    Environment,
    Usage,
    Advanced,
}

pub const SETTINGS_TABS: [(SettingsTab, &str, &str); 6] = [
    (SettingsTab::General, "General", "general"),
    (SettingsTab::Memory, "Memory", "memory"),
    (SettingsTab::Prompts, "Prompts", "prompts"),
    (SettingsTab::Environment, "Environment", "environment"),
    (SettingsTab::Usage, "Usage", "usage"),
    (SettingsTab::Advanced, "Advanced", "advanced"),
];

/// What a thread's pane shows under its header.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ThreadTab {
    #[default]
    Chat,
    Checkpoints,
}

/// A thread's checkpoints as the hub last listed them.
#[derive(Clone, Debug, Default)]
pub struct CheckpointList {
    pub items: Vec<loom_core::checkpoint::Checkpoint>,
    /// Why this thread has no file snapshots, when it has none.
    pub files_note: Option<String>,
}

/// A revert the hub stopped before anything changed: the thread, the hub's plain explanation,
/// and the files changed outside the thread when that is why (empty for any other reason).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RevertBlock {
    pub tid: String,
    pub text: String,
    pub changed: Vec<String>,
}

/// A comment being written on a line (or a range) of the diff under review.
#[derive(Clone, Debug, PartialEq)]
pub struct CommentDraft {
    pub path: String,
    /// `new` or `old`.
    pub side: String,
    pub line: u32,
    pub end_line: u32,
    pub line_text: String,
}

/// The Fan out dialog's fields.
pub struct FanoutDialog {
    pub open: bool,
    pub prompt: TextEdit,
    pub count: u8,
    /// The repository, when the project has several.
    pub repo: Option<String>,
}

impl Default for FanoutDialog {
    fn default() -> FanoutDialog {
        FanoutDialog { open: false, prompt: TextEdit::new(""), count: FANOUT_DEFAULT, repo: None }
    }
}

/// The New project dialog's fields.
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

#[derive(Clone, Debug, PartialEq)]
pub enum Confirm {
    Delete { slug: String, name: String, worktrees: usize, remove_worktrees: bool },
    Replace { slug: String, paths: Vec<PathBuf>, names: Vec<String> },
}

pub struct Toast {
    pub id: u64,
    pub text: String,
    pub due: f64,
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
    /// `text` is the rest of a sentence that starts with the thread's title ("Fix tests handed
    /// off from claude to pi"), not a "title: text" statement.
    pub whole: bool,
    pub at: f64,
    pub until: f64,
}

/// The loaded review of one thread.
pub struct Review {
    pub tid: String,
    pub empty: bool,
    pub blocker: Option<String>,
    pub merge_cmd: String,
}

/// Everything the UI knows about one project.
#[derive(Default)]
pub struct ProjectView {
    pub conv: Vec<ConvEntry>,
    pub busy: bool,
    pub stream: String,
    /// How much of `stream` shows so far (see [`crate::prose::Pace`]).
    pub stream_pace: crate::prose::Pace,
    pub stuck: Option<String>,
    pub threads: Vec<ThreadMeta>,
    /// The hub has sent this project's thread list at least once.
    pub threads_loaded: bool,
    pub transcripts: HashMap<String, Vec<TranscriptItem>>,
    pub streams: HashMap<String, String>,
    pub stream_paces: HashMap<String, crate::prose::Pace>,
    pub library: Vec<LibItem>,
    pub memory_index: String,
    pub memory_files: Vec<(String, String)>,
    pub memory_history: usize,
    pub instructions: String,
    pub usage: Vec<UsageRow>,
    pub meters: RateMeters,
    pub schedules: Vec<Schedule>,
    /// Something needs attention and the Overview was closed when it happened (the dot).
    pub attention: bool,
    /// Threads with a turn in flight and what each is doing (from the hub, for the strip).
    pub activity: Vec<loom_core::activity::ThreadActivity>,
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
    /// Q2: fan-out groups, repositories whose main checkout is dirty, workers running app-wide.
    pub fanouts: Vec<FanoutGroup>,
    pub dirty_repos: Vec<String>,
    pub running: usize,
    /// Compare data per group.
    pub candidates: HashMap<String, Vec<loom_core::fanout::Candidate>>,
    /// The CLI sessions this project can import (Q3), as the hub last listed them.
    pub imports: crate::view::import::ImportList,
    // ---- phase 3 lane A (Q1 handoff, Q2 fan-out, Q3 import): add above this line ----
    // ----
    /// Saved prompts for this project (the picker lists them before the global ones).
    pub prompts: Vec<loom_core::prompts::Prompt>,
    /// The project's todo list.
    pub todos: Vec<loom_core::todos::Todo>,
    // ---- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line ----
}

pub struct UiState {
    pub hub: Option<HubHandle>,
    pub inbox: Inbox,
    pub waker: Arc<Mutex<Option<rune::Waker>>>,

    pub projects: Vec<Project>,
    pub archived: Vec<Project>,
    pub probes: Vec<Probe>,
    /// True once the hub has reported its probes (so "CLI missing" is not shown at launch).
    pub probed: bool,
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
    pub settings_tab: SettingsTab,
    /// The thread shown in the Overview pane, when one is open.
    pub open_thread: Option<String>,
    /// Conversation or checkpoints, for the open thread.
    pub thread_tab: ThreadTab,
    pub show_archived: bool,

    pub draft: TextEdit,
    pub thread_draft: TextEdit,
    pub new_project: NewProject,
    pub confirm: Option<Confirm>,
    pub toasts: Vec<Toast>,
    pub toast_seq: u64,
    pub review: Option<Review>,
    /// The diff shown on the Review page (always present so its handlers have a target).
    pub diff: DiffState,
    /// `LOOM_HOME`, for Open / Reveal of library files. Never read on the UI thread.
    pub home: PathBuf,
    /// The comment being written in the diff, and its text.
    pub comment_draft: Option<CommentDraft>,
    pub comment_edit: TextEdit,
    /// Which pop-up (select, menu) is open, by key.
    pub open_menu: Option<String>,
    /// Which route-choice card is picking an existing thread.
    pub route_pick: Option<u64>,

    // Settings drafts: edited locally, committed on blur, Enter (Cmd+Enter in multi-line
    // fields) and when the page is left; Escape restores the last saved value.
    pub instr_edit: TextEdit,
    pub instr_loaded_for: Option<String>,
    pub name_edit: TextEdit,
    pub goal_edit: TextEdit,
    pub memory_file: Option<String>,
    pub memory_edit: TextEdit,
    pub memory_dirty: bool,
    pub env_edit: TextEdit,
    pub setup_edit: TextEdit,
    /// The setting that was just saved (its key) and the clock time its "Saved" mark goes.
    pub settings_saved: Option<(String, f64)>,
    pub sched_title: TextEdit,
    pub sched_prompt: TextEdit,
    pub sched_cron: TextEdit,
    pub sched_form: bool,

    /// The project to reopen at launch (from `state.json`), until the project list arrives.
    pub want_project: Option<String>,
    /// What was last handed to the hub to remember, and when.
    pub saved_prefs: Option<UiPrefs>,
    pub prefs_saved_at: f64,
    /// Set by scenes: fixture state, no hub.
    pub fixture: bool,
    pub clock: f64,

    /// The activity strip's dither field, advanced by `bridge::poll`.
    pub field: crate::dither::Field,
    /// Named moments shown on thread chips (finished, resumed).
    pub notes: Vec<StripNote>,
    /// macOS Reduce Motion, as the view last saw it (the view has the answer, `poll` needs it).
    pub reduced_motion: std::cell::Cell<bool>,
    /// The launch letter-mark: `Some(start)` while it fades (UI clock), `None` otherwise.
    pub launch: Option<f64>,
    /// A project was just created from this window; the next `ProjectOpened` is it.
    pub creating: bool,
    /// The first-project moment has played (persisted in `state.json`).
    pub welcomed: bool,
    /// The project whose name is materialising in dither, and when that started (UI clock).
    pub materialize: Option<(String, f64)>,
    /// Plan-limit meters per CLI that reports them (account-wide), for the Overview's limits strip.
    pub limits: Vec<RateMeters>,
    /// Schedules also run while Loom is closed (the launchd agent is installed).
    pub background_schedules: bool,
    /// The minute the limits strip's countdowns were last drawn for.
    pub limits_minute: i64,
    /// The count last put on the Dock badge.
    pub badge: u32,
    /// What the strip last said (its segments, in order), to tell a change of state from a tick.
    pub strip_said: Vec<String>,
    /// The strip's full text as last drawn, elapsed times included.
    pub strip_shown: String,
    /// Handoff packets shown open in the thread view (`<tid>:<n>`).
    pub packets_open: std::collections::HashSet<String>,
    /// Options picked on an open question card that needs more than one press (several
    /// questions, or a multi-select one), keyed by request id: (question index, label).
    pub question_picks: HashMap<String, Vec<(usize, String)>>,
    /// Q2: the Fan out dialog, the group the compare page shows, and where Review's Back goes.
    pub fanout_dialog: FanoutDialog,
    pub compare: Option<String>,
    pub review_return: Option<Screen>,
    /// The Import session list is open.
    pub import_open: bool,
    /// A session being imported from the list: its thread opens when it exists.
    pub import_pending: Option<String>,
    // ---- phase 3 lane A (Q1 handoff, Q2 fan-out, Q3 import): add above this line ----
    // ----
    /// The global prompt library (every project).
    pub prompts_global: Vec<loom_core::prompts::Prompt>,
    /// The prompt picker, when open, and its search field.
    pub picker: Option<crate::view::prompts::Picker>,
    /// The laid-out widths of the two composers: the picker is as wide as the one it opens from.
    pub composer_w: f32,
    pub thread_composer_w: f32,
    /// The stopped revert's "Details" line is open (the hub's full explanation and the files).
    pub revert_details: bool,
    pub picker_query: TextEdit,
    /// The prompt add / edit form (in the picker or in Settings > Prompts).
    pub prompt_form: crate::view::prompts::PromptForm,
    /// The Context tab's new-todo field and its "blocks merge" box.
    pub todo_edit: TextEdit,
    pub todo_blocks: bool,
    /// Where desktop notifications go (the system; a recorder in tests).
    pub poster: Arc<dyn crate::notify::Poster>,
    /// What the last "Send test notification" did, said in Settings.
    pub notify_test: Option<crate::notify::TestResult>,
    /// A fixture scene's request to scroll an element into view on its first frame.
    pub reveal: Option<&'static str>,
    // ---- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line ----
}

impl UiState {
    pub fn blank() -> UiState {
        UiState {
            hub: None,
            inbox: Arc::new(Mutex::new(VecDeque::new())),
            waker: Arc::new(Mutex::new(None)),
            projects: Vec::new(),
            archived: Vec::new(),
            probes: Vec::new(),
            probed: false,
            current: None,
            views: HashMap::new(),
            sidebar: crate::rail::sidebar_pane(),
            inspector: crate::rail::rail_pane(),
            rail: crate::rail::RailMemory::default(),
            entry_seq: 0,
            screen: Screen::Main,
            tab: OverviewTab::Threads,
            settings_tab: SettingsTab::General,
            open_thread: None,
            thread_tab: ThreadTab::Chat,
            show_archived: false,
            draft: TextEdit::new(""),
            thread_draft: TextEdit::new(""),
            new_project: NewProject { explore: true, ..NewProject::default() },
            confirm: None,
            toasts: Vec::new(),
            toast_seq: 0,
            review: None,
            diff: DiffState::default(),
            home: PathBuf::new(),
            comment_draft: None,
            comment_edit: TextEdit::new(""),
            open_menu: None,
            route_pick: None,
            instr_edit: TextEdit::new(""),
            instr_loaded_for: None,
            name_edit: TextEdit::new(""),
            goal_edit: TextEdit::new(""),
            memory_file: None,
            memory_edit: TextEdit::new(""),
            memory_dirty: false,
            env_edit: TextEdit::new(""),
            setup_edit: TextEdit::new(""),
            settings_saved: None,
            sched_title: TextEdit::new(""),
            sched_prompt: TextEdit::new(""),
            sched_cron: TextEdit::new("0 9 * * 1"),
            sched_form: false,
            want_project: None,
            saved_prefs: None,
            prefs_saved_at: 0.0,
            fixture: false,
            clock: 0.0,
            field: crate::dither::Field::default(),
            notes: Vec::new(),
            reduced_motion: std::cell::Cell::new(false),
            launch: None,
            creating: false,
            welcomed: false,
            materialize: None,
            limits: Vec::new(),
            background_schedules: false,
            limits_minute: 0,
            badge: 0,
            strip_said: Vec::new(),
            strip_shown: String::new(),
            packets_open: std::collections::HashSet::new(),
            question_picks: HashMap::new(),
            fanout_dialog: FanoutDialog::default(),
            compare: None,
            review_return: None,
            import_open: false,
            import_pending: None,
            // ---- phase 3 lane A (Q1 handoff, Q2 fan-out, Q3 import): add above this line ----
            // ----
            prompts_global: Vec::new(),
            picker: None,
            composer_w: 0.0,
            thread_composer_w: 0.0,
            revert_details: false,
            picker_query: TextEdit::new(""),
            prompt_form: crate::view::prompts::PromptForm::default(),
            todo_edit: TextEdit::new(""),
            todo_blocks: false,
            poster: Arc::new(crate::notify::System),
            notify_test: None,
            reveal: None,
            // ---- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line ----
        }
    }

    /// Unix seconds "now": fixed in fixture scenes so captures are reproducible.
    pub fn now(&self) -> i64 {
        if self.fixture { crate::scenes::NOW } else { loom_core::now() }
    }

    pub fn send(&self, cmd: Command) {
        if let Some(h) = &self.hub {
            h.send(cmd);
        }
    }

    pub fn project(&self) -> Option<&Project> {
        let slug = self.current.as_deref()?;
        self.projects.iter().find(|p| p.slug == slug)
    }

    pub fn view(&self) -> Option<&ProjectView> {
        self.views.get(self.current.as_deref()?)
    }

    pub fn view_mut(&mut self) -> Option<&mut ProjectView> {
        let slug = self.current.clone()?;
        self.views.get_mut(&slug)
    }

    pub fn thread(&self, tid: &str) -> Option<&ThreadMeta> {
        self.view()?.threads.iter().find(|t| t.id == tid)
    }

    pub fn claude(&self) -> Option<&Probe> {
        self.probes.iter().find(|p| p.provider == "claude")
    }

    /// A problem with the CLI the current project depends on, once probing has finished.
    pub fn cli_problem(&self) -> Option<String> {
        if !self.probed {
            return None;
        }
        let want = self.project().map(|p| p.coordinator.provider.clone()).unwrap_or_else(|| "claude".into());
        match self.probes.iter().find(|p| p.provider == want) {
            Some(p) if p.usable() => None,
            Some(p) => Some(format!("{}: {}", want, if p.problems.is_empty() { "not found".to_owned() } else { p.problems.join("; ") })),
            None => Some(format!("{want}: not found")),
        }
    }

    /// The empty-project rule for the project in view, once its thread list is known (R6.23).
    pub fn fit_rail(&mut self) {
        let Some(v) = self.current.as_deref().and_then(|c| self.views.get(c)) else { return };
        if !v.threads_loaded {
            return;
        }
        let has = !v.threads.is_empty();
        self.rail.entered(&mut self.inspector, self.entry_seq, has);
    }

    /// The toolbar toggle and Cmd+Option+I: the user opens or closes the rail by hand.
    pub fn toggle_rail(&mut self) {
        self.rail.toggled(&mut self.inspector);
    }

    /// The layout and project worth remembering for the next launch.
    pub fn prefs(&self) -> UiPrefs {
        UiPrefs { last_project: self.current.clone(), sidebar_width: self.sidebar.width(), sidebar_open: self.sidebar.is_open(), inspector_width: self.inspector.width(), inspector_open: self.rail.saved_open(&self.inspector), welcomed: self.welcomed }
    }

    pub fn toast(&mut self, text: impl Into<String>) {
        self.toast_seq += 1;
        self.toasts.push(Toast { id: self.toast_seq, text: text.into(), due: self.clock + 5.0 });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    /// Put a named moment on a thread's chip, replacing any earlier one for that thread.
    pub fn note(&mut self, n: StripNote) {
        self.notes.retain(|x| !(x.slug == n.slug && x.tid == n.tid));
        self.notes.push(n);
    }

    /// Why a thread cannot continue on the other provider right now, in words (`None` = it can).
    /// The hub checks again when asked; this is what the control says beside itself.
    pub fn handoff_block(&self, t: &ThreadMeta) -> Option<String> {
        let to = loom_core::handoff::other_provider(&t.provider);
        if !self.probed {
            return Some(format!("Checking whether {to} is available…"));
        }
        let probe = match self.probes.iter().find(|p| p.provider == to) {
            Some(p) if p.usable() => None,
            Some(p) => Some(if p.problems.is_empty() { "not found".to_owned() } else { p.problems.join("; ") }),
            None => Some("not found".to_owned()),
        };
        if let Some(why) = probe {
            return Some(format!("{to} is not available here ({why}), so this thread cannot continue there."));
        }
        if self.handoff_preparing(&t.id) {
            return Some(format!("The handoff to {to} is being prepared."));
        }
        if matches!(t.state, ThreadState::Working | ThreadState::Landing) {
            return Some("Stop the thread or wait for its turn to end first.".into());
        }
        None
    }

    /// Is a handoff of this thread being prepared (its newest handoff item says so)?
    pub fn handoff_preparing(&self, tid: &str) -> bool {
        self.view().and_then(|v| v.transcripts.get(tid)).and_then(|items| items.iter().rev().find(|i| i.kind == "handoff")).is_some_and(|i| i.status == "preparing")
    }

    /// The comments on the thread under review.
    pub fn review_comments(&self) -> &[loom_core::comments::DiffComment] {
        let Some(r) = &self.review else { return &[] };
        self.view().and_then(|v| v.comments.get(&r.tid)).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Is this line of the diff under review on screen (in one of its file's hunks)?
    fn diff_has_line(&self, path: &str, side: rune_kit::diff::Side, line: u32) -> Option<usize> {
        let file = self.diff.file_index(path)?;
        self.diff.files()[file].hunks.iter().flat_map(|h| h.lines.iter()).any(|l| l.number(side) == Some(line)).then_some(file)
    }

    /// Where a comment sits in the diff as it is now, if its line is still there.
    pub fn comment_place(&self, c: &loom_core::comments::DiffComment) -> Option<(usize, rune_kit::diff::LineRef)> {
        let side = if c.side == "old" { rune_kit::diff::Side::Old } else { rune_kit::diff::Side::New };
        self.diff_has_line(&c.path, side, c.end_line).map(|file| (file, rune_kit::diff::LineRef::new(side, c.end_line)))
    }

    /// Put every comment (and the one being written) under its line in the diff.
    pub fn sync_annotations(&mut self) {
        use rune_kit::diff::{Annotation, LineRef, Side};
        let mut notes: Vec<Annotation> = self.review_comments().iter().filter_map(|c| self.comment_place(c).map(|(file, at)| Annotation::new(file, at, format!("c{}", c.id)))).collect();
        if let Some(d) = &self.comment_draft {
            let side = if d.side == "old" { Side::Old } else { Side::New };
            match self.diff.file_index(&d.path) {
                Some(file) => notes.push(Annotation::new(file, LineRef::new(side, d.end_line), "draft")),
                None => self.comment_draft = None,
            }
        }
        self.diff.set_annotations(notes);
    }

    /// Start a comment on the lines the diff's "+" stands for.
    pub fn begin_comment(&mut self, range: rune_kit::diff::LineRange) {
        use rune_kit::diff::Side;
        let Some(f) = self.diff.files().get(range.file) else { return };
        let (a, b) = if range.start.line <= range.end.line { (range.start, range.end) } else { (range.end, range.start) };
        let line_text = f.hunks.iter().flat_map(|h| h.lines.iter()).find(|l| l.number(a.side) == Some(a.line)).map(|l| l.text.clone()).unwrap_or_default();
        self.comment_draft = Some(CommentDraft { path: f.path().to_owned(), side: if a.side == Side::Old { "old" } else { "new" }.into(), line: a.line, end_line: b.line, line_text });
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
        self.send(Command::AddComment { slug, tid, path: d.path, side: d.side, line: d.line, end_line: d.end_line, line_text: d.line_text, text });
        self.cancel_comment();
    }

    /// Ask the hub to revert a thread to a checkpoint. Any earlier "stopped" explanation goes.
    pub fn revert(&mut self, tid: &str, id: u64, what: loom_core::checkpoint::RevertWhat) {
        let Some(slug) = self.current.clone() else { return };
        self.revert_details = false;
        if let Some(v) = self.view_mut() {
            v.revert_blocked = None;
        }
        self.send(Command::Revert { slug, tid: tid.to_owned(), id, what });
    }

    pub fn select_project(&mut self, slug: &str) {
        if self.current.as_deref() != Some(slug) {
            self.current = Some(slug.to_owned());
            self.entry_seq += 1;
            self.fit_rail();
            self.open_thread = None;
            self.review = None;
            self.screen = Screen::Main;
            self.instr_loaded_for = None;
            self.memory_file = None;
        }
        self.send(Command::OpenProject { slug: slug.to_owned() });
    }

    pub fn open_thread(&mut self, tid: &str) {
        if self.open_thread.as_deref() != Some(tid) {
            self.thread_tab = ThreadTab::Chat;
        }
        self.open_thread = Some(tid.to_owned());
        self.tab = OverviewTab::Threads;
        self.rail.opened(&mut self.inspector);
        self.thread_draft.clear();
        if let Some(slug) = self.current.clone() {
            self.send(Command::OpenThread { slug, tid: tid.to_owned() });
        }
        if let Some(v) = self.view_mut() {
            v.attention = false;
        }
    }

    /// Send the conversation composer's draft to the coordinator: Enter (`Steer`), Cmd+Enter
    /// (`Interrupt`) or Option+Enter (`Queue`).
    pub fn submit(&mut self, mode: loom_core::hub::SendMode) {
        let text = self.draft.text.trim().to_owned();
        let Some(slug) = self.current.clone() else { return };
        if text.is_empty() {
            return;
        }
        self.draft.clear();
        self.send(Command::SendUserWith { slug, text, mode });
    }

    /// Send the thread composer's draft straight to the open thread (never through the
    /// coordinator), in one of the three send modes.
    pub fn submit_thread(&mut self, mode: loom_core::hub::SendMode) {
        let text = self.thread_draft.text.trim().to_owned();
        let (Some(slug), Some(tid)) = (self.current.clone(), self.open_thread.clone()) else { return };
        if text.is_empty() {
            return;
        }
        self.thread_draft.clear();
        self.send(Command::SendThreadWith { slug, tid, text, mode });
    }

    /// The last saved value of a settings text field, as the field shows it.
    pub fn saved_setting(&self, f: SettingField) -> Option<String> {
        let p = self.project()?;
        Some(match f {
            SettingField::Name => p.name.clone(),
            SettingField::Goal => p.goal.clone(),
            SettingField::Instructions => self.view().map(|v| v.instructions.clone()).unwrap_or_default(),
            SettingField::Setup => p.repos.first().map(|r| r.setup_cmd.clone()).unwrap_or_default(),
            SettingField::Env => env_text(&p.env),
            SettingField::Memory => {
                let file = self.memory_file.as_deref()?;
                self.view()?.memory_files.iter().find(|(f, _)| f == file).map(|(_, t)| t.clone())?
            }
        })
    }

    fn setting_edit(&mut self, f: SettingField) -> &mut TextEdit {
        match f {
            SettingField::Name => &mut self.name_edit,
            SettingField::Goal => &mut self.goal_edit,
            SettingField::Instructions => &mut self.instr_edit,
            SettingField::Setup => &mut self.setup_edit,
            SettingField::Env => &mut self.env_edit,
            SettingField::Memory => &mut self.memory_edit,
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
            SettingField::Setup => &self.setup_edit.text,
            SettingField::Env => &self.env_edit.text,
            SettingField::Memory => &self.memory_edit.text,
        };
        match f {
            SettingField::Instructions | SettingField::Memory => *now != saved,
            _ => now.trim() != saved.trim(),
        }
    }

    /// Show "Saved" beside the setting with this key for a moment.
    pub fn mark_saved(&mut self, key: &str) {
        self.settings_saved = Some((key.to_owned(), self.clock + SAVED_MARK_SECS));
    }

    /// Whether the "Saved" mark of this setting is showing.
    pub fn saved_shown(&self, key: &str) -> bool {
        self.settings_saved.as_ref().is_some_and(|(k, due)| k == key && *due > self.clock)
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
        let patch = |patch: ProjectPatch| Command::UpdateProject { slug: slug.clone(), patch };
        let cmd = match f {
            SettingField::Name => {
                let name = self.name_edit.text.trim().to_owned();
                if name.is_empty() {
                    self.restore_setting(f);
                    return;
                }
                patch(ProjectPatch { name: Some(name), ..ProjectPatch::default() })
            }
            SettingField::Goal => patch(ProjectPatch { goal: Some(self.goal_edit.text.trim().to_owned()), ..ProjectPatch::default() }),
            SettingField::Instructions => {
                if self.instr_edit.text.chars().count() > INSTRUCTIONS_LIMIT {
                    return;
                }
                Command::SaveInstructions { slug: slug.clone(), text: self.instr_edit.text.clone() }
            }
            SettingField::Setup => {
                let mut repos = p.repos.clone();
                let Some(first) = repos.first_mut() else { return };
                first.setup_cmd = self.setup_edit.text.trim().to_owned();
                patch(ProjectPatch { repos: Some(repos), ..ProjectPatch::default() })
            }
            SettingField::Env => {
                let env: std::collections::BTreeMap<String, String> = self.env_edit.text.lines().filter_map(|l| l.trim().split_once('=')).filter(|(k, _)| !k.trim().is_empty()).map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned())).collect();
                // The field shows what was stored: one KEY=VALUE per line.
                self.env_edit = TextEdit::new(env_text(&env));
                patch(ProjectPatch { env: Some(env), ..ProjectPatch::default() })
            }
            SettingField::Memory => {
                let Some(file) = self.memory_file.clone() else { return };
                self.memory_dirty = false;
                Command::SaveMemoryFile { slug: slug.clone(), file, text: self.memory_edit.text.clone() }
            }
        };
        self.send(cmd);
        self.mark_saved(f.key());
    }

    /// Escape in a settings text field: put back the last saved value. False when there was
    /// nothing to put back (Escape then does what it does elsewhere: leaves the page).
    pub fn restore_setting(&mut self, f: SettingField) -> bool {
        if !self.setting_dirty(f) {
            return false;
        }
        let Some(saved) = self.saved_setting(f) else { return false };
        *self.setting_edit(f) = TextEdit::new(saved);
        if f == SettingField::Memory {
            self.memory_dirty = false;
        }
        true
    }

    /// Leaving the Settings page commits every field still being edited (a field removed from
    /// the view while focused gets no blur).
    pub fn leave_settings(&mut self) {
        for f in SettingField::ALL {
            self.commit_setting(f);
        }
        self.screen = Screen::Main;
    }

    /// Load the settings drafts from the current project (once per visit).
    pub fn load_settings_drafts(&mut self) {
        let Some(p) = self.project().cloned() else { return };
        if self.instr_loaded_for.as_deref() == Some(p.slug.as_str()) {
            return;
        }
        let instructions = self.view().map(|v| v.instructions.clone()).unwrap_or_default();
        self.instr_edit = TextEdit::new(instructions);
        self.name_edit = TextEdit::new(p.name.clone());
        self.goal_edit = TextEdit::new(p.goal.clone());
        self.env_edit = TextEdit::new(env_text(&p.env));
        self.setup_edit = TextEdit::new(p.repos.first().map(|r| r.setup_cmd.clone()).unwrap_or_default());
        self.instr_loaded_for = Some(p.slug);
    }

    /// Apply one hub event. Returns whether anything visible changed.
    pub fn apply(&mut self, ev: UiEvent) -> bool {
        match ev {
            UiEvent::UiPrefs(prefs) => {
                // Restore the window's layout and remember which project to reopen.
                if prefs.sidebar_width >= self.sidebar.min_width() {
                    self.sidebar = crate::rail::sidebar_pane().with_width(prefs.sidebar_width);
                }
                if prefs.inspector_width >= self.inspector.min_width() {
                    self.inspector = crate::rail::rail_pane().with_width(prefs.inspector_width);
                }
                self.sidebar.set_open(prefs.sidebar_open);
                self.inspector.set_open(prefs.inspector_open);
                self.want_project = prefs.last_project.clone();
                self.welcomed = prefs.welcomed;
                self.saved_prefs = Some(prefs);
            }
            UiEvent::Projects { active, archived } => {
                self.projects = active;
                self.archived = archived;
                for p in &self.projects {
                    self.views.entry(p.slug.clone()).or_default();
                }
                // Projects that were already here are not a first project.
                if !self.creating && !self.projects.is_empty() {
                    self.welcomed = true;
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
            UiEvent::Providers(p) => {
                self.probes = p;
                self.probed = true;
            }
            UiEvent::Project(p) => {
                self.views.entry(p.slug.clone()).or_default();
                match self.projects.iter_mut().find(|x| x.slug == p.slug) {
                    Some(x) => *x = p,
                    None => self.projects.insert(0, p),
                }
            }
            UiEvent::ProjectOpened { slug } => {
                // The first project ever created here: its name materialises in dither, once.
                if std::mem::take(&mut self.creating) && !self.welcomed {
                    self.welcomed = true;
                    if !self.reduced_motion.get() {
                        self.materialize = Some((slug.clone(), self.clock));
                    }
                }
                if self.current.as_deref() != Some(slug.as_str()) {
                    self.current = Some(slug);
                    self.entry_seq += 1;
                    self.fit_rail();
                    self.open_thread = None;
                    self.screen = Screen::Main;
                    self.instr_loaded_for = None;
                }
            }
            UiEvent::ProjectGone { slug } => {
                self.views.remove(&slug);
                if self.current.as_deref() == Some(slug.as_str()) {
                    self.current = None;
                    self.screen = Screen::Main;
                    self.open_thread = None;
                }
            }
            UiEvent::Conversation { slug, entries } => self.views.entry(slug).or_default().conv = entries,
            UiEvent::ConvEntry { slug, entry } => {
                let v = self.views.entry(slug).or_default();
                match v.conv.iter_mut().find(|e| e.n == entry.n) {
                    Some(e) => *e = entry,
                    None => v.conv.push(entry),
                }
            }
            UiEvent::CoordState { slug, busy, stream, stuck } => {
                let paced = !self.fixture && !self.reduced_motion.get();
                let v = self.views.entry(slug).or_default();
                if paced {
                    v.stream_pace.track(&v.stream, &stream);
                } else {
                    v.stream_pace.stop();
                }
                v.busy = busy;
                v.stream = stream;
                v.stuck = stuck;
            }
            UiEvent::Threads { slug, threads } => {
                let clock = self.clock;
                let v = self.views.entry(slug.clone()).or_default();
                // A turn that just completed is a moment worth naming on the strip.
                let mut done = Vec::new();
                for t in &threads {
                    let was_working = v.threads.iter().any(|old| old.id == t.id && old.state == ThreadState::Working);
                    let text = match t.state {
                        ThreadState::ReadyForReview => "finished: ready for review",
                        ThreadState::Idle if t.reason.is_empty() => "finished",
                        _ => continue,
                    };
                    if was_working {
                        done.push(StripNote { slug: slug.clone(), tid: t.id.clone(), text: text.to_owned(), tone: crate::strip::Tone::Good, finished: true, whole: false, at: clock, until: clock + crate::strip::FINISHED_SECS });
                    }
                }
                let first = v.threads_loaded && v.threads.is_empty() && !threads.is_empty();
                v.threads = threads;
                v.threads_loaded = true;
                for n in done {
                    self.note(n);
                }
                if self.current.as_deref() == Some(slug.as_str()) {
                    if first {
                        self.rail.first_thread(&mut self.inspector);
                    }
                    self.fit_rail();
                }
            }
            UiEvent::Activity { slug, items } => self.views.entry(slug).or_default().activity = items,
            UiEvent::Limits(limits) => self.limits = limits,
            UiEvent::Background(on) => self.background_schedules = on,
            // Only the background runner asks.
            UiEvent::Idle(_) => {}
            UiEvent::Checkpoints { slug, tid, items, files_note } => {
                self.views.entry(slug).or_default().checkpoints.insert(tid, CheckpointList { items, files_note });
            }
            UiEvent::RevertBlocked { slug, tid, text, changed } => {
                self.revert_details = false;
                self.views.entry(slug).or_default().revert_blocked = Some(RevertBlock { tid, text, changed });
            }
            UiEvent::CoordQueue { slug, items } => self.views.entry(slug).or_default().held = items,
            UiEvent::ThreadNote { slug, tid, text } => {
                let clock = self.clock;
                // A handoff reads as one sentence: "Fix tests handed off from claude to pi".
                let whole = text.starts_with("handed off ");
                self.note(StripNote { slug, tid, text, tone: crate::strip::Tone::Normal, finished: false, whole, at: clock, until: clock + crate::strip::NOTE_SECS });
            }
            UiEvent::CoordOutcome { slug, text } => {
                let until = self.clock + crate::strip::OUTCOME_SECS;
                self.views.entry(slug).or_default().outcome = Some((text, until));
            }
            UiEvent::Transcript { slug, tid, items } => {
                self.views.entry(slug).or_default().transcripts.insert(tid, items);
            }
            UiEvent::TranscriptItem { slug, tid, item } => {
                let items = self.views.entry(slug).or_default().transcripts.entry(tid).or_default();
                match items.iter_mut().find(|i| i.n == item.n) {
                    Some(i) => *i = item,
                    None => items.push(item),
                }
            }
            UiEvent::ThreadStream { slug, tid, text } => {
                let paced = !self.fixture && !self.reduced_motion.get();
                let v = self.views.entry(slug).or_default();
                let pace = v.stream_paces.entry(tid.clone()).or_default();
                if paced {
                    pace.track(v.streams.get(&tid).map_or("", String::as_str), &text);
                } else {
                    pace.stop();
                }
                v.streams.insert(tid, text);
            }
            UiEvent::Library { slug, items, clashes } => {
                self.views.entry(slug.clone()).or_default().library = items;
                if !clashes.is_empty() {
                    // Name clashes are never overwritten silently: ask.
                    if let Some(Confirm::Replace { names, .. }) = &mut self.confirm {
                        *names = clashes;
                    } else {
                        self.toast(format!("{} already in the library and not replaced.", loom_core::words::plural(clashes.len(), "file")));
                    }
                } else if matches!(self.confirm, Some(Confirm::Replace { .. })) {
                    self.confirm = None;
                }
            }
            UiEvent::Memory { slug, index, files, history } => {
                let v = self.views.entry(slug).or_default();
                v.memory_index = index;
                v.memory_files = files;
                v.memory_history = history;
                // Keep an open, unedited memory file in step with the hub.
                if let (Some(open), false) = (self.memory_file.clone(), self.memory_dirty) {
                    if let Some(text) = self.view().and_then(|v| v.memory_files.iter().find(|(f, _)| *f == open)).map(|(_, t)| t.clone()) {
                        if text != self.memory_edit.text {
                            self.memory_edit = TextEdit::new(text);
                        }
                    }
                }
            }
            UiEvent::Instructions { slug, text } => {
                self.views.entry(slug.clone()).or_default().instructions = text.clone();
                // The echo of a save leaves the field (and its caret) alone.
                if self.current.as_deref() == Some(slug.as_str()) && self.instr_loaded_for.is_some() && self.instr_edit.text != text {
                    self.instr_edit = TextEdit::new(text);
                }
            }
            UiEvent::Usage { slug, rows, meters } => {
                let v = self.views.entry(slug).or_default();
                v.usage = rows;
                v.meters = meters;
            }
            UiEvent::Schedules { slug, items } => self.views.entry(slug).or_default().schedules = items,
            UiEvent::Review { slug, tid, diff, blocker, merge_cmd } => {
                if self.current.as_deref() == Some(slug.as_str()) {
                    let files = rune_kit::diff::parse(&diff);
                    // A refresh of the same review keeps a comment that is being written.
                    if self.review.as_ref().is_none_or(|r| r.tid != tid) {
                        self.comment_draft = None;
                    }
                    self.review = Some(Review { tid, empty: files.is_empty(), blocker, merge_cmd });
                    self.diff = DiffState::new(files);
                    self.sync_annotations();
                }
            }
            UiEvent::Comments { slug, tid, items } => {
                self.views.entry(slug).or_default().comments.insert(tid, items);
                self.sync_annotations();
            }
            UiEvent::Fanouts { slug, groups, dirty, running } => {
                let v = self.views.entry(slug).or_default();
                v.fanouts = groups;
                v.dirty_repos = dirty;
                v.running = running;
            }
            UiEvent::Compare { slug, group, candidates } => {
                self.views.entry(slug).or_default().candidates.insert(group, candidates);
            }
            UiEvent::Imports { slug, rows, loading } => crate::view::import::on_imports(self, slug, rows, loading),
            // ---- phase 3 lane A (Q1 handoff, Q2 fan-out, Q3 import): add above this line ----
            // ----
            UiEvent::Prompts { slug: None, items } => self.prompts_global = items,
            UiEvent::Prompts { slug: Some(slug), items } => self.views.entry(slug).or_default().prompts = items,
            UiEvent::Todos { slug, items } => self.views.entry(slug).or_default().todos = items,
            // ---- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line ----
            UiEvent::Toast(text) => self.toast(text),
            UiEvent::Notify { slug, kind, title, body } => crate::bridge::notify(self, &slug, kind, &title, &body),
            UiEvent::Attention { slug } => {
                let closed = !self.inspector.is_open() || self.current.as_deref() != Some(slug.as_str());
                if closed {
                    self.views.entry(slug).or_default().attention = true;
                }
            }
        }
        true
    }
}

/// How long the "Saved" mark stays beside a setting, in seconds.
pub const SAVED_MARK_SECS: f64 = 2.0;

/// The Settings text fields that save on blur and on Enter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingField {
    Name,
    Goal,
    Instructions,
    Setup,
    Env,
    Memory,
}

impl SettingField {
    pub const ALL: [SettingField; 6] = [SettingField::Name, SettingField::Goal, SettingField::Instructions, SettingField::Setup, SettingField::Env, SettingField::Memory];

    /// The field's element key; its "Saved" mark is `settings-saved:<key>`.
    pub fn key(self) -> &'static str {
        match self {
            SettingField::Name => "settings-name",
            SettingField::Goal => "settings-goal",
            SettingField::Instructions => "settings-instructions-input",
            SettingField::Setup => "settings-setup",
            SettingField::Env => "settings-env",
            SettingField::Memory => "settings-memory-input",
        }
    }
}

/// Environment variables as the field shows them: one KEY=VALUE per line.
pub fn env_text(env: &std::collections::BTreeMap<String, String>) -> String {
    env.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("\n")
}
