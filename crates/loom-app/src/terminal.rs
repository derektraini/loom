//! The bottom terminal pane's state: one shell per context, kept alive while hidden, the row
//! cache the grid draws from, and where focus goes back to when the pane hides.
//!
//! Sessions live in a [`loom_term::Manager`] keyed by scope: `coord:<slug>:<repo>` for the
//! Coordinator of a repository, `thread:<slug>:<tid>` for a thread. A session starts lazily the
//! first time its context shows the pane. Switching views swaps which session the pane shows;
//! nothing is `cd`-ed behind the user's back. The IO thread parses output; [`poll`] samples only
//! the session on screen, at most once per frame, and copies the damaged rows out under a short
//! lock. The view shapes them into `Rc<GridRow>`s and keeps every unchanged row's `Rc`.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};

use loom_term::alacritty_terminal::grid::{Dimensions, Scroll};
use loom_term::alacritty_terminal::index::{Column, Point, Side};
use loom_term::alacritty_terminal::selection::{Selection, SelectionType};
use loom_term::alacritty_terminal::sync::FairMutex;
use loom_term::alacritty_terminal::term::{self, Term, TermMode, viewport_to_point};
use loom_term::alacritty_terminal::vte::ansi::Processor;
use loom_term::snapshot::{Cursor, Frame, Row};
use loom_term::{Foreground, Managed, Manager, Proxy, ScopeKey, Session, Spec};
use rune::{KeyEvent, Tx};

use crate::state::UiState;
use crate::theme;

/// The pane's root element (focus inside it means "the terminal has the keyboard").
pub const PANE_KEY: &str = "terminal";
pub use loom_term::{MAX_SPLIT_PANES, NavDir, PaneId, ScopeLayout, SplitDir, SplitNode};

/// The focusable grid (primary pane `0`; additional split panes use `terminal-grid:<id>`).
pub const GRID_KEY: &str = "terminal-grid";
/// Minimum width/height (points) a split pane must keep when splitting vertically/horizontally.
pub const SPLIT_MIN_W: f32 = 140.0;
pub const SPLIT_MIN_H: f32 = 64.0;
/// Resizes during a divider drag go to the PTY at most this often (30 Hz).
pub const RESIZE_EVERY: f64 = 1.0 / 30.0;

pub fn pane_grid_key(pane: PaneId) -> String {
    if pane == 0 { GRID_KEY.to_owned() } else { format!("{GRID_KEY}:{pane}") }
}
/// How often the header asks who holds the terminal (`tcgetpgrp`).
const STATUS_EVERY: f64 = 0.25;
/// Seconds after spawn before a shell with prompt output (and no bracketed paste) counts as ready.
const READY_SETTLE_SECS: f64 = 0.25;
/// Fallback seconds after spawn before a live shell counts as ready even without output.
const READY_FALLBACK_SECS: f64 = 1.5;
/// How often the background probe inspects shell process trees while the pane is open.
const PROBE_OPEN_EVERY: f64 = 2.0;
/// Calmer background probe cadence when the terminal pane is hidden.
const PROBE_HIDDEN_EVERY: f64 = 5.0;

/// A recorded screen for scenes and tests: an `alacritty_terminal::Term` fed a byte stream once,
/// with no PTY and no process.
pub struct Replay {
    term: Arc<FairMutex<Term<Proxy>>>,
    proxy: Proxy,
    cwd: PathBuf,
    size: Mutex<(u16, u16)>,
    /// Bytes "typed" into it, for tests that check what reached the shell.
    pub typed: Mutex<Vec<u8>>,
}

#[derive(Clone, Copy)]
struct Dims {
    cols: usize,
    lines: usize,
}

impl Dimensions for Dims {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

impl Replay {
    pub fn new(cwd: impl Into<PathBuf>, cols: u16, rows: u16, bytes: &[u8]) -> Replay {
        let proxy = Proxy::new(|| {});
        let config = term::Config { scrolling_history: loom_term::session::SCROLLBACK, ..Default::default() };
        let mut t = Term::new(config, &Dims { cols: cols.max(2) as usize, lines: rows.max(1) as usize }, proxy.clone());
        let mut p: Processor = Processor::new();
        p.advance(&mut t, bytes);
        Replay { term: Arc::new(FairMutex::new(t)), proxy, cwd: cwd.into(), size: Mutex::new((cols, rows)), typed: Mutex::new(Vec::new()) }
    }

    /// Feed simulated ANSI bytes into an in-memory replay screen (used by the Tour sandbox).
    pub fn feed(&self, bytes: &[u8]) {
        let mut t = self.term.lock();
        let mut p: Processor = Processor::new();
        p.advance(&mut *t, bytes);
    }
}

/// A session the pane can show: a real shell, or a recorded screen.
pub enum Source {
    Live(Session),
    Replay(Replay),
}

impl Managed for Source {
    fn busy(&self) -> bool {
        matches!(self.foreground(), Foreground::Busy { .. })
    }
    fn end(&self) {
        if let Source::Live(s) = self {
            s.kill();
        }
    }
}

impl Source {
    pub fn term(&self) -> &Arc<FairMutex<Term<Proxy>>> {
        match self {
            Source::Live(s) => s.term(),
            Source::Replay(r) => &r.term,
        }
    }
    pub fn proxy(&self) -> &Proxy {
        match self {
            Source::Live(s) => s.proxy(),
            Source::Replay(r) => &r.proxy,
        }
    }
    pub fn cwd(&self) -> &Path {
        match self {
            Source::Live(s) => s.cwd(),
            Source::Replay(r) => &r.cwd,
        }
    }
    pub fn write(&self, bytes: Vec<u8>) {
        match self {
            Source::Live(s) => s.write(bytes),
            Source::Replay(r) => r.typed.lock().unwrap_or_else(|e| e.into_inner()).extend(bytes),
        }
    }
    pub fn size(&self) -> (u16, u16) {
        match self {
            Source::Live(s) => s.size(),
            Source::Replay(r) => *r.size.lock().unwrap_or_else(|e| e.into_inner()),
        }
    }
    pub fn resize(&self, cols: u16, rows: u16) -> bool {
        match self {
            Source::Live(s) => s.resize(cols, rows),
            Source::Replay(r) => {
                let mut size = r.size.lock().unwrap_or_else(|e| e.into_inner());
                let (cols, rows) = (cols.max(2), rows.max(1));
                if *size == (cols, rows) {
                    return false;
                }
                *size = (cols, rows);
                r.term.lock().resize(Dims { cols: cols as usize, lines: rows as usize });
                true
            }
        }
    }
    pub fn pid(&self) -> Option<i32> {
        match self {
            Source::Live(s) => Some(s.pid()),
            Source::Replay(_) => None,
        }
    }
    pub fn foreground(&self) -> Foreground {
        match self {
            Source::Live(s) => s.foreground(),
            Source::Replay(_) => Foreground::Idle,
        }
    }
    pub fn exit_code(&self) -> Option<Option<i32>> {
        match self {
            Source::Live(s) => s.exit().map(|e| e.code),
            Source::Replay(_) => None,
        }
    }
    pub fn snapshot(&self, full: bool) -> Frame {
        self.proxy().take_wake();
        loom_term::snapshot::take(&mut self.term().lock(), full)
    }
    pub fn interrupt(&self) {
        self.write(vec![0x03]);
    }
    pub fn clear(&self) {
        match self {
            Source::Live(s) => s.clear(),
            Source::Replay(r) => {
                use loom_term::alacritty_terminal::vte::ansi::{ClearMode, Handler};
                let mut t = r.term.lock();
                t.clear_screen(ClearMode::Saved);
                t.clear_screen(ClearMode::All);
            }
        }
    }
    /// Plain text of the visible screen.
    pub fn screen_text(&self) -> String {
        loom_term::snapshot::screen_text(&self.term().lock())
    }
}

/// Who holds the shown session, as the header says it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Idle,
    Busy(String),
    Exited(Option<i32>),
    FolderRemoved,
}

/// Why a staged command was copied instead of typed into a non-bracketed shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StagedCopyReason {
    /// Multi-line command while `TermMode::BRACKETED_PASTE` is off.
    Multiline,
    /// Command contains C0/DEL/ESC control characters while `TermMode::BRACKETED_PASTE` is off.
    ControlChars,
}

/// A transient one-line hint shown in the terminal header after a prose Run/Stage action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hint {
    /// A risky, multi-line, or ⌥-clicked command was typed without pressing Return.
    Staged,
    /// A staged command could not be safely typed because the shell has bracketed paste off, so
    /// it was copied to the clipboard instead.
    StagedCopied(StagedCopyReason),
    /// The shell was busy, so the command was copied to the clipboard instead of typed.
    BusyCopied(String),
}

/// A prose Run/Stage command waiting for a live shell to print its prompt / enable
/// bracketed paste before writing to the PTY.
#[derive(Clone, Debug)]
pub struct PendingRun {
    pub key: ScopeKey,
    pub text: String,
    pub stage: bool,
}

/// An open inline-command action menu (`loom-run:` span in prose).
#[derive(Clone, Debug)]
pub struct ProseRunMenu {
    pub spec: loom_core::runnable::RunSpec,
    pub cwd: Option<PathBuf>,
    pub at: rune::PointerPress,
}

/// One screen row and its shaped grid row, rebuilt only when what it draws changed.
pub struct Slot {
    pub raw: Row,
    /// Bumps each time `raw` is replaced.
    pub stamp: u64,
    /// `(what it was built from, the row)`.
    pub built: RefCell<Option<(u64, std::rc::Rc<rune::GridRow>)>>,
}

/// What the grid shows of one session.
#[derive(Default)]
pub struct Screen {
    pub cols: u16,
    pub slots: Vec<Slot>,
    pub cursor: Option<Cursor>,
    pub selection: Option<loom_term::snapshot::Selection>,
    pub display_offset: usize,
    pub modes: loom_term::snapshot::FrameModes,
    stamp: u64,
}

impl Screen {
    pub fn apply(&mut self, f: Frame) {
        if f.full || self.slots.len() != f.lines as usize || self.cols != f.cols {
            while self.slots.len() > f.lines as usize {
                self.slots.pop();
            }
            while self.slots.len() < f.lines as usize {
                self.slots.push(Slot { raw: Row::default(), stamp: 0, built: RefCell::new(None) });
            }
        }
        self.cols = f.cols;
        for (line, raw) in f.rows {
            if let Some(slot) = self.slots.get_mut(line as usize) {
                self.stamp += 1;
                slot.raw = raw;
                slot.stamp = self.stamp;
            }
        }
        self.cursor = f.cursor;
        self.selection = f.selection;
        self.display_offset = f.display_offset;
        self.modes = f.modes;
    }

    /// All visible text, one line per row (tests, scenes).
    pub fn text(&self) -> String {
        self.slots.iter().map(|s| s.raw.text.trim_end()).collect::<Vec<_>>().join("\n").trim_end().to_owned()
    }
}

/// Keyboard focus state for the bottom terminal pane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TermFocus {
    /// Any terminal grid pane has the keyboard (drawn cursor: block when focused, outline when not).
    pub grid: bool,
    /// Mirrors Rune's `tx.focus_within(PANE_KEY)`: updated strictly by `on_focus_within_change`
    /// and `on_focus_change` so the solid block cursor never disagrees with shortcut routing.
    pub within: bool,
}

/// Whether the active pane's next sample needs a partial or full screen snapshot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SampleState {
    Clean,
    Dirty,
    #[default]
    NeedFull,
}

impl SampleState {
    pub fn mark_dirty(&mut self) {
        if *self == Self::Clean {
            *self = Self::Dirty;
        }
    }
    pub fn mark_full(&mut self) {
        *self = Self::NeedFull;
    }
    pub fn clear(&mut self) {
        *self = Self::Clean;
    }
    pub fn needs_full(self) -> bool {
        self == Self::NeedFull
    }
    pub fn is_dirty(self) -> bool {
        self != Self::Clean
    }
}

/// Transient toolbar/divider chrome flags for the bottom terminal pane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TermChrome {
    /// A hidden session of this project runs a job (the toolbar button's dot).
    pub busy_hidden: bool,
    /// True while the pointer hovers the top resize gap above the terminal card.
    pub resize_hovered: bool,
}

/// A drag selection (or reported drag) in progress.
#[derive(Clone, Copy, Debug)]
pub struct Drag {
    pub ty: SelectionType,
    pub moved: bool,
    /// The program asked for mouse reporting, so this press, drag and release go to it and never
    /// select (⇧ keeps the local selection).
    pub reported: bool,
}

/// The pane, its sessions and their screens.
pub struct Terminal {
    pub open: bool,
    /// The pane's height in points, header included (`UiPrefs.terminal_height`).
    pub height: f32,
    /// Which Option key(s) act as Meta (`ESC` prefix) in the terminal grid (`UiPrefs.terminal_option_as_alt`).
    pub option_as_alt: loom_core::model::TerminalOptionAsAlt,
    /// Bitmask of physically held Option keys (`ALT_LEFT` / `ALT_RIGHT`) while focused.
    alt_held: u8,
    pub manager: Manager<Source>,
    pub screens: HashMap<ScopeKey, Screen>,
    /// Per-base-scope split layout tree (defaults to a single pane `0`).
    pub layouts: HashMap<ScopeKey, ScopeLayout>,
    /// The active pane's full scope key (`base` or `base#<pane>`).
    pub shown: Option<ScopeKey>,
    /// Which split pane currently holds keyboard focus (`None` when terminal is unfocused).
    pub focused_pane: Option<PaneId>,
    /// Laid-out rects (`[x, y, w, h]`) of the currently visible scope's split panes.
    pub pane_rects: HashMap<PaneId, [f32; 4]>,
    /// The grid size the layout asks for (cols, rows) for the active pane.
    pub want: (u16, u16),
    /// Per-pane desired grid sizes (cols, rows).
    want_by_key: HashMap<ScopeKey, (u16, u16)>,
    /// The cell size the view measured (points).
    pub cell: (f32, f32),
    pub last_resize: f64,
    last_resize_by_key: HashMap<ScopeKey, f64>,
    status_at: f64,
    pub status: Status,
    pub chrome: TermChrome,
    /// Where the keyboard was before ⌘J took it.
    pub focus_return: Option<String>,
    pub focus: TermFocus,
    /// Deferred focus request for fixture scenes that mount open and focused.
    pub want_focus: bool,
    /// Why the shell did not start, for the active pane.
    pub error: Option<(ScopeKey, String)>,
    /// Per-pane spawn errors.
    pub errors: HashMap<ScopeKey, String>,
    /// Next-sample dirtiness for the active pane.
    pub sample: SampleState,
    need_full_keys: HashSet<ScopeKey>,
    dirty_keys: HashSet<ScopeKey>,
    /// Wheel travel not yet a whole line.
    pub wheel: f32,
    wheel_by_key: HashMap<ScopeKey, f32>,
    pub drag: Option<Drag>,
    /// The cell (pane, column, row) last reported to a mouse-reporting program, so motion inside
    /// one cell sends nothing.
    mouse_cell: Option<(PaneId, usize, usize)>,
    /// The theme the view last drew in (`view::view` sets it): what colour queries are answered for.
    pub dark: std::cell::Cell<Option<bool>>,
    palette: Option<loom_term::Palette>,
    palette_dark: Option<bool>,
    /// The right-click menu's anchor (window points).
    pub context: Option<rune::PointerPress>,
    /// The inline prose command (`loom-run:`) menu, if open.
    pub prose_menu: Option<ProseRunMenu>,
    /// Transient header hint after a prose Run/Stage action (`Staged`, `StagedCopied`, or `BusyCopied`).
    pub hint: Option<Hint>,
    /// Prose Run/Stage command waiting for a live shell to become ready.
    pub pending_run: Option<PendingRun>,
    /// When each live session was spawned, used to decide readiness independently of click timing.
    spawned_at: HashMap<ScopeKey, std::time::Instant>,
    /// Live sessions that have already reached ready (bracketed paste on, prompt output settled,
    /// or fallback timeout elapsed).
    ready_sessions: HashSet<ScopeKey>,
    /// An IME composition, drawn underlined at the cursor.
    pub preedit: String,
    /// Per project, the Coordinator's repository (`coord:<slug>:<repo>`).
    pub coord_repo: HashMap<String, String>,
    /// Active commands detected off the UI thread (catches foreground and background jobs).
    pub active_commands: HashMap<ScopeKey, loom_core::procs::ActiveCommand>,
    /// Resolved-thread scopes whose busy shell we already kept with a toast (avoid repeats).
    pub resolved_kept_notified: HashSet<ScopeKey>,
    /// Resolved-thread scopes opened by the user after resolution (never auto-ended).
    pub user_opened_resolved: HashSet<ScopeKey>,
    /// Resolved-thread scopes whose idle shell was auto-ended (`ensure` will not restart them
    /// until the user explicitly opens or restarts the terminal).
    pub ended_resolved: HashSet<ScopeKey>,
    probe_rx: Option<mpsc::Receiver<HashMap<ScopeKey, loom_core::procs::ActiveCommand>>>,
    probe_at: f64,
    /// Cached git branch per checkout directory (`(checked_at, branch)`), refreshed every
    /// `PROBE_OPEN_EVERY` seconds by reading `.git/HEAD` directly with no subprocess spawn.
    branch_cache: RefCell<HashMap<PathBuf, (f64, Option<String>)>>,
}

impl Default for Terminal {
    fn default() -> Self {
        Terminal {
            open: false,
            height: theme::TERM_HEIGHT,
            option_as_alt: loom_core::model::TerminalOptionAsAlt::default(),
            alt_held: 0,
            manager: Manager::new(),
            screens: HashMap::new(),
            layouts: HashMap::new(),
            shown: None,
            focused_pane: None,
            pane_rects: HashMap::new(),
            want: (0, 0),
            want_by_key: HashMap::new(),
            cell: (7.2, theme::TERM_CELL_H),
            last_resize: f64::NEG_INFINITY,
            last_resize_by_key: HashMap::new(),
            status_at: f64::NEG_INFINITY,
            status: Status::Idle,
            chrome: TermChrome::default(),
            focus_return: None,
            focus: TermFocus::default(),
            want_focus: false,
            error: None,
            errors: HashMap::new(),
            sample: SampleState::NeedFull,
            need_full_keys: HashSet::new(),
            dirty_keys: HashSet::new(),
            wheel: 0.0,
            wheel_by_key: HashMap::new(),
            drag: None,
            mouse_cell: None,
            dark: std::cell::Cell::new(None),
            palette: None,
            palette_dark: None,
            context: None,
            prose_menu: None,
            hint: None,
            pending_run: None,
            spawned_at: HashMap::new(),
            ready_sessions: HashSet::new(),
            preedit: String::new(),
            coord_repo: HashMap::new(),
            active_commands: HashMap::new(),
            resolved_kept_notified: HashSet::new(),
            user_opened_resolved: HashSet::new(),
            ended_resolved: HashSet::new(),
            probe_rx: None,
            probe_at: f64::NEG_INFINITY,
            branch_cache: RefCell::new(HashMap::new()),
        }
    }
}

impl Terminal {
    pub fn source(&self) -> Option<&Source> {
        self.manager.get(self.shown.as_ref()?)
    }
    pub fn screen(&self) -> Option<&Screen> {
        self.screens.get(self.shown.as_ref()?)
    }
    pub fn screen_for(&self, key: &ScopeKey) -> Option<&Screen> {
        self.screens.get(key)
    }
    pub fn source_for(&self, key: &ScopeKey) -> Option<&Source> {
        self.manager.get(key)
    }
    pub fn error_for(&self, key: &ScopeKey) -> Option<&str> {
        self.errors
            .get(key)
            .map(String::as_str)
            .or_else(|| self.error.as_ref().filter(|(k, _)| k == key).map(|(_, e)| e.as_str()))
    }
    pub fn layout(&self, base: &ScopeKey) -> Option<&ScopeLayout> {
        self.layouts.get(base)
    }
    pub fn is_scope_busy(&self, key: &ScopeKey) -> bool {
        self.active_commands.contains_key(key) || self.manager.get(key).is_some_and(Managed::busy)
    }
    /// Current git branch for `cwd`, cached for `PROBE_OPEN_EVERY` seconds.
    pub fn cached_git_branch(&self, cwd: &Path, clock: f64) -> Option<String> {
        if let Some((at, b)) = self.branch_cache.borrow().get(cwd) && clock - *at < PROBE_OPEN_EVERY { return b.clone(); }
        let branch = read_git_branch(cwd);
        self.branch_cache.borrow_mut().insert(cwd.to_path_buf(), (clock, branch.clone()));
        branch
    }
}

/// Read the checked-out branch from `<dir>/.git/HEAD` (including worktree `gitdir:` files) with no subprocesses.
pub fn read_git_branch(dir: &Path) -> Option<String> {
    let dot_git = dir.join(".git");
    let git_dir = if dot_git.is_dir() { dot_git } else if dot_git.is_file() {
        let raw = std::fs::read_to_string(&dot_git).ok()?;
        let p = Path::new(raw.trim().strip_prefix("gitdir:")?.trim());
        if p.is_absolute() { p.to_path_buf() } else { dir.join(p) }
    } else { return None; };
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let line = head.trim();
    if let Some(b) = line.strip_prefix("ref: refs/heads/") { return (!b.is_empty()).then(|| b.to_owned()); }
    (line.len() >= 7 && line.bytes().all(|b| b.is_ascii_hexdigit())).then(|| line[..7].to_owned())
}

/// Where the pane's session for the current view lives: its scope, its folder, and what the
/// header calls it ("Coordinator" or the thread's title, never its id).
#[derive(Clone, Debug, PartialEq)]
pub struct Scope {
    pub key: ScopeKey,
    pub cwd: PathBuf,
    pub name: String,
    pub branch: Option<String>,
    pub env: Vec<(String, String)>,
}

/// The scope of the view on screen, or `None` with no project open.
pub fn scope(s: &UiState) -> Option<Scope> {
    let p = s.project()?;
    let active_tid = if s.screen == crate::state::Screen::Review {
        s.review.as_ref().map(|r| r.tid.as_str()).or(s.open_thread.as_deref())
    } else {
        s.open_thread.as_deref()
    };
    if let Some(t) = active_tid.and_then(|tid| s.thread(tid)) {
        let mut env = vec![("LOOM_THREAD_ID".to_owned(), t.id.clone())];
        if let Some(offset) = t.port_offset() {
            env.push(("LOOM_PORT_OFFSET".to_owned(), offset.to_string()));
        }
        let cwd = PathBuf::from(&t.cwd);
        let branch = if s.harness.fixture { t.branch().map(str::to_owned) } else { s.terminal.cached_git_branch(&cwd, s.clock).or_else(|| t.branch().map(str::to_owned)) };
        return Some(Scope { key: ScopeKey::thread(&p.slug, &t.id), cwd, name: t.title.clone(), branch, env });
    }
    let wanted = s.terminal.coord_repo.get(&p.slug);
    let repo = wanted.and_then(|w| p.repos.iter().find(|r| &r.name == w)).or_else(|| p.repos.first());
    Some(match repo {
        Some(r) => {
            let cwd = PathBuf::from(&r.path);
            let fallback = (!r.base.trim().is_empty()).then(|| r.base.clone());
            let branch = if s.harness.fixture { fallback } else { s.terminal.cached_git_branch(&cwd, s.clock).or(fallback) };
            Scope { key: ScopeKey::coord(&p.slug, &r.name), cwd, name: "Coordinator".into(), branch, env: Vec::new() }
        }
        None => Scope { key: ScopeKey::coord(&p.slug, ""), cwd: s.home.join("projects").join(&p.slug), name: "Coordinator".into(), branch: None, env: Vec::new() },
    })
}

/// The pane's height for a centre of `centre` points: the saved height, kept between the minimum
/// and what leaves the page `TERM_PAGE_KEEP` (the terminal yields before the page does).
pub fn fitted_height(saved: f32, centre: f32) -> f32 {
    let max = (centre - theme::TERM_PAGE_KEEP - theme::TERM_GAP).max(0.0);
    saved.clamp(theme::TERM_MIN.min(max), max)
}

fn is_thread_resolved(s: &UiState, key: &ScopeKey) -> bool {
    let Some(tid) = key.thread_id() else { return false };
    s.views.get(key.project()).and_then(|v| v.threads.iter().find(|t| t.id == tid)).is_some_and(|t| t.state.kind() == loom_core::model::StateKind::Resolved)
}

/// Start the scope's primary shell if it has none. Errors are kept for the header.
fn ensure(s: &mut UiState, sc: &Scope) {
    ensure_key(s, sc, &sc.key);
}

fn desired_size(s: &UiState, key: &ScopeKey) -> (u16, u16) {
    match s.terminal.want_by_key.get(key).copied().unwrap_or(s.terminal.want) {
        (0, _) | (_, 0) => (80, 15),
        w => w,
    }
}

/// Start a specific pane's shell (`base` or `base#<pane>`) if it has none.
fn ensure_key(s: &mut UiState, sc: &Scope, key: &ScopeKey) {
    if s.terminal.manager.contains(key) || s.terminal.errors.contains_key(key) || s.terminal.error.as_ref().is_some_and(|(k, _)| k == key) {
        return;
    }
    if s.is_tour_slug(key.project()) {
        let (cols, rows) = desired_size(s, key);
        install_replay(s, key.clone(), Replay::new(&sc.cwd, cols, rows, loom_core::tour::TOUR_TERMINAL_BANNER));
        s.terminal.ready_sessions.insert(key.clone());
        return;
    }
    if s.terminal.ended_resolved.contains(key) {
        if s.terminal.shown.as_ref() == Some(key) {
            s.terminal.status = if sc.cwd.is_dir() { Status::Exited(None) } else { Status::FolderRemoved };
        }
        return;
    }
    if !sc.cwd.is_dir() {
        s.terminal.errors.insert(key.clone(), "Folder removed".into());
        if s.terminal.shown.as_ref() == Some(key) {
            s.terminal.status = Status::FolderRemoved;
            s.terminal.error = Some((key.clone(), "Folder removed".into()));
        }
        return;
    }
    spawn_live_session(s, sc, key);
}

fn spawn_live_session(s: &mut UiState, sc: &Scope, key: &ScopeKey) {
    let (cols, rows) = desired_size(s, key);
    let waker = s.waker.clone();
    let wake = move || {
        if let Some(w) = waker.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            w();
        }
    };
    let mut spec = Spec::new(&sc.cwd).size(cols, rows);
    spec.cell_w = s.terminal.cell.0.round() as u16;
    spec.cell_h = s.terminal.cell.1.round() as u16;
    spec.env = sc.env.clone();
    spec.palette = s.terminal.palette;
    match Session::spawn(spec, wake) {
        Ok(session) => {
            s.terminal.manager.insert(key.clone(), Source::Live(session));
            s.terminal.screens.remove(key);
            s.terminal.spawned_at.insert(key.clone(), std::time::Instant::now());
            s.terminal.ready_sessions.remove(key);
            s.terminal.need_full_keys.insert(key.clone());
            if s.terminal.shown.as_ref() == Some(key) {
                s.terminal.sample.mark_full();
            }
            s.terminal.probe_at = f64::NEG_INFINITY;
            if is_thread_resolved(s, key) {
                s.terminal.user_opened_resolved.insert(key.clone());
            }
        }
        Err(e) => {
            let msg = e.to_string();
            s.terminal.errors.insert(key.clone(), msg.clone());
            if s.terminal.shown.as_ref() == Some(key) {
                s.terminal.error = Some((key.clone(), msg));
            }
        }
    }
}

/// Drain any completed background process-tree probe and schedule the next one off the UI thread.
fn poll_active_probe(s: &mut UiState, clock: f64) -> bool {
    let mut changed = false;
    if let Some(rx) = &s.terminal.probe_rx {
        match rx.try_recv() {
            Ok(fresh) => {
                s.terminal.probe_rx = None;
                // Keep Replay overrides (tests/scenes) while replacing live-session entries.
                let replay_keys: HashSet<ScopeKey> = s.terminal.manager.iter().filter(|(_, src)| src.pid().is_none()).map(|(k, _)| k.clone()).collect();
                let mut next: HashMap<ScopeKey, loom_core::procs::ActiveCommand> = s.terminal.active_commands.iter().filter(|(k, _)| replay_keys.contains(*k)).map(|(k, v)| (k.clone(), v.clone())).collect();
                for (k, v) in fresh {
                    if s.terminal.manager.contains(&k) {
                        next.insert(k, v);
                    }
                }
                if next != s.terminal.active_commands {
                    s.terminal.active_commands = next;
                    s.terminal.status_at = f64::NEG_INFINITY;
                    changed = true;
                }
                changed |= reconcile_resolved_shells(s);
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                s.terminal.probe_rx = None;
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }
    let interval = if s.terminal.open { PROBE_OPEN_EVERY } else { PROBE_HIDDEN_EVERY };
    if s.terminal.probe_rx.is_none() && clock - s.terminal.probe_at >= interval {
        let live_pids: Vec<(ScopeKey, i32)> = s.terminal.manager.iter().filter_map(|(k, src)| (src.exit_code().is_none()).then(|| src.pid().map(|pid| (k.clone(), pid))).flatten()).collect();
        if !live_pids.is_empty() {
            s.terminal.probe_at = clock;
            let (tx_probe, rx_probe) = mpsc::channel();
            let waker = s.waker.clone();
            if std::thread::Builder::new()
                .name("loom-term-probe".into())
                .spawn(move || {
                    let active = loom_core::procs::active_commands_for(&live_pids);
                    let _ = tx_probe.send(active);
                    let w = waker.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    if let Some(w) = w {
                        w();
                    }
                })
                .is_ok()
            {
                s.terminal.probe_rx = Some(rx_probe);
            }
        }
    }
    changed
}

/// Tell every session the colours the view drew in, so OSC 4/10/11 queries (a TUI deciding
/// whether the terminal is dark or light) are answered from Loom's own palette, hidden panes
/// included. Runs on a theme change only.
fn sync_palette(s: &mut UiState) {
    let Some(dark) = s.terminal.dark.get().filter(|d| s.terminal.palette_dark != Some(*d)) else { return };
    let p = theme::terminal_palette(&theme::kit(dark));
    let rgb = |c| theme::to_srgb8(c);
    let palette = loom_term::Palette { fg: rgb(p.fg), bg: rgb(p.bg), cursor: rgb(p.cursor), ansi: p.ansi.map(rgb) };
    s.terminal.palette_dark = Some(dark);
    s.terminal.palette = Some(palette);
    for (_, src) in s.terminal.manager.iter() {
        src.proxy().set_palette(palette);
    }
}

/// `AppSpec::poll`'s share: follow the view's scope, start its shell, resize (throttled), and
/// sample the shown session's damage. True when the pane must redraw.
pub fn poll(s: &mut UiState, clock: f64, tx: &mut Tx) -> bool {
    sync_palette(s);
    let mut changed = poll_active_probe(s, clock);
    if !s.terminal.open {
        if !s.terminal.manager.is_empty() && clock - s.terminal.status_at >= STATUS_EVERY * 2.0 {
            s.terminal.status_at = clock;
            let slug = s.current.clone().unwrap_or_default();
            let busy = s.terminal.manager.keys().iter().any(|k| k.project() == slug && s.terminal.is_scope_busy(k));
            changed |= busy != s.terminal.chrome.busy_hidden;
            s.terminal.chrome.busy_hidden = busy;
            tx.wake_at(clock + STATUS_EVERY * 2.0);
        }
        return changed;
    }
    let Some(sc) = scope(s) else { return changed };
    let (leaves, active_pane) = match s.terminal.layouts.get(&sc.key) {
        Some(l) => (l.leaves(), l.active),
        None => (vec![0], 0),
    };
    let active_key = sc.key.with_pane(active_pane);
    changed |= switch_shown_pane(s, &sc, &active_key);
    if s.terminal.chrome.busy_hidden {
        s.terminal.chrome.busy_hidden = false;
        changed = true;
    }
    for &pane in &leaves {
        s.terminal.manager.touch(&sc.key.with_pane(pane));
    }
    for &pane in &leaves {
        let key = sc.key.with_pane(pane);
        changed |= poll_leaf_pane(s, &sc, &key, key == active_key, clock, tx);
    }
    if s.terminal.pending_run.as_ref().is_some_and(|p| p.key == active_key) {
        if session_ready(s, &active_key) {
            if let Some(p) = s.terminal.pending_run.take() {
                deliver(s, &p.key, &p.text, p.stage, tx);
                changed = true;
            }
        } else {
            tx.wake_at(clock + 0.05);
        }
    }
    changed |= poll_active_status(s, &active_key, clock, tx);
    changed
}

fn switch_shown_pane(s: &mut UiState, sc: &Scope, active_key: &ScopeKey) -> bool {
    if s.terminal.shown.as_ref() == Some(active_key) {
        return false;
    }
    let base_changed = s.terminal.shown.as_ref().is_none_or(|prev| prev.base() != sc.key);
    s.terminal.shown = Some(active_key.clone());
    s.terminal.manager.touch(active_key);
    s.terminal.sample.mark_full();
    s.terminal.status_at = f64::NEG_INFINITY;
    s.terminal.context = None;
    s.terminal.hint = None;
    s.terminal.pending_run = None;
    s.terminal.preedit.clear();
    if base_changed {
        s.terminal.pane_rects.clear();
    }
    if s.terminal.error.as_ref().is_some_and(|(k, _)| k != active_key) {
        s.terminal.error = s.terminal.errors.get(active_key).map(|e| (active_key.clone(), e.clone()));
    }
    true
}

fn poll_leaf_pane(s: &mut UiState, sc: &Scope, key: &ScopeKey, is_active: bool, clock: f64, tx: &mut Tx) -> bool {
    ensure_key(s, sc, key);
    let t = &mut s.terminal;
    let Some(src) = t.manager.get(key) else { return false };
    let (wc, wr) = t.want_by_key.get(key).copied().unwrap_or(if is_active { t.want } else { (0, 0) });
    if wc > 1 && wr > 0 && src.size() != (wc, wr) {
        let last = t.last_resize_by_key.get(key).copied().unwrap_or(if is_active { t.last_resize } else { f64::NEG_INFINITY });
        if clock - last >= RESIZE_EVERY {
            src.resize(wc, wr);
            t.last_resize_by_key.insert(key.clone(), clock);
            t.need_full_keys.insert(key.clone());
            if is_active {
                t.last_resize = clock;
                t.sample.mark_full();
            }
        } else {
            tx.wake_at(last + RESIZE_EVERY);
        }
    }
    let pending = src.proxy().take_wake();
    let need_full = t.need_full_keys.remove(key) || (is_active && t.sample.needs_full()) || !t.screens.contains_key(key);
    let dirty = t.dirty_keys.remove(key) || (is_active && t.sample.is_dirty());
    let mut changed = false;
    if pending || need_full || dirty {
        let frame = src.snapshot(need_full);
        t.screens.entry(key.clone()).or_default().apply(frame);
        if is_active {
            t.sample.clear();
        }
        changed = true;
    }
    if let Some(text) = src.proxy().take_clipboard() {
        tx.copy(text);
    }
    changed
}

fn poll_active_status(s: &mut UiState, active_key: &ScopeKey, clock: f64, tx: &mut Tx) -> bool {
    let t = &mut s.terminal;
    let Some(src) = t.manager.get(active_key) else { return false };
    let mut changed = false;
    if clock - t.status_at >= STATUS_EVERY {
        t.status_at = clock;
        let probed = t.active_commands.get(active_key).map(loom_core::procs::ActiveCommand::label);
        let status = match (src.exit_code(), src.foreground(), probed) {
            (Some(_), _, _) if !src.cwd().is_dir() => Status::FolderRemoved,
            (Some(code), _, _) => Status::Exited(code),
            (None, Foreground::Exited, _) if !src.cwd().is_dir() => Status::FolderRemoved,
            (None, Foreground::Exited, _) => Status::Exited(None),
            (None, _, Some(label)) => Status::Busy(label),
            (None, Foreground::Busy { name, .. }, None) => Status::Busy(name),
            (None, Foreground::Idle, None) => Status::Idle,
        };
        if status != t.status {
            t.status = status;
            changed = true;
        }
    }
    tx.wake_at(clock + STATUS_EVERY);
    changed
}

/// The layout asked for this grid area (points): remember the cell count it fits.
pub fn fit(s: &mut UiState, w: f32, h: f32) {
    let pane = active_pane_id(s).unwrap_or(0);
    fit_pane(s, pane, [0.0, 0.0, w, h]);
}

/// Record a specific split pane's laid-out rect and compute its cell dimensions.
pub fn fit_pane(s: &mut UiState, pane: PaneId, rect: [f32; 4]) {
    s.terminal.pane_rects.insert(pane, rect);
    let (cw, ch) = s.terminal.cell;
    if cw <= 0.0 || ch <= 0.0 {
        return;
    }
    let cols = ((rect[2] - 2.0 * theme::TERM_PAD_X) / cw).floor().clamp(2.0, 1000.0) as u16;
    let rows = ((rect[3] - theme::TERM_PAD_TOP) / ch).floor().clamp(1.0, 500.0) as u16;
    if let Some(sc) = scope(s) {
        let key = sc.key.with_pane(pane);
        s.terminal.want_by_key.insert(key, (cols, rows));
    }
    if active_pane_id(s).unwrap_or(0) == pane {
        s.terminal.want = (cols, rows);
    }
}

// ---- split panes -------------------------------------------------------------------------

pub fn pane_count(s: &UiState) -> usize { scope(s).and_then(|sc| s.terminal.layouts.get(&sc.key)).map_or(1, ScopeLayout::pane_count) }
pub fn active_pane_id(s: &UiState) -> Option<PaneId> { Some(s.terminal.layouts.get(&scope(s)?.key).map_or(0, |l| l.active)) }
pub fn active_key(s: &UiState) -> Option<ScopeKey> { let sc = scope(s)?; Some(sc.key.with_pane(s.terminal.layouts.get(&sc.key).map_or(0, |l| l.active))) }
pub fn active_grid_key(s: &UiState) -> String { pane_grid_key(active_pane_id(s).unwrap_or(0)) }

/// Split the active terminal pane vertically to the right (`Cmd+D`) or horizontally below (`Cmd+Shift+D`).
pub fn split(s: &mut UiState, dir: SplitDir, tx: &mut Tx) -> bool {
    let Some(sc) = scope(s) else { return false };
    if !matches!(s.screen, crate::state::Screen::Main | crate::state::Screen::Review) { return false; }
    if !s.terminal.open { open(s, tx); }
    let active_pane = s.terminal.layouts.get(&sc.key).map_or(0, |l| l.active);
    if pane_count(s) >= MAX_SPLIT_PANES { s.toast(format!("Maximum {MAX_SPLIT_PANES} terminal panes")); return false; }
    if let Some(r) = s.terminal.pane_rects.get(&active_pane) {
        if dir == SplitDir::Right && r[2] > 0.0 && r[2] * 0.5 < SPLIT_MIN_W { s.toast("Not enough width to split"); return false; }
        if dir == SplitDir::Down && r[3] > 0.0 && r[3] * 0.5 < SPLIT_MIN_H { s.toast("Not enough height to split"); return false; }
    }
    let Some(new_pane) = s.terminal.layouts.entry(sc.key.clone()).or_insert_with(ScopeLayout::single).split(active_pane, dir) else { return false };
    let new_key = sc.key.with_pane(new_pane);
    s.terminal.shown = Some(new_key.clone());
    s.terminal.hint = None; s.terminal.context = None; s.terminal.preedit.clear();
    s.terminal.status = Status::Idle; s.terminal.status_at = f64::NEG_INFINITY; s.terminal.error = None; s.terminal.sample.mark_full();
    ensure_key(s, &sc, &new_key);
    tx.focus_when_shown(pane_grid_key(new_pane), false);
    true
}

/// Close a split pane (asks first if a job is running in it; refuses when only one pane remains).
pub fn close_pane(s: &mut UiState, pane: PaneId, tx: &mut Tx) -> bool {
    let Some(sc) = scope(s) else { return false };
    if pane_count(s) <= 1 { return false; }
    let key = sc.key.with_pane(pane);
    if let Some(job) = active_command_label(s, &key) {
        s.confirm = Some(crate::state::Confirm::CloseTerminalPane { scope: key.as_str().to_owned(), job });
        return true;
    }
    close_pane_now(s, key.as_str(), tx);
    true
}

/// Close a split pane immediately (after confirmation or when idle), ending its shell and moving
/// focus to its surviving sibling.
pub fn close_pane_now(s: &mut UiState, full_scope: &str, tx: &mut Tx) {
    let key = s
        .terminal
        .manager
        .keys()
        .into_iter()
        .find(|k| k.as_str() == full_scope)
        .or_else(|| {
            let sc = scope(s)?;
            let pane = full_scope.rsplit_once("\x1fpane:").and_then(|(_, p)| p.parse::<u32>().ok()).unwrap_or(0);
            Some(sc.key.with_pane(pane))
        });
    let Some(key) = key else { return };
    let base = key.base();
    let pane = key.pane_id();
    purge_pane_state(&mut s.terminal, &key);
    s.terminal.ended_resolved.remove(&key);
    s.terminal.pane_rects.remove(&pane);
    if s.terminal.pending_run.as_ref().is_some_and(|p| p.key == key) {
        s.terminal.pending_run = None;
    }
    let next_active = s.terminal.layouts.get_mut(&base).and_then(|l| l.close(pane));
    if let Some(next) = next_active {
        let current_base = scope(s).map(|sc| sc.key);
        if current_base.as_ref() == Some(&base) {
            let next_key = base.with_pane(next);
            s.terminal.shown = Some(next_key.clone());
            s.terminal.hint = None; s.terminal.context = None;
            s.terminal.preedit.clear(); s.terminal.status_at = f64::NEG_INFINITY; s.terminal.sample.mark_full();
            s.terminal.error = s.terminal.errors.get(&next_key).map(|e| (next_key.clone(), e.clone()));
            tx.focus(pane_grid_key(next), false);
        }
    }
}

/// Focus the active split pane inside `PANE_KEY` (called on pointer-down anywhere in `terminal-card`).
pub fn focus_active(s: &mut UiState, tx: &mut Tx) {
    let pane = active_pane_id(s).unwrap_or(0);
    focus_pane(s, pane, tx);
}

pub fn focus_pane(s: &mut UiState, pane: PaneId, tx: &mut Tx) {
    if let Some(sc) = scope(s) {
        if let Some(l) = s.terminal.layouts.get_mut(&sc.key) {
            if !l.contains(pane) {
                return;
            }
            l.active = pane;
        } else if pane != 0 {
            return;
        }
        let key = sc.key.with_pane(pane);
        s.terminal.shown = Some(key.clone());
        s.terminal.context = None;
        s.terminal.preedit.clear();
        s.terminal.status_at = f64::NEG_INFINITY;
        s.terminal.error = s.terminal.errors.get(&key).map(|e| (key.clone(), e.clone()));
        s.terminal.manager.touch(&key);
    }
    tx.focus(pane_grid_key(pane), false);
}

/// Keeps `s.terminal.focus_within` strictly synchronized with Rune's `tx.focus_within(PANE_KEY)`
/// so cursor rendering never disagrees with `lib.rs::on_key`'s terminal shortcut routing.
pub fn on_within_focus(s: &mut UiState, within: bool, tx: &Tx) {
    let inside = within && tx.focus_within(PANE_KEY);
    s.terminal.focus.within = inside;
    if !inside {
        s.terminal.focus.grid = false;
        s.terminal.focused_pane = None;
        s.terminal.alt_held = 0;
    }
}

pub fn on_pane_focus(s: &mut UiState, pane: PaneId, focused: bool, tx: &Tx) {
    let within = tx.focus_within(PANE_KEY);
    s.terminal.focus.within = within;
    if focused && within {
        s.terminal.focus.grid = true;
        s.terminal.focused_pane = Some(pane);
        if let Some(sc) = scope(s) {
            if let Some(l) = s.terminal.layouts.get_mut(&sc.key) && l.contains(pane) { l.active = pane; }
            let key = sc.key.with_pane(pane);
            if s.terminal.shown.as_ref() != Some(&key) {
                s.terminal.shown = Some(key.clone()); s.terminal.status_at = f64::NEG_INFINITY;
                s.terminal.error = s.terminal.errors.get(&key).map(|e| (key.clone(), e.clone()));
            }
        }
    } else if s.terminal.focused_pane == Some(pane) || !within {
        s.terminal.focused_pane = None;
        s.terminal.focus.grid = false;
        s.terminal.alt_held = 0;
    }
}

pub fn open_context_for(s: &mut UiState, pane: PaneId, at: rune::PointerPress, tx: &mut Tx) { focus_pane(s, pane, tx); s.terminal.context = Some(at); }

pub fn navigate_pane(s: &mut UiState, dir: NavDir, tx: &mut Tx) -> bool {
    let Some(next) = scope(s).and_then(|sc| s.terminal.layouts.get(&sc.key)).and_then(|l| l.navigate(dir, &s.terminal.pane_rects)) else { return false };
    focus_pane(s, next, tx); true
}

pub fn set_split_ratio(s: &mut UiState, split_id: u32, ratio: f32) {
    if let Some(sc) = scope(s) && let Some(l) = s.terminal.layouts.get_mut(&sc.key) { l.set_ratio(split_id, ratio); }
}
pub fn reset_split_ratio(s: &mut UiState, split_id: u32) {
    if let Some(sc) = scope(s) && let Some(l) = s.terminal.layouts.get_mut(&sc.key) { l.reset_ratio(split_id); }
}

// ---- open, focus, hide -------------------------------------------------------------------

/// ⌘J (and View › Terminal): closed → open and focus; open but not focused → focus; focused →
/// hide and give the keyboard back.
pub fn toggle(s: &mut UiState, tx: &mut Tx) {
    if s.project().is_none() {
        return;
    }
    let within = tx.focus_within(PANE_KEY);
    if !s.terminal.open {
        open(s, tx);
    } else if !within {
        remember_focus(s, tx);
        tx.focus(active_grid_key(s), false);
    } else {
        hide(s, tx);
    }
}

/// Open the pane and focus the active grid, remembering where the keyboard was.
pub fn open(s: &mut UiState, tx: &mut Tx) {
    if !tx.focus_within(PANE_KEY) {
        remember_focus(s, tx);
    }
    if let Some(sc) = scope(s) {
        s.terminal.ended_resolved.retain(|k| k.base() != sc.key);
        if is_thread_resolved(s, &sc.key) {
            let leaves = s.terminal.layouts.get(&sc.key).map_or_else(|| vec![0], ScopeLayout::leaves);
            for pane in leaves {
                s.terminal.user_opened_resolved.insert(sc.key.with_pane(pane));
            }
        }
    }
    if !s.terminal.open {
        s.record_surface_open("terminal");
    }
    s.terminal.open = true;
    s.terminal.sample.mark_full();
    tx.focus_when_shown(active_grid_key(s), false);
}

/// Where the keyboard is now, as a key `Tx::focus` can find again. A field's own key is often a
/// generic `input`, so a composer is remembered by its container (focus lands on its field).
fn remember_focus(s: &mut UiState, tx: &Tx) {
    const CONTAINERS: [&str; 2] = ["composer-input", "thread-composer-input"];
    s.terminal.focus_return = CONTAINERS.iter().find(|k| tx.focus_within(k)).map(|k| (*k).to_owned()).or_else(|| tx.focused().map(str::to_owned));
}

/// Hide the pane (the shell keeps running) and give the keyboard back: to where it was, or to the
/// open composer.
pub fn hide(s: &mut UiState, tx: &mut Tx) {
    let had = tx.focus_within(PANE_KEY) || s.terminal.focus.grid;
    s.terminal.open = false;
    s.terminal.focus = TermFocus::default();
    s.terminal.focused_pane = None;
    s.terminal.alt_held = 0;
    s.terminal.chrome.resize_hovered = false;
    s.terminal.context = None;
    if matches!(s.open_menu.as_deref(), Some(MENU_KEY | CWD_MENU_KEY)) {
        s.open_menu = None;
    }
    s.terminal.hint = None;
    s.terminal.pending_run = None;
    if had {
        let fallback = if s.screen == crate::state::Screen::Review {
            "review-merge"
        } else if s.open_thread.is_some() {
            "thread-composer-input"
        } else {
            "composer-input"
        };
        let back = s.terminal.focus_return.take().filter(|k| !k.starts_with("terminal")).unwrap_or_else(|| fallback.into());
        tx.focus(back, false);
    }
}

pub const MENU_KEY: &str = "terminal-menu";
pub const CWD_MENU_KEY: &str = "terminal-cwd-menu";

// ---- actions -----------------------------------------------------------------------------

fn shown(s: &UiState) -> Option<&Source> {
    s.terminal.source()
}

/// Pre-spawn the current scope's shell on hover intent so login-shell startup is hidden before
/// the user presses Run/Stage. Skipped on fixtures/scenes so offscreen renders stay pure.
pub fn pre_spawn(s: &mut UiState) {
    if s.harness.fixture || s.is_tour_active() {
        return;
    }
    if let Some(sc) = scope(s) {
        ensure(s, &sc);
    }
}

/// Switch the Coordinator's active repository shell (`coord:<slug>:<repo>`).
pub fn set_coord_repo(s: &mut UiState, slug: &str, repo: &str) {
    s.terminal.coord_repo.insert(slug.to_owned(), repo.to_owned());
    s.terminal.hint = None;
    s.terminal.sample.mark_full();
    s.terminal.status_at = f64::NEG_INFINITY;
}

/// Standard toast after copying a runnable command (teaches `⌘J`).
pub fn copy_command_toast(s: &mut UiState) {
    s.toast("Copied · ⌘J opens the terminal");
}

/// Whether `key`'s session is ready to receive prose Run/Stage input.
///
/// Recorded `Replay` screens are always ready. A `Live` shell is ready once it has enabled
/// bracketed paste (`DECSET 2004`), or produced prompt output and settled for 250 ms since spawn,
/// or 1.5 s have elapsed since spawn (fallback). Evaluated from the session's own state so
/// hover-pre-spawned shells obey the exact same readiness gate as click-spawned shells.
fn session_ready(s: &mut UiState, key: &ScopeKey) -> bool {
    let Some(src) = s.terminal.manager.get(key) else { return false };
    if matches!(src, Source::Replay(_)) || s.terminal.ready_sessions.contains(key) {
        return true;
    }
    let bracketed = src.term().lock().mode().contains(TermMode::BRACKETED_PASTE);
    let has_output = !src.screen_text().trim().is_empty();
    let elapsed = s.terminal.spawned_at.get(key).map_or(READY_FALLBACK_SECS, |t| t.elapsed().as_secs_f64());
    let ready = bracketed || (has_output && elapsed >= READY_SETTLE_SECS) || elapsed >= READY_FALLBACK_SECS;
    if ready {
        s.terminal.ready_sessions.insert(key.clone());
    }
    ready
}

/// Run or stage a prose shell command in the current scope's bottom terminal.
///
/// Routine one-line commands (`!spec.stage && !stage_override`) type into the prompt and press
/// Return. Risky or multi-line commands (and ⌥-click) type without Return and set `Hint::Staged`
/// so the user confirms with Return or clears with Ctrl+U/Ctrl+C.
///
/// Safety invariants:
/// - Any live shell that has not reached `session_ready` (whether just spawned or pre-spawned on
///   hover) waits in `pending_run` until ready.
/// - Staging NEVER sends a carriage return (`\r`) or control characters (`C0`/`DEL`/`ESC`) when
///   bracketed paste is off—it copies to the clipboard instead.
/// - Busy shells never receive typed input—the command is copied instead.
pub fn run(s: &mut UiState, spec: &loom_core::runnable::RunSpec, stage_override: bool, tx: &mut Tx) {
    let Some(sc) = scope(s) else { return };
    open(s, tx);
    let active_pane = s.terminal.layouts.get(&sc.key).map_or(0, |l| l.active);
    let key = sc.key.with_pane(active_pane);
    if s.terminal.shown.as_ref() != Some(&key) {
        s.terminal.shown = Some(key.clone());
        s.terminal.manager.touch(&key);
        s.terminal.sample.mark_full();
        s.terminal.status_at = f64::NEG_INFINITY;
        s.terminal.context = None;
        s.terminal.pending_run = None;
        s.terminal.preedit.clear();
        if s.terminal.error.as_ref().is_some_and(|(k, _)| k != &key) {
            s.terminal.error = s.terminal.errors.get(&key).map(|e| (key.clone(), e.clone()));
        }
    }
    if s.terminal.manager.get(&key).is_some_and(|src| src.exit_code().is_some()) {
        restart(s);
    }
    ensure_key(s, &sc, &key);
    if !s.terminal.manager.contains(&key) {
        return;
    }
    let stage = spec.stage || stage_override;
    if !session_ready(s, &key) {
        s.terminal.pending_run = Some(PendingRun { key, text: spec.text.clone(), stage });
        return;
    }
    deliver(s, &key, &spec.text, stage, tx);
}

fn deliver(s: &mut UiState, key: &ScopeKey, text: &str, stage: bool, tx: &mut Tx) {
    if s.is_tour_slug(key.project()) {
        if let Some(Source::Replay(r)) = s.terminal.manager.get(key) {
            r.feed(&loom_core::tour::simulate_terminal_output(text, stage));
        }
        loom_core::tour::mark_completed(&mut s.tour_completed, 6);
        s.terminal.hint = if stage { Some(Hint::Staged) } else { None };
        s.terminal.sample.mark_full();
        s.toast(if stage { "Staged in Tour terminal · review, then press Return" } else { "Executed in Tour terminal (simulated, 0 side effects)" });
        return;
    }
    if s.terminal.is_scope_busy(key) {
        tx.copy(text.to_owned());
        let job = active_command_label(s, key).unwrap_or_else(|| "a command".into());
        s.terminal.hint = Some(Hint::BusyCopied(job));
        s.toast("Terminal is busy · command copied");
        return;
    }
    let Some(src) = s.terminal.manager.get(key) else { return };
    let bracketed = src.term().lock().mode().contains(TermMode::BRACKETED_PASTE);
    let multiline = text.contains('\n') || text.contains('\r');
    let has_ctrl = text.chars().any(|c| c.is_control() && c != '\n' && c != '\r' && c != '\t');
    if stage && !bracketed && (multiline || has_ctrl) {
        // Without bracketed paste, newlines send CR and C0/DEL/ESC control bytes (e.g. Ctrl+O
        // 0x0F accept-line, ESC meta bindings) can execute or mutate readline state immediately.
        // Refuse to type into the PTY and copy to the clipboard instead.
        tx.copy(text.to_owned());
        let reason = if has_ctrl { StagedCopyReason::ControlChars } else { StagedCopyReason::Multiline };
        s.terminal.hint = Some(Hint::StagedCopied(reason));
        let msg = match reason {
            StagedCopyReason::ControlChars => "Command copied · contains control characters, not typed into shell",
            StagedCopyReason::Multiline => "Command copied · bracketed paste is off, so pasting would run it",
        };
        s.toast(msg);
        return;
    }
    // Ctrl+E Ctrl+U clears any partial line before pasting so the command starts cleanly.
    let mut bytes = vec![0x05, 0x15];
    if stage && !bracketed {
        // Defensive invariant: staged writes without bracketed paste must never contain C0/DEL/ESC.
        let safe: String = text.chars().filter(|&c| !c.is_control() || c == '\t').collect();
        bytes.extend_from_slice(safe.as_bytes());
    } else {
        bytes.extend(loom_term::paste(text, bracketed));
    }
    if !stage {
        bytes.push(b'\r');
    }
    src.write(bytes);
    clear_selection(s);
    to_bottom(s);
    s.terminal.hint = if stage { Some(Hint::Staged) } else { None };
    s.terminal.sample.mark_dirty();
}

pub fn interrupt(s: &mut UiState) {
    s.terminal.hint = None;
    s.terminal.pending_run = None;
    if let Some(src) = shown(s) {
        src.interrupt();
    }
}

pub fn clear(s: &mut UiState) {
    s.terminal.hint = None;
    if let Some(src) = shown(s) {
        src.clear();
        s.terminal.sample.mark_full();
    }
}

/// End the shown scope's shell and start a fresh one in the same folder.
pub fn restart(s: &mut UiState) {
    s.terminal.hint = None;
    s.terminal.pending_run = None;
    if let Some(key) = s.terminal.shown.clone() {
        s.terminal.manager.end(&key);
        s.terminal.screens.remove(&key);
        s.terminal.spawned_at.remove(&key);
        s.terminal.ready_sessions.remove(&key);
        s.terminal.ended_resolved.remove(&key);
        s.terminal.errors.remove(&key);
        if is_thread_resolved(s, &key) {
            s.terminal.user_opened_resolved.insert(key);
        }
        s.terminal.error = None;
        s.terminal.status = Status::Idle;
        s.terminal.status_at = f64::NEG_INFINITY;
        s.terminal.sample.mark_full();
    }
}

/// End the shown scope's shell. A running job asks first (the one destructive act).
pub fn end_session(s: &mut UiState) {
    let Some(key) = s.terminal.shown.clone() else { return };
    if let Status::Busy(job) = s.terminal.status.clone() {
        s.confirm = Some(crate::state::Confirm::EndTerminal { scope: key.as_str().to_owned(), job });
        return;
    }
    end_now(s, key.as_str());
}

/// End a scope's shell now (after the Confirm, or when idle). The pane shows "Exited" until
/// Return starts a new one.
pub fn end_now(s: &mut UiState, scope: &str) {
    let Some(key) = s.terminal.manager_key(scope) else { return };
    if let Some(src) = s.terminal.manager.get(&key) {
        src.end();
    }
    s.terminal.status_at = f64::NEG_INFINITY;
}

impl Terminal {
    fn manager_key(&self, scope: &str) -> Option<ScopeKey> {
        self.shown.clone().filter(|k| k.as_str() == scope).or_else(|| self.screens.keys().find(|k| k.as_str() == scope).cloned())
    }
}

/// Everything in the scrollback and on screen, as text.
pub fn all_output(s: &UiState) -> Option<String> {
    let src = shown(s)?;
    let t = src.term().lock();
    let start = Point::new(t.topmost_line(), Column(0));
    let end = Point::new(t.bottommost_line(), t.last_column());
    let text = t.bounds_to_string(start, end);
    Some(text.lines().map(str::trim_end).collect::<Vec<_>>().join("\n").trim_end().to_owned())
}

pub fn copy_all(s: &mut UiState, tx: &mut Tx) {
    match all_output(s) {
        Some(t) if !t.is_empty() => {
            tx.copy(t);
            s.toast("Copied all output");
        }
        _ => s.toast("Nothing to copy yet"),
    }
}

/// The GUI editor app that `open -a` should use for a folder: the one `$VISUAL` or `$EDITOR`
/// names (`code`, `cursor`, `zed`, `subl`), else the first of Cursor, Zed or VS Code that
/// `installed` finds. A terminal editor (`vim`) is no answer: Loom has no terminal to give it.
pub fn editor_app(visual: Option<&str>, editor: Option<&str>, installed: impl Fn(&str) -> bool) -> Option<&'static str> {
    const NAMED: [(&str, &str); 7] = [("cursor", "Cursor"), ("zed", "Zed"), ("code", "Visual Studio Code"), ("code-insiders", "Visual Studio Code - Insiders"), ("subl", "Sublime Text"), ("windsurf", "Windsurf"), ("mate", "TextMate")];
    const FALLBACK: [&str; 3] = ["Cursor", "Zed", "Visual Studio Code"];
    let word = |cmd: &str| cmd.split_whitespace().next().and_then(|c| c.rsplit('/').next()).map(str::to_owned);
    let named = [visual, editor].into_iter().flatten().filter_map(word).find_map(|w| NAMED.iter().find(|(cmd, _)| *cmd == w).map(|(_, app)| *app));
    named.filter(|a| installed(a)).or_else(|| FALLBACK.into_iter().find(|a| installed(a)))
}

/// "Open in editor": the thread's folder in a GUI code editor (`editor_app`), through `open -a`.
/// `open` returns at once and a thread reaps it, so nothing waits on the UI thread.
pub fn open_in_editor(s: &mut UiState, folder: &str) {
    if s.harness.fixture || s.is_tour_active() {
        return;
    }
    if !Path::new(folder).is_dir() {
        return s.toast("The working folder does not exist yet.");
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let dirs: Vec<PathBuf> = std::iter::once(PathBuf::from("/Applications")).chain(home.map(|h| h.join("Applications"))).collect();
    let installed = |app: &str| dirs.iter().any(|d| d.join(format!("{app}.app")).exists());
    let Some(app) = editor_app(std::env::var("VISUAL").ok().as_deref(), std::env::var("EDITOR").ok().as_deref(), installed) else {
        return s.toast("No code editor found. Install Cursor, Zed or VS Code, or set $VISUAL to one.");
    };
    match std::process::Command::new("open").arg("-a").arg(app).arg(folder).spawn() {
        Ok(mut child) => {
            let _ = std::thread::spawn(move || child.wait());
        }
        Err(_) => s.toast(format!("Could not open {app}")),
    }
}

/// The escape hatch: open the scope's folder in the user's own terminal app.
pub fn open_external(s: &mut UiState) {
    let Some(sc) = scope(s) else { return };
    if s.harness.fixture || s.is_tour_active() {
        if s.is_tour_active() { s.toast("Tour sandbox · simulated terminal (no external shell opened)"); }
        return;
    }
    let app = if Path::new("/Applications/Rex.app").exists() { "Rex" } else { "Terminal" };
    let ok = std::process::Command::new("open").arg("-a").arg(app).arg(&sc.cwd).spawn().is_ok();
    if !ok {
        s.toast(format!("Could not open {app}"));
    }
}

/// Copy the selection; true when there was one.
pub fn copy_selection(s: &UiState, tx: &mut Tx) -> bool {
    let Some(src) = shown(s) else { return false };
    let text = src.term().lock().selection_to_string();
    match text.filter(|t| !t.is_empty()) {
        Some(t) => {
            tx.copy(t);
            true
        }
        None => false,
    }
}

pub fn select_all(s: &mut UiState) {
    let Some(src) = shown(s) else { return };
    {
        let mut t = src.term().lock();
        let mut sel = Selection::new(SelectionType::Lines, Point::new(t.topmost_line(), Column(0)), Side::Left);
        sel.update(Point::new(t.bottommost_line(), t.last_column()), Side::Right);
        t.selection = Some(sel);
    }
    s.terminal.sample.mark_dirty();
}

fn clear_selection(s: &mut UiState) {
    let had = shown(s).is_some_and(|src| src.term().lock().selection.take().is_some());
    if had {
        s.terminal.sample.mark_dirty();
    }
}

/// Paste text: framed for bracketed paste when the shell asked for it.
pub fn paste(s: &mut UiState, text: &str) {
    let Some(src) = shown(s) else { return };
    let bracketed = src.term().lock().mode().contains(TermMode::BRACKETED_PASTE);
    src.write(loom_term::paste(text, bracketed));
    to_bottom(s);
}

fn to_bottom(s: &mut UiState) {
    let moved = shown(s).is_some_and(|src| {
        let mut t = src.term().lock();
        let up = t.grid().display_offset() != 0;
        if up {
            t.scroll_display(Scroll::Bottom);
        }
        up
    });
    if moved {
        s.terminal.sample.mark_dirty();
    }
}

/// Wheel travel of `lines` (positive: back in history) for one session: a program that asked for
/// the mouse gets wheel reports (⇧ keeps the wheel local); the alternate screen has no scrollback,
/// so the wheel moves the program's cursor with arrow keys (`ALTERNATE_SCROLL`); otherwise the
/// scrollback moves. True when it did.
fn scroll_session(src: &Source, lines: i32, shift: bool, cell: (u16, u16)) -> bool {
    let mode = *src.term().lock().mode();
    if !shift && let Some(bytes) = loom_term::mouse(loom_term::Pointer::Wheel(lines), loom_term::Mods::NONE, cell.0, cell.1, mode) {
        src.write(bytes);
        return false;
    }
    if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
        let key = if lines > 0 { loom_term::Key::Up } else { loom_term::Key::Down };
        let bytes = loom_term::encode(key, loom_term::Mods::NONE, mode.contains(TermMode::APP_CURSOR)).unwrap_or_default();
        src.write(bytes.repeat(lines.unsigned_abs() as usize));
        return false;
    }
    src.term().lock().scroll_display(Scroll::Delta(lines));
    true
}

/// Scroll the shown session by whole lines, locally (⇧PageUp/⇧PageDown; positive: back in history).
pub fn scroll_lines(s: &mut UiState, lines: i32) {
    if lines != 0 && shown(s).is_some_and(|src| scroll_session(src, lines, true, (0, 0))) {
        s.terminal.sample.mark_dirty();
    }
}

/// A wheel turn over a specific split pane's grid, without stealing focus.
pub fn wheel_pane(s: &mut UiState, pane: PaneId, w: &rune::WheelEvent) {
    let Some(sc) = scope(s) else { return };
    let key = sc.key.with_pane(pane);
    let acc = s.terminal.wheel_by_key.entry(key.clone()).or_insert(0.0);
    *acc += w.dy;
    let ch = s.terminal.cell.1.max(1.0);
    let lines = (*acc / ch).trunc();
    *acc -= lines * ch;
    let lines = lines as i32;
    let cell = cell_at(s, &key, w.x, w.y).map_or((0, 0), |(col, line, _)| (col as u16, line as u16));
    let Some(src) = s.terminal.manager.get(&key) else { return };
    if lines != 0 && scroll_session(src, lines, w.mods.shift, cell) {
        s.terminal.dirty_keys.insert(key.clone());
        if s.terminal.shown.as_ref() == Some(&key) {
            s.terminal.sample.mark_dirty();
        }
    }
}

/// The column, row and fraction of a column under `(x, y)` in a pane's grid body points.
fn cell_at(s: &UiState, key: &ScopeKey, x: f32, y: f32) -> Option<(usize, usize, f32)> {
    let scr = s.terminal.screen_for(key)?;
    let (cw, ch) = s.terminal.cell;
    let fx = ((x - theme::TERM_PAD_X) / cw).max(0.0);
    let col = (fx.floor() as usize).min(scr.cols.saturating_sub(1) as usize);
    let line = (((y - theme::TERM_PAD_TOP) / ch).max(0.0).floor() as usize).min(scr.slots.len().saturating_sub(1));
    Some((col, line, fx.fract()))
}

/// The grid point under `(x, y)` in a specific pane's grid body points.
fn point_at_key(s: &UiState, key: &ScopeKey, x: f32, y: f32) -> Option<(Point, Side)> {
    let (col, line, fract) = cell_at(s, key, x, y)?;
    let offset = s.terminal.screen_for(key)?.display_offset;
    Some((viewport_to_point(offset, Point::new(line, Column(col))), if fract < 0.5 { Side::Left } else { Side::Right }))
}

/// Report `ev` at `(x, y)` to the program in `key` when it asked for that event. False when it
/// did not, so the pointer stays local.
fn report(s: &mut UiState, key: &ScopeKey, ev: loom_term::Pointer, mods: rune::Mods, x: f32, y: f32) -> bool {
    let Some((col, line, _)) = cell_at(s, key, x, y) else { return false };
    s.terminal.mouse_cell = Some((key.pane_id(), col, line));
    let Some(src) = s.terminal.manager.get(key) else { return false };
    let mode = *src.term().lock().mode();
    let mods = loom_term::Mods::NONE.with_ctrl(mods.ctrl).with_alt(mods.alt);
    loom_term::mouse(ev, mods, col as u16, line as u16, mode).is_some_and(|bytes| {
        src.write(bytes);
        true
    })
}

/// The pointer moved over a pane's grid with no button held: only a program that asked for all
/// motion (mode 1003) hears it, once for each cell. Nothing the view reads changes.
pub fn hover_pane(s: &mut UiState, pane: PaneId, p: &rune::PointerEvent, tx: &mut Tx) {
    tx.live_only();
    let Some(sc) = scope(s) else { return };
    let key = sc.key.with_pane(pane);
    let Some((col, line, _)) = cell_at(s, &key, p.x, p.y) else { return };
    if !p.pressing && !tx.mods().shift && s.terminal.mouse_cell != Some((pane, col, line)) {
        report(s, &key, loom_term::Pointer::Move, tx.mods(), p.x, p.y);
    }
}

/// A press, drag or release on a specific split pane: focuses the pane on press. A program that
/// asked for the mouse gets the press, drag and release (⇧ keeps them local). Otherwise a drag
/// selects, a double press selects a word, a triple press a line, and ⌘-press opens a link or path.
pub fn drag_pane(s: &mut UiState, pane: PaneId, d: &rune::Drag, tx: &mut Tx) {
    use loom_term::{Button, Pointer};
    use rune::Phase;
    if matches!(d.phase, Phase::Down) {
        focus_pane(s, pane, tx);
    }
    let Some(sc) = scope(s) else { return };
    let key = sc.key.with_pane(pane);
    let Some((point, side)) = point_at_key(s, &key, d.x, d.y) else { return };
    let reported = s.terminal.drag.is_some_and(|dg| dg.reported);
    match d.phase {
        Phase::Down => drag_pane_down(s, key, d, point, side, tx),
        Phase::Move if reported => {
            let cell = cell_at(s, &key, d.x, d.y).map(|(col, line, _)| (pane, col, line));
            if cell != s.terminal.mouse_cell {
                report(s, &key, Pointer::Drag(Button::Left), d.press_mods(), d.x, d.y);
            }
        }
        Phase::Move => {
            if let Some(src) = s.terminal.manager.get(&key)
                && let Some(sel) = src.term().lock().selection.as_mut()
            {
                sel.update(point, side);
            }
            if let Some(dg) = s.terminal.drag.as_mut() {
                dg.moved = true;
            }
            s.terminal.dirty_keys.insert(key);
            s.terminal.sample.mark_dirty();
        }
        Phase::Up if reported => {
            report(s, &key, Pointer::Release(Button::Left), d.press_mods(), d.x, d.y);
            s.terminal.drag = None;
        }
        Phase::Up => {
            if s.terminal.drag.take().is_some_and(|dg| !dg.moved && dg.ty == SelectionType::Simple) {
                clear_selection(s);
            }
        }
    }
}

fn drag_pane_down(s: &mut UiState, key: ScopeKey, d: &rune::Drag, point: Point, side: Side, tx: &mut Tx) {
    use loom_term::{Button, Pointer};
    s.terminal.context = None;
    let mods = d.press_mods();
    if mods.cmd {
        open_link_at(s, d.x, d.y, tx);
        return;
    }
    if !mods.shift && report(s, &key, Pointer::Press(Button::Left), mods, d.x, d.y) {
        clear_selection(s);
        s.terminal.drag = Some(Drag { ty: SelectionType::Simple, moved: false, reported: true });
        return;
    }
    let ty = match d.clicks {
        2 => SelectionType::Semantic,
        n if n >= 3 => SelectionType::Lines,
        _ => SelectionType::Simple,
    };
    if let Some(src) = s.terminal.manager.get(&key) {
        src.term().lock().selection = Some(Selection::new(ty, point, side));
    }
    s.terminal.drag = Some(Drag { ty, moved: ty != SelectionType::Simple, reported: false });
    s.terminal.dirty_keys.insert(key);
    s.terminal.sample.mark_dirty();
}

/// ⌘-press: open the OSC 8 link, URL or existing path under the pointer.
fn open_link_at(s: &mut UiState, x: f32, y: f32, tx: &mut Tx) {
    let Some(scr) = s.terminal.screen() else { return };
    let (cw, ch) = s.terminal.cell;
    let col = ((x - theme::TERM_PAD_X) / cw).max(0.0) as u16;
    let line = ((y - theme::TERM_PAD_TOP) / ch).max(0.0) as usize;
    let Some(slot) = scr.slots.get(line) else { return };
    let target = slot.raw.links.iter().find(|l| col >= l.col && col < l.col + l.cols).map(|l| l.uri.clone()).or_else(|| word_at(&slot.raw.text, col as usize));
    let Some(target) = target else { return };
    let cwd = shown(s).map(|src| src.cwd().to_path_buf());
    if target.starts_with("http://") || target.starts_with("https://") {
        let _ = tx.open_url(&target);
        return;
    }
    let path = target.strip_prefix("file://").unwrap_or(&target);
    let path = path.split(':').next().unwrap_or(path);
    let path = if let Some(rest) = path.strip_prefix("~/") { std::env::var_os("HOME").map(|h| PathBuf::from(h).join(rest)).unwrap_or_else(|| PathBuf::from(path)) } else { PathBuf::from(path) };
    let path = if path.is_absolute() { path } else { cwd.unwrap_or_default().join(path) };
    if path.exists() && !s.harness.fixture {
        let _ = tx.open_path(&path);
    }
}

/// The whitespace-delimited word at column `col` (ASCII grids only), quotes and brackets trimmed.
pub fn word_at(text: &str, col: usize) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    if col >= chars.len() || chars[col].is_whitespace() {
        return None;
    }
    let start = chars[..col].iter().rposition(|c| c.is_whitespace()).map_or(0, |i| i + 1);
    let end = chars[col..].iter().position(|c| c.is_whitespace()).map_or(chars.len(), |i| col + i);
    let w: String = chars[start..end].iter().collect();
    let w = w.trim_matches(|c: char| "\"'`()[]{}<>,;".contains(c)).to_owned();
    (!w.is_empty()).then_some(w)
}

// ---- keys --------------------------------------------------------------------------------

const ALT_LEFT: u8 = 1 << 0;
const ALT_RIGHT: u8 = 1 << 1;

/// Cycle the terminal Option-as-Meta mode (`Both` -> `Left only` -> `Off`) and persist `UiPrefs`.
pub fn cycle_option_as_alt(s: &mut UiState) {
    s.terminal.option_as_alt = s.terminal.option_as_alt.next();
    if !s.harness.fixture && s.hub.is_some() {
        let prefs = s.prefs();
        s.send(loom_core::hub::Command::SaveUi(Box::new(prefs.clone())));
        s.saved_prefs = Some(prefs);
    }
}

/// Observe physical left/right Option presses so `TerminalOptionAsAlt::Left` distinguishes
/// Left Option (Meta) from Right Option (macOS character composition) even on shifted keys.
pub fn physical_input(s: &mut UiState, ev: &rune::PhysicalInput, tx: &mut Tx) -> bool {
    tx.live_only();
    match ev {
        rune::PhysicalInput::Key { key: rune::PhysicalKeyCode::AltLeft, pressed, .. } => {
            if *pressed { s.terminal.alt_held |= ALT_LEFT; } else { s.terminal.alt_held &= !ALT_LEFT; }
        }
        rune::PhysicalInput::Key { key: rune::PhysicalKeyCode::AltRight, pressed, .. } => {
            if *pressed { s.terminal.alt_held |= ALT_RIGHT; } else { s.terminal.alt_held &= !ALT_RIGHT; }
        }
        rune::PhysicalInput::Modifiers(m) if !m.alt => s.terminal.alt_held = 0,
        rune::PhysicalInput::FocusLost => s.terminal.alt_held = 0,
        rune::PhysicalInput::Key { .. } | rune::PhysicalInput::Modifiers(_) => {}
    }
    false
}

/// Whether `mods.alt` on this key event should encode as xterm Meta (`ESC` prefix / Alt CSI)
/// rather than a layout-composed character (such as Right-⌥L -> `@`, Right-⌥⇧2 -> `€`, or any
/// ⌥-composed character when Option-as-Meta is `Off`).
pub(crate) fn alt_is_meta(
    mode: loom_core::model::TerminalOptionAsAlt,
    key: &rune::Key,
    mods: rune::Mods,
    key_base: Option<char>,
    alt_held: u8,
) -> bool {
    use loom_core::model::TerminalOptionAsAlt;
    if !mods.alt {
        return false;
    }
    match mode {
        TerminalOptionAsAlt::Both => true,
        TerminalOptionAsAlt::Off => false,
        TerminalOptionAsAlt::Left => {
            if alt_held & ALT_LEFT != 0 {
                return true;
            }
            if alt_held & ALT_RIGHT != 0 {
                return false;
            }
            if let rune::Key::Text(t) = key && !mods.ctrl {
                return match key_base {
                    Some(base) => text_matches_base(t, base, mods.shift),
                    None => t.is_ascii(),
                };
            }
            true
        }
    }
}

fn text_matches_base(text: &str, base: char, shift: bool) -> bool {
    let mut chars = text.chars();
    let Some(ch) = chars.next() else { return false };
    if chars.next().is_some() {
        return false;
    }
    ch == base || (shift && base.to_uppercase().eq(std::iter::once(ch)))
}

fn map_term_key<'a>(key: &'a rune::Key) -> Option<loom_term::Key<'a>> {
    use rune::Key as K;
    #[expect(clippy::wildcard_enum_match_arm, reason = "external rune::Key has many non-terminal variants")]
    match key {
        K::Text(t) => Some(loom_term::Key::Text(t.as_str())),
        K::Enter => Some(loom_term::Key::Enter),
        K::Backspace => Some(loom_term::Key::Backspace),
        K::Tab => Some(loom_term::Key::Tab),
        K::Escape => Some(loom_term::Key::Escape),
        K::Insert => Some(loom_term::Key::Insert),
        K::Delete => Some(loom_term::Key::Delete),
        K::Up => Some(loom_term::Key::Up),
        K::Down => Some(loom_term::Key::Down),
        K::Left => Some(loom_term::Key::Left),
        K::Right => Some(loom_term::Key::Right),
        K::Home => Some(loom_term::Key::Home),
        K::End => Some(loom_term::Key::End),
        K::PageUp => Some(loom_term::Key::PageUp),
        K::PageDown => Some(loom_term::Key::PageDown),
        K::Function(n) => Some(loom_term::Key::F(*n)),
        K::Pause => Some(loom_term::Key::Text("\u{3}")),
        _ => None,
    }
}

/// A key on the focused grid. ⌘ chords stay Loom's (⌘C copies the selection, ⌘V pastes, ⌘A
/// selects all); everything else (Escape, Tab, Ctrl chords) goes to the shell.
pub fn key(s: &mut UiState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    use rune::Key as K;
    if let K::Command(c) = ev.key {
        return match c {
            'c' if !ev.mods.shift && !ev.mods.alt => { copy_selection(s, tx); true }
            'v' if !ev.mods.alt => {
                tx.read_clipboard(|s: &mut UiState, content: &rune::ClipboardContent, _: &mut Tx| {
                    let text = content.text();
                    if !text.is_empty() { paste(s, text); }
                });
                true
            }
            'a' if !ev.mods.shift && !ev.mods.alt => { select_all(s); true }
            _ => false,
        };
    }
    if ev.mods.cmd {
        return false;
    }
    if s.terminal.shown.as_ref().is_some_and(|k| s.terminal.ended_resolved.contains(k)) {
        if matches!(ev.key, K::Enter) { restart(s); return true; }
        return !matches!(ev.key, K::Escape);
    }
    let Some(src) = shown(s) else { return false };
    if src.exit_code().is_some() {
        if matches!(ev.key, K::Enter) { restart(s); return true; }
        return !matches!(ev.key, K::Escape);
    }
    let Some(k) = map_term_key(&ev.key) else { return false };
    let alt = alt_is_meta(s.terminal.option_as_alt, &ev.key, ev.mods, tx.key_base(), s.terminal.alt_held);
    let mods = loom_term::Mods::NONE.with_shift(ev.mods.shift).with_ctrl(ev.mods.ctrl).with_alt(alt);
    let app_cursor = src.term().lock().mode().contains(TermMode::APP_CURSOR);
    match loom_term::encode(k, mods, app_cursor) {
        Some(bytes) => {
            src.write(bytes);
            s.terminal.hint = None;
            clear_selection(s);
            to_bottom(s);
        }
        None => {
            let rows = s.terminal.screen().map_or(10, |sc| sc.slots.len() as i32).max(2) - 1;
            if ev.key == K::PageUp {
                scroll_lines(s, rows);
            } else if ev.key == K::PageDown {
                scroll_lines(s, -rows);
            } else {
                return false;
            }
        }
    }
    true
}

/// `App::on_ime`: a composition shows at the cursor; a commit types it.
pub fn on_ime(s: &mut UiState, ime: &rune::Ime, _tx: &mut Tx) -> bool {
    if !s.terminal.open || !s.terminal.focus.grid {
        return false;
    }
    if let rune::Ime::Preedit(text, ..) = ime {
        s.terminal.preedit = text.clone();
        true
    } else if let rune::Ime::Commit(text) = ime {
        s.terminal.preedit.clear();
        s.terminal.hint = None;
        if let Some(src) = shown(s) {
            src.write(text.as_bytes().to_vec());
        }
        to_bottom(s);
        true
    } else {
        false
    }
}

/// App quit or window close: hang up every shell.
pub fn shutdown(s: &mut UiState) {
    s.terminal.manager.end_all();
    s.terminal.active_commands.clear();
    s.terminal.spawned_at.clear();
    s.terminal.ready_sessions.clear();
    s.terminal.pending_run = None;
}

/// Human-readable label for a scope (thread title, never raw `t-NNNN`, or `"Coordinator"`).
pub fn scope_label(s: &UiState, key: &ScopeKey) -> String {
    if let Some(tid) = key.thread_id() {
        let slug = key.project();
        if let Some(t) = s.views.get(slug).and_then(|v| v.threads.iter().find(|t| t.id == tid)) {
            return t.title.clone();
        }
        return "Thread".into();
    }
    "Coordinator".into()
}

/// Active command label for `key`, combining the off-thread process-tree probe and `tcgetpgrp`.
pub fn active_command_label(s: &UiState, key: &ScopeKey) -> Option<String> {
    if let Some(cmd) = s.terminal.active_commands.get(key) {
        return Some(cmd.label());
    }
    if let Foreground::Busy { name, .. } = s.terminal.manager.get(key)?.foreground() {
        Some(if name.is_empty() { "a command".into() } else { name })
    } else {
        None
    }
}

/// Every live terminal session with an active command, as `(scope_label, command_label)`.
pub fn busy_sessions(s: &UiState) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for key in s.terminal.manager.keys() {
        if let Some(cmd) = active_command_label(s, &key) {
            out.push((scope_label(s, &key), cmd));
        }
    }
    out
}

/// `App::on_quit_request`: defer quitting and show a confirm dialog while any terminal session
/// has an active command running.
pub fn on_quit_request(s: &mut UiState, _tx: &mut Tx) -> rune::QuitResponse {
    if s.window.quit_confirmed || s.harness.fixture {
        return rune::QuitResponse::Quit;
    }
    let mut commands = busy_sessions(s);
    for t in crate::totbuild::active_threads(s) {
        commands.push((t.title, t.state.label().to_owned()));
    }
    if commands.is_empty() {
        return rune::QuitResponse::Quit;
    }
    s.confirm = Some(crate::state::Confirm::QuitTerminal { commands });
    rune::QuitResponse::Defer
}

/// `App::on_close_request`: defer closing the window while any terminal session has an active
/// command running.
pub fn on_close_request(s: &mut UiState, tx: &mut Tx) -> rune::CloseResponse {
    match on_quit_request(s, tx) {
        rune::QuitResponse::Quit => rune::CloseResponse::Close,
        rune::QuitResponse::Defer => rune::CloseResponse::Defer,
    }
}

/// End idle shells belonging to resolved threads; keep busy shells open and notify once.
/// Skips the scope currently shown in an open terminal pane and any scope the user explicitly
/// opened after the thread resolved, so `ensure()` never loops restarting a just-ended shell.
pub fn handle_resolved_threads(s: &mut UiState, slug: &str, resolved_tids: &[String]) -> bool {
    let mut changed = false;
    let shown_base = s.terminal.shown.as_ref().map(ScopeKey::base);
    for tid in resolved_tids {
        let base = ScopeKey::thread(slug, tid);
        let keys: Vec<ScopeKey> = s.terminal.manager.keys().into_iter().filter(|k| k.base() == base).collect();
        for key in keys {
            if (s.terminal.open && shown_base.as_ref() == Some(&base)) || s.terminal.user_opened_resolved.contains(&key) {
                continue;
            }
            if let Some(cmd) = active_command_label(s, &key) {
                if s.terminal.resolved_kept_notified.insert(key.clone()) {
                    let title = scope_label(s, &key);
                    s.toast(format!("Kept terminal open for \"{title}\": {cmd} is still running."));
                    changed = true;
                }
            } else {
                let cwd_gone = s.terminal.manager.get(&key).is_some_and(|src| !src.cwd().is_dir());
                purge_pane_state(&mut s.terminal, &key);
                s.terminal.ended_resolved.insert(key.clone());
                if let Some(l) = s.terminal.layouts.get_mut(&base) {
                    l.close(key.pane_id());
                }
                if s.terminal.shown.as_ref() == Some(&key) {
                    s.terminal.status = if cwd_gone { Status::FolderRemoved } else { Status::Idle };
                    s.terminal.status_at = f64::NEG_INFINITY;
                    s.terminal.sample.mark_full();
                }
                changed = true;
            }
        }
        if !s.terminal.manager.keys().iter().any(|k| k.base() == base) {
            s.terminal.layouts.remove(&base);
        }
    }
    changed
}

fn purge_pane_state(t: &mut Terminal, key: &ScopeKey) {
    t.manager.end(key); t.screens.remove(key); t.active_commands.remove(key); t.spawned_at.remove(key);
    t.ready_sessions.remove(key); t.want_by_key.remove(key); t.last_resize_by_key.remove(key); t.need_full_keys.remove(key);
    t.dirty_keys.remove(key); t.errors.remove(key); t.wheel_by_key.remove(key); t.resolved_kept_notified.remove(key);
}

/// Re-check any resolved threads that still have a live shell (e.g. a busy command just ended).
fn reconcile_resolved_shells(s: &mut UiState) -> bool {
    let pairs: Vec<(String, String)> = s
        .terminal
        .manager
        .keys()
        .into_iter()
        .filter_map(|k| {
            let slug = k.project().to_owned();
            let tid = k.thread_id()?.to_owned();
            let is_resolved = s.views.get(&slug).and_then(|v| v.threads.iter().find(|t| t.id == tid)).is_some_and(|t| t.state.kind() == loom_core::model::StateKind::Resolved);
            is_resolved.then_some((slug, tid))
        })
        .collect();
    let mut changed = false;
    for (slug, tid) in pairs {
        changed |= handle_resolved_threads(s, &slug, &[tid]);
    }
    changed
}

/// End idle shells belonging to a deleted project so they do not hold removed worktrees.
pub fn on_project_gone(s: &mut UiState, slug: &str) {
    let keys: Vec<ScopeKey> = s.terminal.manager.keys().into_iter().filter(|k| k.project() == slug).collect();
    for key in keys {
        if active_command_label(s, &key).is_none() {
            purge_pane_state(&mut s.terminal, &key);
        }
    }
    s.terminal.user_opened_resolved.retain(|k| k.project() != slug);
    s.terminal.ended_resolved.retain(|k| k.project() != slug);
    s.terminal.layouts.retain(|k, _| k.project() != slug);
}

/// The header's status words, or `None` while idle.
pub fn status_words(st: &Status) -> Option<String> {
    match st {
        Status::Idle => None,
        Status::Busy(name) if name.is_empty() => Some("Running".into()),
        Status::Busy(name) => Some(format!("Running {name}")),
        Status::Exited(Some(code)) => Some(format!("Exited {code} · Return restarts")),
        Status::Exited(None) => Some("Ended · Return restarts".into()),
        Status::FolderRemoved => Some("Folder removed".into()),
    }
}

/// Install a recorded screen as the session of `key` (scenes and tests): no process starts.
pub fn install_replay(s: &mut UiState, key: ScopeKey, replay: Replay) {
    if let Some(p) = s.terminal.palette {
        replay.proxy.set_palette(p);
    }
    s.terminal.manager.insert(key.clone(), Source::Replay(replay));
    s.terminal.screens.remove(&key);
    s.terminal.need_full_keys.insert(key);
    s.terminal.sample.mark_full();
}

/// Split `base`'s active pane in `dir` and install a recorded replay screen in the new pane
/// (scenes and tests): no process starts.
pub fn install_split_replay(s: &mut UiState, base: &ScopeKey, dir: SplitDir, replay: Replay) -> Option<PaneId> {
    let layout = s.terminal.layouts.entry(base.clone()).or_insert_with(ScopeLayout::single);
    let target = layout.active;
    let new_pane = layout.split(target, dir)?;
    let key = base.with_pane(new_pane);
    install_replay(s, key.clone(), replay);
    s.terminal.shown = Some(key);
    s.terminal.focused_pane = Some(new_pane);
    Some(new_pane)
}

/// For tests: the visible text of the session on screen.
pub fn visible_text(s: &UiState) -> String {
    s.terminal.screen().map(Screen::text).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pane_yields_before_the_page() {
        // Room for everything: the saved height.
        assert_eq!(fitted_height(280.0, 800.0), 280.0);
        // A short centre: the page keeps 220 pt (and the gap), the pane gives way.
        assert_eq!(fitted_height(400.0, 560.0), 560.0 - 220.0 - 8.0);
        // Never under the minimum while it fits.
        assert_eq!(fitted_height(60.0, 800.0), 120.0);
    }

    #[test]
    fn a_word_under_the_pointer_drops_its_quotes() {
        assert_eq!(word_at("see 'src/main.rs:12' now", 6).as_deref(), Some("src/main.rs:12"));
        assert_eq!(word_at("open https://example.com/x)", 8).as_deref(), Some("https://example.com/x"));
        assert_eq!(word_at("a  b", 2), None);
    }

    #[test]
    fn a_replay_screen_holds_its_bytes() {
        let r = Replay::new("/tmp", 20, 3, b"hello\r\n\x1b[31mred\x1b[0m");
        let src = Source::Replay(r);
        let mut scr = Screen::default();
        scr.apply(src.snapshot(true));
        assert_eq!(scr.text(), "hello\nred");
        assert!(src.resize(30, 4));
        assert!(!src.resize(30, 4));
    }

    fn seed_thread(s: &mut UiState, slug: &str, tid: &str, title: &str) {
        let t = loom_core::model::ThreadMeta::new(tid, title, loom_core::model::ThreadOrigin::User, 1);
        s.views.entry(slug.to_owned()).or_default().threads.push(t);
    }

    #[test]
    fn quit_confirm_defers_for_active_command_and_uses_thread_title() {
        let mut s = UiState::blank();
        seed_thread(&mut s, "demo", "t-0001", "Fix auth");
        let key = ScopeKey::thread("demo", "t-0001");
        install_replay(&mut s, key.clone(), Replay::new("/tmp", 80, 24, b""));

        // Idle shell: no busy sessions.
        assert!(busy_sessions(&s).is_empty());

        // Active command (e.g. background server detected by procs): busy_sessions names thread title + port.
        s.terminal.active_commands.insert(key, loom_core::procs::ActiveCommand { pid: 42, name: "node".into(), listening_ports: vec![3000] });
        assert_eq!(busy_sessions(&s), vec![("Fix auth".into(), "node (port 3000)".into())]);
    }

    #[test]
    fn resolved_thread_ends_idle_shell_and_keeps_busy_shell_with_one_toast() {
        let mut s = UiState::blank();
        seed_thread(&mut s, "demo", "t-0001", "Idle task");
        seed_thread(&mut s, "demo", "t-0002", "Server task");
        let k1 = ScopeKey::thread("demo", "t-0001");
        let k2 = ScopeKey::thread("demo", "t-0002");
        install_replay(&mut s, k1.clone(), Replay::new("/tmp", 80, 24, b""));
        install_replay(&mut s, k2.clone(), Replay::new("/tmp", 80, 24, b""));
        s.terminal.active_commands.insert(k2.clone(), loom_core::procs::ActiveCommand { pid: 99, name: "vite".into(), listening_ports: vec![5173] });

        assert!(handle_resolved_threads(&mut s, "demo", &["t-0001".into(), "t-0002".into()]));
        assert!(!s.terminal.manager.contains(&k1), "idle resolved-thread shell is ended");
        assert!(s.terminal.manager.contains(&k2), "busy resolved-thread shell stays open");
        assert_eq!(s.toasts.len(), 1);
        assert!(s.toasts[0].text.contains("Server task") && s.toasts[0].text.contains("vite (port 5173)"));

        // Second notification does not repeat the toast.
        assert!(!handle_resolved_threads(&mut s, "demo", &["t-0002".into()]));
        assert_eq!(s.toasts.len(), 1);

        // Once the active command finishes, the resolved thread's shell is ended.
        s.terminal.active_commands.remove(&k2);
        assert!(handle_resolved_threads(&mut s, "demo", &["t-0002".into()]));
        assert!(!s.terminal.manager.contains(&k2));
        assert!(s.terminal.ended_resolved.contains(&k2));
    }

    #[test]
    fn resolved_thread_skips_shown_or_user_opened_scope_and_ensure_does_not_restart_ended() {
        let mut s = UiState::blank();
        seed_thread(&mut s, "demo", "t-0001", "Shown thread");
        seed_thread(&mut s, "demo", "t-0002", "Reopened thread");
        seed_thread(&mut s, "demo", "t-0003", "Hidden thread");
        let k1 = ScopeKey::thread("demo", "t-0001");
        let k2 = ScopeKey::thread("demo", "t-0002");
        let k3 = ScopeKey::thread("demo", "t-0003");
        install_replay(&mut s, k1.clone(), Replay::new("/tmp", 80, 24, b""));
        install_replay(&mut s, k2.clone(), Replay::new("/tmp", 80, 24, b""));
        install_replay(&mut s, k3.clone(), Replay::new("/tmp", 80, 24, b""));

        // k1 is currently shown in an open pane; k2 was opened by the user after resolution; k3 is hidden.
        s.terminal.open = true;
        s.terminal.shown = Some(k1.clone());
        s.terminal.user_opened_resolved.insert(k2.clone());

        assert!(handle_resolved_threads(&mut s, "demo", &["t-0001".into(), "t-0002".into(), "t-0003".into()]));
        assert!(s.terminal.manager.contains(&k1), "currently shown resolved scope is kept");
        assert!(s.terminal.manager.contains(&k2), "user-opened resolved scope is kept");
        assert!(!s.terminal.manager.contains(&k3), "hidden idle resolved scope is ended");
        assert!(s.terminal.ended_resolved.contains(&k3));

        // ensure() must not restart a shell that handle_resolved_threads just ended, and must
        // report Exited(None) ("Ended · Return restarts") rather than leaving a blank status.
        let sc3 = Scope { key: k3.clone(), cwd: PathBuf::from("/tmp"), name: "Hidden thread".into(), branch: None, env: Vec::new() };
        s.terminal.shown = Some(k3.clone());
        ensure(&mut s, &sc3);
        assert!(!s.terminal.manager.contains(&k3), "ensure() must not auto-restart an auto-ended resolved shell");
        assert_eq!(s.terminal.status, Status::Exited(None));
        assert_eq!(status_words(&s.terminal.status).as_deref(), Some("Ended · Return restarts"));

        // Explicit restart (e.g. pressing Return) clears ended_resolved so a fresh shell can start.
        restart(&mut s);
        assert!(!s.terminal.ended_resolved.contains(&k3));
    }

    #[test]
    fn resolved_thread_prunes_split_layout_and_per_pane_state() {
        let mut s = UiState::blank();
        seed_thread(&mut s, "demo", "t-0001", "Split task");
        let base = ScopeKey::thread("demo", "t-0001");
        install_replay(&mut s, base.clone(), Replay::new("/tmp", 80, 24, b""));
        let p1 = install_split_replay(&mut s, &base, SplitDir::Right, Replay::new("/tmp", 80, 24, b"")).unwrap();
        let k1 = base.with_pane(p1);
        s.terminal.want_by_key.insert(base.clone(), (80, 24));
        s.terminal.want_by_key.insert(k1.clone(), (80, 24));
        s.terminal.wheel_by_key.insert(k1.clone(), 4.0);
        s.terminal.errors.insert(k1.clone(), "err".into());
        // Mark pane 1 busy while pane 0 is idle.
        s.terminal.active_commands.insert(k1.clone(), loom_core::procs::ActiveCommand { pid: 77, name: "cargo".into(), listening_ports: Vec::new() });

        assert!(handle_resolved_threads(&mut s, "demo", &["t-0001".into()]));
        assert!(!s.terminal.manager.contains(&base), "idle primary pane ended");
        assert!(s.terminal.manager.contains(&k1), "busy split pane kept");
        assert!(!s.terminal.want_by_key.contains_key(&base), "ended pane per-key state pruned");
        assert_eq!(s.terminal.layouts.get(&base).unwrap().leaves(), vec![p1], "layout collapses to surviving busy pane");

        // Once pane 1 finishes, all split state and the layout entry are pruned.
        s.terminal.active_commands.remove(&k1);
        assert!(handle_resolved_threads(&mut s, "demo", &["t-0001".into()]));
        assert!(!s.terminal.manager.contains(&k1));
        assert!(!s.terminal.layouts.contains_key(&base), "resolved thread layout pruned once all panes end");
        assert!(!s.terminal.want_by_key.contains_key(&k1));
        assert!(!s.terminal.wheel_by_key.contains_key(&k1));
        assert!(!s.terminal.errors.contains_key(&k1));
    }

    #[test]
    fn the_editor_is_the_gui_app_visual_or_editor_names_else_the_first_installed() {
        let all = |_: &str| true;
        let only = |names: &'static [&'static str]| move |a: &str| names.contains(&a);
        assert_eq!(editor_app(Some("zed --wait"), Some("vim"), all), Some("Zed"));
        assert_eq!(editor_app(None, Some("/opt/homebrew/bin/code -w"), all), Some("Visual Studio Code"));
        // $VISUAL wins over $EDITOR, and a name that is not installed falls through.
        assert_eq!(editor_app(Some("cursor"), Some("zed"), all), Some("Cursor"));
        assert_eq!(editor_app(Some("cursor"), Some("zed"), only(&["Zed"])), Some("Zed"));
        // A terminal editor is no answer: Cursor, Zed, then VS Code, whichever is there.
        assert_eq!(editor_app(Some("vim"), Some("nano"), only(&["Zed", "Visual Studio Code"])), Some("Zed"));
        assert_eq!(editor_app(None, None, only(&["Visual Studio Code"])), Some("Visual Studio Code"));
        assert_eq!(editor_app(Some("vim"), None, |_| false), None);
    }

    #[test]
    fn option_as_meta_modes_keep_composed_characters_free_of_esc() {
        use loom_core::model::TerminalOptionAsAlt::{Both, Left, Off};
        let alt = rune::Mods { alt: true, ..rune::Mods::default() };
        let alt_shift = rune::Mods { alt: true, shift: true, ..rune::Mods::default() };

        // Both: Left and Right Option always encode as Meta.
        assert!(alt_is_meta(Both, &rune::Key::Text("f".into()), alt, Some('f'), ALT_LEFT));
        assert!(alt_is_meta(Both, &rune::Key::Text("f".into()), alt, Some('f'), ALT_RIGHT));
        assert!(alt_is_meta(Both, &rune::Key::Left, alt, None, 0));

        // Off: composed characters (@, é, €) and plain Option keys never prepend ESC.
        for (text, mods, base) in [("@", alt, Some('l')), ("é", alt, Some('e')), ("€", alt_shift, Some('2')), ("ƒ", alt, Some('f'))] {
            assert!(!alt_is_meta(Off, &rune::Key::Text(text.into()), mods, base, ALT_LEFT));
            assert!(!alt_is_meta(Off, &rune::Key::Text(text.into()), mods, base, ALT_RIGHT));
            assert!(!alt_is_meta(Off, &rune::Key::Text(text.into()), mods, None, 0));
        }
        assert!(!alt_is_meta(Off, &rune::Key::Left, alt, None, ALT_LEFT));

        // Left: Left Option stays Meta (including shifted Meta like M->), while Right Option
        // composed characters (@, é, €) do not prepend ESC even when physical side is unknown.
        assert!(alt_is_meta(Left, &rune::Key::Text("f".into()), alt, Some('f'), ALT_LEFT));
        assert!(alt_is_meta(Left, &rune::Key::Text(">".into()), alt_shift, Some('.'), ALT_LEFT));
        assert!(alt_is_meta(Left, &rune::Key::Left, alt, None, ALT_LEFT));
        assert!(!alt_is_meta(Left, &rune::Key::Text("@".into()), alt, Some('l'), ALT_RIGHT));
        assert!(!alt_is_meta(Left, &rune::Key::Text("é".into()), alt, Some('e'), ALT_RIGHT));
        assert!(!alt_is_meta(Left, &rune::Key::Text("€".into()), alt_shift, Some('2'), ALT_RIGHT));
        // Unknown physical side fallback uses key_base (German Right-⌥L -> '@', Right-⌥⇧2 -> '€')
        // and non-ASCII check when key_base is absent.
        assert!(!alt_is_meta(Left, &rune::Key::Text("@".into()), alt, Some('l'), 0));
        assert!(!alt_is_meta(Left, &rune::Key::Text("€".into()), alt_shift, Some('2'), 0));
        assert!(!alt_is_meta(Left, &rune::Key::Text("é".into()), alt, None, 0));
        assert!(alt_is_meta(Left, &rune::Key::Text("f".into()), alt, Some('f'), 0));
        assert!(alt_is_meta(Left, &rune::Key::Text("F".into()), alt_shift, Some('f'), 0));

        // Cycling updates UiPrefs deterministically: Both -> Left -> Off -> Both.
        let mut s = UiState::blank();
        assert_eq!(s.prefs().terminal_option_as_alt, Both);
        cycle_option_as_alt(&mut s);
        assert_eq!(s.prefs().terminal_option_as_alt, Left);
        cycle_option_as_alt(&mut s);
        assert_eq!(s.prefs().terminal_option_as_alt, Off);
        cycle_option_as_alt(&mut s);
        assert_eq!(s.prefs().terminal_option_as_alt, Both);
    }

}
