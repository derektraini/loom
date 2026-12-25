//! The global command palette (Cmd+K, or the sidebar's Search row): one live-filtered list of app
//! commands, projects and threads. Enter or a click runs the highlighted row; Escape or a click
//! outside closes it.

use crate::listbox::{self, ComboboxA11y, ListAction};
use crate::state::{PaletteScope, PendingReveal, Screen, UiState};
use crate::theme;
use crate::trunc;
use loom_core::hub::{Command, MergeTarget, PaletteOp};
use loom_core::model::{StateKind, ThreadState};
use loom_core::search::SearchSource;
use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{Kit, SegmentedControl};

/// The most rows drawn at once.
const MAX_ROWS: usize = 40;
/// Steady height (points) of the Quick Jump dialog in `Messages` scope and max height in `All`.
const PALETTE_MAX_H: f32 = 452.0;
/// Debounce before dispatching an off-actor `Messages` search query.
pub const SEARCH_DEBOUNCE: f64 = 0.15;
/// Batch delay before copying dirty frecency scores into `UiPrefs` for atomic save.
pub const FRECENCY_SAVE_DEBOUNCE: f64 = 2.0;

/// What a palette row does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Loom Settings (app-wide).
    OpenLoomSettings,
    /// Post-update What's New visual highlights sheet.
    OpenWhatsNew,
    /// Project Settings.
    OpenSettings,
    ToggleOverview,
    /// Open the project Plan (Goal, To-do, and Decisions).
    OpenPlan,
    /// Open the project Files and thread context browser.
    OpenFiles,
    /// Open the project Scheduled jobs tab inside Overview.
    OpenScheduled,
    /// Show or hide grounded thread ideas (Constellation) for this project.
    ToggleConstellation,
    /// Switch between full sidebar and 56 pt icon rail.
    ToggleSidebar,
    /// Show or hide the thread details popover.
    ToggleThreadDetails,
    NewProject,
    /// Pin the open project to the top of the sidebar, or unpin it.
    TogglePin(String),
    /// Show the sidebar's filter field and type in it.
    FilterProjects,
    /// Show or hide the bottom terminal pane (⌘J).
    ToggleTerminal,
    /// Split the active terminal pane vertically to the right (⌘D).
    SplitTerminalRight,
    /// Split the active terminal pane horizontally below (⇧⌘D).
    SplitTerminalDown,
    /// Close the active split terminal pane (⌘W).
    CloseTerminalPane,
    /// End the terminal's shell for this view and start a fresh one.
    RestartTerminal,
    /// Fetch `origin/<base>` and fast-forward clean local base branch(es) for the open project.
    SyncBase(String),
    /// Push local `<base>` to `origin/<base>` (fast-forward only; never forces).
    PushBase(String, Option<String>),
    /// Return from an open thread (or sub-screen) to the Coordinator conversation (⌘[ / Esc).
    BackToCoordinator,
    /// Open Review for a thread (⇧⌘D).
    ReviewThread(String, String),
    /// Push a thread's branch and open a pull request on GitHub.
    OpenPr(String, String),
    /// Two-step PR landing: sign commits, push with lease, and open/mark-ready PR without merging.
    SignAndPushPr(String, String),
    /// Merge a thread's branch locally or via its GitHub pull request.
    MergeThread(String, String, MergeTarget),
    /// Open the Checkpoints sheet for a thread (⇧⌘H).
    OpenCheckpoints(String),
    /// Fork an existing worktree thread from committed HEAD into a new independent worktree.
    ForkThread(String, String),
    /// Check out an existing GitHub pull request into a new worktree thread.
    CheckoutPr(String),
    /// Stop a working thread.
    StopThread(String, String),
    /// Resume a failed, stopped, or parked thread.
    ResumeThread(String, String),
    /// Mark a thread done.
    ResolveThread(String, String),
    /// Reopen a done thread.
    ReopenThread(String, String),
    /// Jump to the next thread needing the user (⌥⌘↓).
    NextNeedsYou,
    /// Jump to the previous thread needing the user (⌥⌘↑).
    PrevNeedsYou,
    OpenTour,
    ResumeTourGuide,
    ExitTour,
    Project(String),
    Thread(String, String),
    /// Jump to an exact Coordinator entry (`tid: None`) or Thread item (`tid: Some(tid)`).
    Message { slug: String, tid: Option<String>, entry_n: u64 },
}

impl Action {
    /// Stable frecency key (`"cmd:<snake_name>"`, `"project:<slug>"`, `"thread:<slug>:<tid>"`).
    /// One-off `Message` jumps return `None` so they never pollute frecency.
    pub fn frecency_key(&self) -> Option<String> {
        Some(match self {
            Self::OpenLoomSettings => "cmd:open_loom_settings".into(),
            Self::OpenWhatsNew => "cmd:open_whats_new".into(),
            Self::OpenSettings => "cmd:open_settings".into(),
            Self::ToggleOverview => "cmd:toggle_overview".into(),
            Self::OpenPlan => "cmd:open_plan".into(),
            Self::OpenFiles => "cmd:open_files".into(),
            Self::OpenScheduled => "cmd:open_scheduled".into(),
            Self::ToggleConstellation => "cmd:toggle_constellation".into(),
            Self::ToggleSidebar => "cmd:toggle_sidebar".into(),
            Self::ToggleThreadDetails => "cmd:toggle_thread_details".into(),
            Self::NewProject => "cmd:new_project".into(),
            Self::TogglePin(_) => "cmd:toggle_pin".into(),
            Self::FilterProjects => "cmd:filter_projects".into(),
            Self::ToggleTerminal => "cmd:toggle_terminal".into(),
            Self::SplitTerminalRight => "cmd:split_terminal_right".into(),
            Self::SplitTerminalDown => "cmd:split_terminal_down".into(),
            Self::CloseTerminalPane => "cmd:close_terminal_pane".into(),
            Self::RestartTerminal => "cmd:restart_terminal".into(),
            Self::SyncBase(_) => "cmd:sync_base".into(),
            Self::PushBase(_, _) => "cmd:push_base".into(),
            Self::BackToCoordinator => "cmd:back_to_coordinator".into(),
            Self::ReviewThread(_, _) => "cmd:review_thread".into(),
            Self::OpenPr(_, _) => "cmd:open_pr".into(),
            Self::SignAndPushPr(_, _) => "cmd:sign_and_push_pr".into(),
            Self::ForkThread(_, _) => "cmd:fork_thread".into(),
            Self::CheckoutPr(_) => "cmd:checkout_pr".into(),
            Self::MergeThread(_, _, _) => "cmd:merge_thread".into(),
            Self::OpenCheckpoints(_) => "cmd:open_checkpoints".into(),
            Self::StopThread(_, _) => "cmd:stop_thread".into(),
            Self::ResumeThread(_, _) => "cmd:resume_thread".into(),
            Self::ResolveThread(_, _) => "cmd:resolve_thread".into(),
            Self::ReopenThread(_, _) => "cmd:reopen_thread".into(),
            Self::NextNeedsYou => "cmd:next_needs_you".into(),
            Self::PrevNeedsYou => "cmd:prev_needs_you".into(),
            Self::OpenTour => "cmd:open_tour".into(),
            Self::ResumeTourGuide => "cmd:resume_tour_guide".into(),
            Self::ExitTour => "cmd:exit_tour".into(),
            Self::Project(slug) => format!("project:{slug}"),
            Self::Thread(slug, tid) => format!("thread:{slug}:{tid}"),
            Self::Message { .. } => return None,
        })
    }
}

/// Matched rows together with an optional quiet fallback note (`palette-fallback-note`).
#[derive(Clone, Debug, Default)]
pub struct MatchResult {
    pub items: Vec<Item>,
    pub note: Option<String>,
}

/// Metadata for a pinned "Needs you across projects" row in `⌘K` (empty query, `All` scope).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UrgentRowMeta {
    pub slug: String,
    pub kind: crate::urgency::UrgentKind,
}

/// One row: its title, a second line, the kind pill (for projects/threads) or optional keyboard
/// shortcut keycap (for commands), and what it does.
#[derive(Clone, Debug)]
pub struct Item {
    pub title: String,
    pub detail: String,
    pub kind: &'static str,
    pub shortcut: Option<&'static str>,
    pub action: Action,
    pub urgent: Option<UrgentRowMeta>,
}

/// Ordered cross-project jump targets for `⌘]` / `⌥⌘]`, derived directly from the unified pure
/// urgency selector (`crate::urgency::select`, SG-1 Single Source of Truth).
pub fn needs_you_jump_targets(s: &UiState) -> Vec<crate::urgency::JumpTarget> {
    crate::urgency::select(s).jump_targets(s)
}

/// Ordered list of threads in the open project that currently need the user (asks/stalls first,
/// then failed, then ready to review). Derived from `crate::urgency::select`.
pub fn needs_you_threads(s: &UiState) -> Vec<String> {
    let Some(slug) = s.current.as_deref() else { return Vec::new() };
    crate::urgency::select(s).project_thread_ids(slug)
}

/// Leave any sub-screen cleanly, committing Settings edits or cancelling an open Review comment
/// draft. When `force_main` is true (navigating to a thread or Main control), also leaves Review
/// if `leave_loom_settings()` returned to it.
pub(crate) fn leave_subscreen(s: &mut UiState, force_main: bool) {
    match s.screen {
        Screen::Settings => s.leave_settings(),
        Screen::LoomSettings => s.leave_loom_settings(),
        Screen::Review => {
            s.cancel_comment();
            s.screen = Screen::Main;
        }
        Screen::Main => {}
    }
    if force_main && s.screen == Screen::Review {
        s.cancel_comment();
        s.screen = Screen::Main;
    }
}

/// Jump to the next (`dir > 0`) or previous (`dir < 0`) item needing the user: cycles remaining
/// items in the open project first, then steps seamlessly into the next waiting project with a
/// subtle `"Switched to <Project>"` toast and `tx.instant()`. Returns `true` when navigation occurred.
pub fn jump_needs_you(s: &mut UiState, dir: isize, tx: &mut Tx) -> bool {
    use crate::urgency::JumpTarget;
    let list = needs_you_jump_targets(s);
    if list.is_empty() {
        return false;
    }
    let cur_pos = s.current.as_deref().and_then(|cur_slug| match s.open_thread.as_deref() {
        Some(cur_tid) => list.iter().position(|t| matches!(t, JumpTarget::Thread { slug, tid } if slug == cur_slug && tid == cur_tid)),
        None => list.iter().position(|t| matches!(t, JumpTarget::Coordinator { slug } if slug == cur_slug)),
    });
    let next = match cur_pos {
        Some(i) => {
            let n = list.len() as isize;
            ((i as isize + dir).rem_euclid(n)) as usize
        }
        None => if dir >= 0 { 0 } else { list.len() - 1 },
    };
    let prev_slug = s.current.clone();
    tx.instant();
    leave_subscreen(s, true);
    match &list[next] {
        JumpTarget::Thread { slug, tid } => {
            if prev_slug.as_deref() != Some(slug.as_str()) {
                s.select_project(slug);
                if let Some(name) = s.projects.iter().find(|p| p.slug == *slug).map(|p| p.name.clone()) {
                    s.toast(format!("Switched to {name}"));
                }
            }
            s.open_thread(tid);
        }
        JumpTarget::Coordinator { slug } => {
            if prev_slug.as_deref() != Some(slug.as_str()) {
                s.select_project(slug);
                if let Some(name) = s.projects.iter().find(|p| p.slug == *slug).map(|p| p.name.clone()) {
                    s.toast(format!("Switched to {name}"));
                }
            }
            s.open_thread = None;
            s.checkpoints = None;
        }
    }
    true
}

fn push_cmd(items: &mut Vec<Item>, title: &str, detail: &str, shortcut: Option<&'static str>, action: Action) {
    items.push(Item { title: title.into(), detail: detail.into(), kind: "Command", shortcut, action, urgent: None });
}

fn push_open_thread_commands(s: &UiState, items: &mut Vec<Item>) {
    let (Some(p), Some(v), Some(tid)) = (s.project(), s.view(), s.open_thread.as_deref()) else { return };
    let Some(t) = s.thread(tid) else { return };
    let (slug, id) = (p.slug.clone(), t.id.clone());
    push_cmd(items, "Back to Coordinator", "Return to the Coordinator conversation", Some("⌘["), Action::BackToCoordinator);
    if t.branch().is_some() {
        push_cmd(items, "Review changes", "Open the diff and merge controls for this thread", Some("⇧⌘D"), Action::ReviewThread(slug.clone(), id.clone()));
        let eff = s.effective(p);
        let prs_on = eff.pull_requests;
        let two_step = prs_on && eff.pr_landing_mode == loom_core::model::PrLandingMode::SignAndPushPr;
        let pr = t.pr.as_ref();
        let pr_live = pr.is_some_and(loom_core::pr::PullRequest::is_live);
        let merged_there = pr.filter(|p| p.state == loom_core::pr::PrState::Merged);
        let remote = pr.filter(|_| prs_on && pr_live);
        let pr_head_stale = remote.is_some_and(|p| p.state == loom_core::pr::PrState::Open && p.head.as_deref().is_some_and(|ph| t.git.head.as_deref().is_some_and(|lh| lh != ph)));
        let base = t.base().unwrap_or("main");
        let safeguards_clear = loom_core::checks::refusal(s.checks(&t.id), t.git.head.as_deref()).is_none();
        if two_step {
            let needs_sign_push = !pr_live || remote.is_some_and(|p| p.state == loom_core::pr::PrState::Draft) || pr_head_stale;
            if needs_sign_push && merged_there.is_none() && t.state.kind() == StateKind::ReadyForReview && !t.git.dirty && t.git.ahead > 0 && safeguards_clear {
                push_cmd(items, "Sign & push PR", "Sign commits, push with lease, and open or mark PR ready without merging", None, Action::SignAndPushPr(slug.clone(), id.clone()));
            }
        } else if prs_on && !pr_live && merged_there.is_none() && t.state.kind() == StateKind::ReadyForReview && !t.git.dirty && t.git.ahead > 0 {
            push_cmd(items, "Open PR on GitHub", "Push branch to origin and open a pull request", None, Action::OpenPr(slug.clone(), id.clone()));
        }
        let ready_to_merge = t.state.kind() == StateKind::ReadyForReview && !t.git.dirty && (t.git.ahead > 0 || remote.is_some() || merged_there.is_some()) && !t.pr.as_ref().is_some_and(|pr| pr.state == loom_core::pr::PrState::Draft) && !pr_head_stale && loom_core::readiness::holds(t, &v.threads).is_empty() && safeguards_clear;
        if ready_to_merge {
            if let Some(pr) = remote {
                push_cmd(items, &format!("Merge PR #{} on GitHub", pr.number), &format!("Merge PR #{} on GitHub and fast-forward local {base}", pr.number), None, Action::MergeThread(slug.clone(), id.clone(), MergeTarget::GitHubPr));
            } else if let Some(pr) = merged_there.filter(|_| prs_on) {
                push_cmd(items, &format!("Mark PR #{} merged", pr.number), &format!("Mark thread merged and fast-forward local {base}"), None, Action::MergeThread(slug.clone(), id.clone(), MergeTarget::GitHubPr));
            } else if merged_there.is_none() && !two_step {
                push_cmd(items, &format!("Merge locally into {base}"), "Local git merge only · nothing is pushed", None, Action::MergeThread(slug.clone(), id.clone(), MergeTarget::LocalOnly));
            }
        }
    }
    push_cmd(items, "Open checkpoints", "Revert this thread's files or chat to an earlier turn", Some("⇧⌘H"), Action::OpenCheckpoints(id.clone()));
    if matches!(t.workspace, loom_core::model::Workspace::Worktree { .. }) && !t.read_only() && t.state.kind() != StateKind::Landing {
        push_cmd(items, "Fork into new worktree\u{2026}", "Duplicate committed HEAD into an independent worktree thread", None, Action::ForkThread(slug.clone(), id.clone()));
    }
    if t.state.kind() == StateKind::Working {
        push_cmd(items, "Stop thread", "Stop this thread's running turn", None, Action::StopThread(slug.clone(), id.clone()));
    }
    let can_resume_halt = matches!(t.state, ThreadState::Failed { .. } | ThreadState::Stopped { .. }) && !t.read_only();
    let can_resume_park = t.state.park().is_some() && t.state.kind() == StateKind::WaitingOnYou;
    if can_resume_halt || can_resume_park {
        push_cmd(items, "Resume thread", "Continue this thread's session", None, Action::ResumeThread(slug.clone(), id.clone()));
    }
    if t.state.kind() == StateKind::Resolved {
        push_cmd(items, "Reopen thread", "Move this thread out of Done", None, Action::ReopenThread(slug, id));
    } else if t.state.kind() != StateKind::Working {
        push_cmd(items, "Mark thread done", "Close this thread without merging", None, Action::ResolveThread(slug, id));
    }
}

fn push_projects_and_threads(s: &UiState, items: &mut Vec<Item>) {
    for p in &s.projects {
        items.push(Item { title: p.name.clone(), detail: p.goal.trim().to_owned(), kind: "Project", shortcut: None, action: Action::Project(p.slug.clone()), urgent: None });
    }
    let active_slug = s.current.as_deref();
    let mut ranked: Vec<(u8, i64, usize, &loom_core::model::Project, &loom_core::model::ThreadMeta)> = s.projects.iter().enumerate().flat_map(|(pi, p)| {
        let act = active_slug == Some(p.slug.as_str());
        s.views.get(&p.slug).into_iter().flat_map(move |v| v.threads.iter().map(move |t| {
            let b = match (act, t.display_state() == loom_core::model::DisplayState::Done) { (true, false) => 0, (false, false) => 1, (true, true) => 2, (false, true) => 3 };
            (b, t.updated.max(t.state.resolved_at().unwrap_or(0)), pi, p, t)
        }))
    }).collect();
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
    for (_, _, _, p, t) in ranked {
        items.push(Item { title: t.title.clone(), detail: format!("{} · {}", t.display_state().label(), p.name), kind: "Thread", shortcut: None, action: Action::Thread(p.slug.clone(), t.id.clone()), urgent: None });
    }
}

fn push_tour_commands(s: &UiState, items: &mut Vec<Item>) {
    let tour_dismissed = s.tour_guide == crate::state::TourGuideVis::Dismissed;
    if s.is_tour_active() {
        push_cmd(items, if tour_dismissed { "Resume feature guide" } else { "Focus feature guide" }, "Show the 8-step interactive feature guide", None, Action::ResumeTourGuide);
        push_cmd(items, "Exit tour sandbox", "Leave the disposable 0-token tour sandbox", None, Action::ExitTour);
    } else if tour_dismissed {
        push_cmd(items, "Resume feature guide", "Reopen the 8-step interactive feature guide (0 tokens)", None, Action::ResumeTourGuide);
    } else {
        push_cmd(items, "Start interactive tour", "Explore Loom's 8 core features in a 0-token sandbox", None, Action::OpenTour);
    }
}

/// Every row, before the query: context thread commands, project/app commands, projects, then threads.
pub fn all(s: &UiState) -> Vec<Item> {
    let mut items = Vec::new();
    let has_project = s.project().is_some();
    push_open_thread_commands(s, &mut items);
    if !needs_you_jump_targets(s).is_empty() {
        push_cmd(&mut items, "Next needs you", "Jump to the next thread waiting on you or ready to review", Some("⌘]"), Action::NextNeedsYou);
        push_cmd(&mut items, "Previous needs you", "Jump to the previous thread waiting on you or ready to review", Some("⌥⌘]"), Action::PrevNeedsYou);
    }
    push_cmd(&mut items, "Loom Settings", "App-wide settings for this Mac", Some("⌘,"), Action::OpenLoomSettings);
    push_cmd(&mut items, &format!("What's new in Loom {}", super::whats_new::CURRENT_RELEASE.key), "Show visual highlights for this release", None, Action::OpenWhatsNew);
    push_cmd(&mut items, "Toggle sidebar", "Switch between full sidebar and 56 pt icon rail", Some("⇧⌘B"), Action::ToggleSidebar);
    if has_project {
        push_cmd(&mut items, "Project Settings", "This project's settings", Some("⌘;"), Action::OpenSettings);
        push_cmd(&mut items, "Toggle Needs you", "Show or hide the Needs you rail", Some("⌥⌘I"), Action::ToggleOverview);
        push_cmd(&mut items, "Open Plan", "View project Goal, To-do, and Decisions", None, Action::OpenPlan);
        push_cmd(&mut items, "Open Files", "Browse project library and thread files", None, Action::OpenFiles);
        push_cmd(&mut items, "Open Scheduled", "Manage local recurring scheduled jobs and guardrails", None, Action::OpenScheduled);
        push_cmd(&mut items, "Ideas", "Show grounded thread ideas for this project", Some("⇧⌘I"), Action::ToggleConstellation);
    }
    if s.open_thread.is_some() {
        push_cmd(&mut items, "Thread details", "Show branch, safeguards, ports, and worktree info", Some("⌃⌘I"), Action::ToggleThreadDetails);
    }
    push_tour_commands(s, &mut items);
    push_cmd(&mut items, "New project", "Start a project", Some("⌘N"), Action::NewProject);
    if has_project {
        push_cmd(&mut items, "Toggle terminal", "Show or hide the terminal under the page", Some("⌘J"), Action::ToggleTerminal);
        push_cmd(&mut items, "Split terminal right", "Split the active terminal pane vertically to the right", Some("⌘D"), Action::SplitTerminalRight);
        push_cmd(&mut items, "Split terminal down", "Split the active terminal pane horizontally below", Some("⇧⌘D"), Action::SplitTerminalDown);
        if crate::terminal::pane_count(s) > 1 {
            push_cmd(&mut items, "Close terminal pane", "Close the active split terminal pane", Some("⌘W"), Action::CloseTerminalPane);
        }
        push_cmd(&mut items, "Restart terminal", "Start a fresh shell in this view's folder", None, Action::RestartTerminal);
    }
    if let Some(p) = s.project() {
        if let Some(v) = s.view() {
            for a in &v.base_ahead {
                let title = if p.repos.len() > 1 { format!("Push {} to origin ({})", a.base, a.repo) } else { format!("Push {} to origin", a.base) };
                push_cmd(&mut items, &title, &format!("Push {} ahead on {} to origin (fast-forward only)", loom_core::words::plural(a.ahead, "commit"), a.base), None, Action::PushBase(p.slug.clone(), Some(a.repo.clone())));
            }
        }
        if !p.repos.is_empty() {
            if s.effective(p).pull_requests {
                push_cmd(&mut items, "Check out PR into thread\u{2026}", "Fetch a GitHub pull request into a new worktree thread", None, Action::CheckoutPr(p.slug.clone()));
            }
            push_cmd(&mut items, "Sync base branch", "Fetch origin and fast-forward clean local base branches", None, Action::SyncBase(p.slug.clone()));
        }
        let (verb, detail) = if s.is_pinned(&p.slug) { ("Unpin project", format!("{} leaves the top of the sidebar", p.name)) } else { ("Pin project", format!("{} stays at the top of the sidebar", p.name)) };
        push_cmd(&mut items, verb, &detail, None, Action::TogglePin(p.slug.clone()));
    }
    if s.projects.len() > 1 {
        push_cmd(&mut items, "Filter projects", "Narrow the sidebar by name or status", Some("⌥⌘F"), Action::FilterProjects);
    }
    push_projects_and_threads(s, &mut items);
    items
}

fn score_clean(
    items: &[Item],
    q: &str,
    words: &[&str],
    frecency: &loom_core::search::FrecencyTable,
    now: i64,
) -> Vec<(i64, usize, Item)> {
    let mut scored: Vec<(i64, usize, Item)> = items
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let title = item.title.to_lowercase();
            // A thread is found by its title, and by its id as the fallback: the app never shows
            // the id, but a branch name or a log line may.
            let id = if let Action::Thread(_, tid) = &item.action { tid.as_str() } else { "" };
            let hay = format!("{} {} {} {id}", item.title, item.detail, item.kind).to_lowercase();
            let base = if title.starts_with(q) {
                30_000 - title.len() as i64
            } else if words.iter().all(|w| title.contains(w)) {
                20_000 - title.len() as i64
            } else if words.iter().all(|w| hay.contains(w)) {
                10_000 - hay.len() as i64
            } else if words.len() == 1 && q.chars().count() >= 2 {
                listbox::fuzzy(q, &item.title)
                    .map(|sc| 5_000 + sc)
                    .or_else(|| listbox::fuzzy(q, &format!("{} {}", item.title, item.detail)))?
            } else {
                return None;
            };
            let boost = item.action.frecency_key().map_or(0, |k| frecency.boost(&k, now));
            Some((base + boost, idx, item.clone()))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored
}

fn match_message_hits(s: &UiState, slug: &str) -> MatchResult {
    let now = s.now();
    let threads = s.views.get(slug).map_or(&[][..], |v| v.threads.as_slice());
    let items = s
        .palette_search
        .hits
        .iter()
        .take(MAX_ROWS)
        .map(|hit| {
            let (source_label, tid) = match &hit.source {
                SearchSource::Coordinator => ("Coordinator".to_owned(), None),
                SearchSource::Thread { tid, title } => (title.clone(), Some(tid.clone())),
            };
            let speaker = hit.speaker.label();
            let age = theme::age(now, hit.ts);
            let detail = if source_label == speaker { format!("{source_label} · {age}") } else { format!("{source_label} · {speaker} · {age}") };
            let snippet = loom_core::files::strip_markdown_plain(&super::mention::with_titles(threads, &hit.snippet));
            Item { title: snippet, detail, kind: "Message", shortcut: None, action: Action::Message { slug: slug.to_owned(), tid, entry_n: hit.entry_n }, urgent: None }
        })
        .collect();
    MatchResult { items, note: s.palette_search.fallback_note.clone() }
}

/// Maximum live items pinned in `⌘K`'s "Needs you across projects" group before typing.
const PALETTE_URGENT_CAP: usize = 5;

fn pinned_urgent_items(s: &UiState) -> Vec<Item> {
    crate::urgency::select(s)
        .urgent
        .into_iter()
        .take(PALETTE_URGENT_CAP)
        .map(|u| {
            let action = match u.tid {
                Some(tid) => Action::Thread(u.slug.clone(), tid),
                None => Action::Project(u.slug.clone()),
            };
            Item {
                title: u.title,
                detail: u.project_name,
                kind: u.kind.label(),
                shortcut: None,
                action,
                urgent: Some(UrgentRowMeta { slug: u.slug, kind: u.kind }),
            }
        })
        .collect()
}

/// The rows that match the query and scope, together with an optional zero-result fallback note.
/// Exact/word-substring/subsequence matches rank in Tiers 1–5 (`30_000`, `20_000`, `10_000`,
/// `5_000`, `0`) with a `0..=40` frecency tiebreak inside each tier; single-word typos run as a
/// second pass in Tier 6 (`-10_000`); multi-word zero-hit queries drop trailing words one by one.
pub fn match_results(s: &UiState) -> MatchResult {
    if s.palette_scope == PaletteScope::Messages && let Some(p) = s.project() {
        return match_message_hits(s, &p.slug);
    }
    let orig = s.palette_query.text.trim();
    if orig.is_empty() {
        let items = pinned_urgent_items(s).into_iter().chain(all(s)).take(MAX_ROWS).collect();
        return MatchResult { items, note: None };
    }
    let q = orig.to_lowercase();
    let words: Vec<&str> = q.split_whitespace().collect();
    let base_items = all(s);
    let now = s.now();
    let clean = score_clean(&base_items, &q, &words, &s.frecency, now);
    if !clean.is_empty() {
        return MatchResult { items: clean.into_iter().take(MAX_ROWS).map(|(_, _, item)| item).collect(), note: None };
    }
    if words.len() == 1 && q.chars().count() >= listbox::TYPO_MIN_LEN {
        let mut typo: Vec<(i64, usize, Item)> = base_items
            .iter()
            .enumerate()
            .filter_map(|(idx, item)| {
                let sc = listbox::fuzzy_typo(&q, &item.title)
                    .map(|(_, sc)| sc + 100)
                    .or_else(|| listbox::fuzzy_typo(&q, &format!("{} {}", item.title, item.detail)).map(|(_, sc)| sc))?;
                let boost = item.action.frecency_key().map_or(0, |k| s.frecency.boost(&k, now));
                Some((-10_000 + sc + boost, idx, item.clone()))
            })
            .collect();
        typo.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        if !typo.is_empty() {
            return MatchResult {
                items: typo.into_iter().take(MAX_ROWS).map(|(_, _, item)| item).collect(),
                note: Some(format!("No exact match for “{orig}” · closest matches:")),
            };
        }
    }
    if words.len() > 1 {
        let orig_words: Vec<&str> = orig.split_whitespace().collect();
        for keep in (1..words.len()).rev() {
            let sub_q = words[..keep].join(" ");
            let sub = score_clean(&base_items, &sub_q, &words[..keep], &s.frecency, now);
            if !sub.is_empty() {
                let dropped = orig_words.get(keep..).map_or_else(String::new, |w| w.join(" "));
                return MatchResult {
                    items: sub.into_iter().take(MAX_ROWS).map(|(_, _, item)| item).collect(),
                    note: Some(format!("No match for “{orig}” · showing without “{dropped}”:")),
                };
            }
        }
    }
    MatchResult::default()
}

/// The rows that match the query: thin wrapper over [`match_results`] keeping existing callers intact.
pub fn matches(s: &UiState) -> Vec<Item> {
    match_results(s).items
}

fn thread_entry_key(items: &[loom_core::model::TranscriptItem], entry_n: u64) -> String {
    let on_rail = items.iter().find(|i| i.n == entry_n).is_some_and(|i| {
        !matches!(i.body, loom_core::model::Item::User { .. } | loom_core::model::Item::Local { .. })
    });
    if on_rail { format!("rail:{entry_n}") } else { format!("item:{entry_n}") }
}

/// Switch `⌘K` scope (`All` ↔ `Messages`), keeping keyboard focus in `palette-input`.
pub fn set_scope(s: &mut UiState, scope: PaletteScope, tx: &mut Tx) {
    if scope == PaletteScope::Messages && s.project().is_none() {
        return;
    }
    if s.palette_scope == scope {
        tx.focus("palette-input", false);
        return;
    }
    s.palette_scope = scope;
    s.palette_sel = 0;
    tx.scroll_to_y("palette-scroll", 0.0);
    s.palette_search = crate::state::PaletteSearch { seq: s.palette_search.seq + 1, ..Default::default() };
    if scope == PaletteScope::Messages {
        let q = s.palette_query.text.trim().to_owned();
        // Dispatch immediately on scope toggle if the user already typed a query.
        s.palette_search.typed = (q, s.clock - SEARCH_DEBOUNCE);
        tx.wake_at(s.clock);
    }
    tx.focus("palette-input", false);
}

fn tick_pending_reveal(s: &mut UiState, tx: &mut Tx) -> bool {
    let Some(reveal) = s.pending_reveal.clone() else { return false };
    match reveal {
        PendingReveal::Conv { slug, entry_n } => {
            if s.current.as_deref() == Some(slug.as_str())
                && s.open_thread.is_none()
                && s.views.get(&slug).is_some_and(|v| v.conv.iter().any(|e| e.n == entry_n))
            {
                s.follow.conv = false;
                s.expanded_user_bubbles.insert(super::conversation::conv_bubble_key(&slug, entry_n));
                tx.scroll_into_view(format!("entry:{entry_n}"));
                s.pending_reveal = None;
                return true;
            }
        }
        PendingReveal::Thread { slug, tid, entry_n } => {
            if s.current.as_deref() == Some(slug.as_str())
                && s.open_thread.as_deref() == Some(tid.as_str())
                && let Some(items) = s.views.get(&slug).and_then(|v| v.transcripts.get(&tid))
            {
                s.follow.thread = false;
                s.expanded_user_bubbles.insert(super::conversation::thread_bubble_key(&slug, &tid, entry_n));
                tx.scroll_into_view(thread_entry_key(items, entry_n));
                s.pending_reveal = None;
                return true;
            }
        }
    }
    false
}

/// Drive debounced `Messages` search dispatch, 2 s batched frecency persistence, and deferred
/// `pending_reveal` scroll jumps once an unloaded transcript arrives.
pub fn tick(s: &mut UiState, clock: f64, tx: &mut Tx) -> bool {
    if let Some(dirty_at) = s.frecency_dirty_at {
        let due = dirty_at + FRECENCY_SAVE_DEBOUNCE;
        if clock >= due {
            s.frecency_persisted = s.frecency.entries.clone();
            s.frecency_dirty_at = None;
        } else {
            tx.wake_at(due);
        }
    }
    let mut changed = tick_pending_reveal(s, tx);
    if s.palette_open && std::mem::take(&mut s.palette_search.scroll_reset) {
        tx.scroll_to_y("palette-scroll", 0.0);
    }
    if !s.palette_open || s.palette_scope != PaletteScope::Messages || s.harness.fixture {
        return changed;
    }
    let Some(slug) = s.current.clone() else { return changed };
    let query = s.palette_query.text.trim().to_owned();
    if query != s.palette_search.typed.0 {
        s.palette_search.typed = (query.clone(), clock);
    }
    if query.is_empty() {
        if !s.palette_search.hits.is_empty() || s.palette_search.fallback_note.is_some() || s.palette_search.pending || !s.palette_search.dispatched_for.is_empty() {
            s.palette_search = crate::state::PaletteSearch { seq: s.palette_search.seq + 1, ..Default::default() };
            s.palette_sel = 0;
            tx.scroll_to_y("palette-scroll", 0.0);
            changed = true;
        }
        return changed;
    }
    if query == s.palette_search.dispatched_for && slug == s.palette_search.dispatched_slug {
        return changed;
    }
    let due = s.palette_search.typed.1 + SEARCH_DEBOUNCE;
    if clock < due {
        tx.wake_at(due);
        return changed;
    }
    s.palette_search.seq += 1;
    let seq = s.palette_search.seq;
    s.palette_search.dispatched_for = query.clone();
    s.palette_search.dispatched_slug = slug.clone();
    s.palette_search.pending = true;
    s.send(Command::Palette(PaletteOp::SearchMessages { slug, seq, query }));
    true
}

fn run_message_jump(s: &mut UiState, slug: String, tid: Option<String>, entry_n: u64, tx: &mut Tx) {
    tx.instant();
    leave_subscreen(s, true);
    s.select_project(&slug);
    if let Some(tid) = tid {
        s.open_thread(&tid);
        s.follow.thread = false;
        s.expanded_user_bubbles.insert(super::conversation::thread_bubble_key(&slug, &tid, entry_n));
        if let Some(items) = s.views.get(&slug).and_then(|v| v.transcripts.get(&tid)) {
            tx.scroll_into_view(thread_entry_key(items, entry_n));
        } else {
            s.pending_reveal = Some(PendingReveal::Thread { slug, tid, entry_n });
        }
    } else {
        s.open_thread = None;
        s.checkpoints = None;
        s.follow.conv = false;
        s.expanded_user_bubbles.insert(super::conversation::conv_bubble_key(&slug, entry_n));
        if s.views.get(&slug).is_some_and(|v| v.conv.iter().any(|e| e.n == entry_n)) {
            tx.scroll_into_view(format!("entry:{entry_n}"));
        } else {
            s.pending_reveal = Some(PendingReveal::Conv { slug, entry_n });
        }
    }
}

fn run_thread_action(s: &mut UiState, action: Action, tx: &mut Tx) {
    match action {
        Action::ReviewThread(slug, tid) => { tx.instant(); leave_subscreen(s, true); super::board::open_review(s, &slug, &tid); }
        Action::OpenPr(slug, tid) => s.press_open_pr(&slug, &tid),
        Action::SignAndPushPr(slug, tid) => s.press_sign_and_push_pr(&slug, &tid),
        Action::MergeThread(slug, tid, target) => s.press_merge(&slug, &tid, target),
        Action::OpenCheckpoints(tid) => { tx.instant(); leave_subscreen(s, true); s.open_thread(&tid); s.checkpoints = Some(tid); }
        Action::ForkThread(slug, tid) => {
            let source_title = s.thread(&tid).map(|t| t.title.clone()).unwrap_or_else(|| tid.clone());
            s.fork_dialog = crate::state::ForkDialog { open: true, slug, tid, source_title, prompt: rune::TextEdit::default() };
            tx.focus_when_shown("fork-prompt", false);
        }
        Action::CheckoutPr(slug) => {
            let default_repo = s.projects.iter().find(|p| p.slug == slug).and_then(|p| p.repos.first()).map(|r| r.name.clone());
            s.checkout_pr_dialog = crate::state::CheckoutPrDialog { open: true, slug, pr_ref: rune::TextEdit::default(), repo: default_repo, prompt: rune::TextEdit::default() };
            tx.focus_when_shown("checkout-pr-ref", false);
        }
        Action::StopThread(slug, tid) => s.send(Command::StopThread { slug, tid }),
        Action::ResumeThread(slug, tid) => {
            if s.thread(&tid).is_some_and(|t| t.state.park().is_some() && t.state.kind() == StateKind::WaitingOnYou) {
                s.send(Command::ContinueAfterLimit { slug, tid });
            } else {
                s.send(Command::ResumeThread { slug, tid });
            }
        }
        Action::ResolveThread(slug, tid) => s.send(Command::ResolveThread { slug, tid }),
        Action::ReopenThread(slug, tid) => s.send(Command::ReopenThread { slug, tid }),
        Action::OpenLoomSettings | Action::OpenWhatsNew | Action::OpenSettings | Action::ToggleOverview
        | Action::OpenPlan | Action::OpenFiles | Action::OpenScheduled | Action::ToggleConstellation | Action::ToggleSidebar
        | Action::ToggleThreadDetails | Action::NewProject
        | Action::TogglePin(_) | Action::FilterProjects | Action::ToggleTerminal | Action::SplitTerminalRight
        | Action::SplitTerminalDown | Action::CloseTerminalPane | Action::RestartTerminal | Action::SyncBase(_)
        | Action::PushBase(_, _) | Action::BackToCoordinator | Action::NextNeedsYou | Action::PrevNeedsYou
        | Action::OpenTour | Action::ResumeTourGuide | Action::ExitTour | Action::Project(_) | Action::Thread(_, _)
        | Action::Message { .. } => {}
    }
}

fn run(s: &mut UiState, action: Action, tx: &mut Tx) {
    s.close_palette();
    if let Some(key) = action.frecency_key() && s.frecency.record(&key, s.now()) {
        s.frecency_dirty_at = Some(s.clock);
    }
    match action {
        Action::OpenLoomSettings => s.open_loom_settings(),
        Action::OpenWhatsNew => s.open_whats_new(),
        Action::OpenSettings => if s.project().is_some() { if s.screen == Screen::LoomSettings { s.leave_loom_settings(); } s.open_project_settings(); },
        Action::ToggleOverview => { leave_subscreen(s, true); s.toggle_queue(); }
        Action::OpenPlan => { tx.instant(); leave_subscreen(s, true); s.open_overview(crate::state::OverviewTab::Plan); }
        Action::OpenFiles => { tx.instant(); leave_subscreen(s, true); s.open_overview(crate::state::OverviewTab::Context); }
        Action::OpenScheduled => { tx.instant(); leave_subscreen(s, true); s.open_overview(crate::state::OverviewTab::Scheduled); }
        Action::ToggleConstellation => { tx.instant(); leave_subscreen(s, true); s.toggle_constellation(); }
        Action::ToggleSidebar => { tx.instant(); s.toggle_sidebar(); }
        Action::ToggleThreadDetails => {
            tx.instant();
            leave_subscreen(s, true);
            if let Some(tid) = s.open_thread.clone() {
                let k = super::thread::details_menu_key(&tid);
                s.open_menu = if s.open_menu.as_deref() == Some(k.as_str()) { None } else { Some(k) };
            }
        }
        Action::NewProject => { s.new_project.open = true; tx.focus_when_shown("np-name", false); }
        Action::TogglePin(slug) => s.toggle_pin(&slug),
        Action::FilterProjects => { leave_subscreen(s, true); s.focus_project_filter(tx); }
        Action::ToggleTerminal => { leave_subscreen(s, true); if s.terminal.open { crate::terminal::hide(s, tx); } else { crate::terminal::open(s, tx); } }
        Action::SplitTerminalRight => { leave_subscreen(s, false); crate::terminal::split(s, crate::terminal::SplitDir::Right, tx); }
        Action::SplitTerminalDown => { leave_subscreen(s, false); crate::terminal::split(s, crate::terminal::SplitDir::Down, tx); }
        Action::CloseTerminalPane => { leave_subscreen(s, false); if let Some(pane) = crate::terminal::active_pane_id(s) { crate::terminal::close_pane(s, pane, tx); } }
        Action::RestartTerminal => { leave_subscreen(s, true); crate::terminal::restart(s); if !s.terminal.open { crate::terminal::open(s, tx); } }
        Action::SyncBase(slug) => s.send(Command::SyncBase { slug, repo: None }),
        Action::PushBase(slug, repo) => s.press_push_base(&slug, repo),
        Action::BackToCoordinator => { tx.instant(); leave_subscreen(s, true); s.open_thread = None; s.checkpoints = None; }
        Action::NextNeedsYou => { jump_needs_you(s, 1, tx); }
        Action::PrevNeedsYou => { jump_needs_you(s, -1, tx); }
        Action::OpenTour => super::tour::open(s, tx),
        Action::ResumeTourGuide => super::tour::resume(s, tx),
        Action::ExitTour => super::tour::exit(s, tx),
        Action::Project(slug) => { tx.instant(); leave_subscreen(s, true); s.select_project(&slug); }
        Action::Thread(slug, tid) => { tx.instant(); leave_subscreen(s, true); s.select_project(&slug); s.open_thread(&tid); }
        Action::Message { slug, tid, entry_n } => run_message_jump(s, slug, tid, entry_n, tx),
        a @ (Action::ReviewThread(_, _) | Action::OpenPr(_, _) | Action::SignAndPushPr(_, _) | Action::MergeThread(_, _, _)
            | Action::OpenCheckpoints(_) | Action::ForkThread(_, _) | Action::CheckoutPr(_) | Action::StopThread(_, _)
            | Action::ResumeThread(_, _) | Action::ResolveThread(_, _) | Action::ReopenThread(_, _)) => run_thread_action(s, a, tx),
    }
}

fn run_selected(s: &mut UiState, tx: &mut Tx) {
    let list = matches(s);
    if let Some(i) = list.get(s.palette_sel.min(list.len().saturating_sub(1))) {
        run(s, i.action.clone(), tx);
    }
}

fn handle_palette_input_key(s: &mut UiState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.is_command('k') && !ev.mods.shift && !ev.mods.alt {
        tx.instant();
        s.close_palette();
        return true;
    }
    let plain = !(ev.mods.cmd || ev.mods.alt || ev.mods.shift || ev.mods.ctrl);
    if plain && ev.key == Key::Tab && s.project().is_some() {
        tx.instant();
        let next = match s.palette_scope { PaletteScope::All => PaletteScope::Messages, PaletteScope::Messages => PaletteScope::All };
        set_scope(s, next, tx);
        return true;
    }
    let n = matches(s).len();
    let Some(action) = listbox::handle_key(ev, s.palette_sel, n, false) else { return false };
    tx.instant();
    match action {
        ListAction::Move(next) => {
            s.palette_sel = next;
            if next == 0 { tx.scroll_to_y("palette-scroll", 0.0); } else { tx.scroll_into_view_in("palette-scroll", format!("palette-item:{next}")); }
        }
        ListAction::Accept => run_selected(s, tx),
        ListAction::Dismiss => s.close_palette(),
    }
    true
}

fn palette_head(s: &UiState, k: &Kit, a11y: &ComboboxA11y, has_project: bool) -> El {
    let in_messages = has_project && s.palette_scope == PaletteScope::Messages;
    let placeholder = if in_messages { "Search messages in this project" } else { "Search projects, threads and commands" };
    let input = listbox::plain_combobox_input(k, &s.palette_query, placeholder, placeholder, Some(&rune_kit::glyphs::SEARCH), a11y, |f| {
        f.on_edit(|s: &mut UiState| &mut s.palette_query)
            .on_input_change(|s: &mut UiState, tx: &mut Tx| {
                s.palette_sel = 0;
                tx.scroll_to_y("palette-scroll", 0.0);
            })
            .on_submit(|s: &mut UiState, tx: &mut Tx| run_selected(s, tx))
            .on_input_key(handle_palette_input_key)
    })
    .key("palette-input");
    let scope_seg = has_project.then(|| {
        let seg_k = theme::segmented_kit(k);
        SegmentedControl::new(&["All", "Messages"], Some(usize::from(in_messages)))
            .label("Search scope")
            .fit()
            .on_pick(|s: &mut UiState, i, tx| {
                tx.instant();
                set_scope(s, if i == 1 { PaletteScope::Messages } else { PaletteScope::All }, tx);
            })
            .build(&seg_k)
            .key("palette-scope")
    });
    row()
        .w_full()
        .px(10.0)
        .py(6.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak)
        .child(col().grow(1.0).shrink().min_w(0.0).child(input))
        .children(scope_seg)
}

fn palette_item_row(s: &UiState, k: &Kit, i: usize, item: &Item, selected: bool) -> El {
    let action = item.action.clone();
    let mut lines = col().grow(1.0).shrink().min_w(0.0).gap(2.0).child(trunc::end(text(item.title.clone()).font(k.ty.ui_medium).color(k.c.text_base), item.title.clone()));
    if !item.detail.is_empty() { lines = lines.child(trunc::end(theme::faint(k, item.detail.clone()), item.detail.clone())); }
    let avatar = item.urgent.as_ref().and_then(|u| s.projects.iter().find(|p| p.slug == u.slug)).map(|p| crate::icons::avatar(k, p, 16.0));
    let trail = if let Some(u) = &item.urgent {
        Some(theme::pill(k, u.kind.label(), theme::state_color(k, u.kind.display_state())))
    } else if matches!(item.action, Action::Message { .. }) {
        None
    } else if !matches!(item.action, Action::Project(_) | Action::Thread(_, _)) {
        item.shortcut.map(|keys| row().key(format!("palette-item:{i}:shortcut")).h(20.0).px(6.0).center_y().radius(k.radius.sm).fill(k.c.layer_01).border(1.0, k.c.border_weak).child(theme::tech(k, keys).color(k.c.text_muted).nowrap()))
    } else {
        Some(theme::pill(k, item.kind, k.c.text_muted))
    };
    let a11y_label = if item.urgent.is_some() && !item.detail.is_empty() { trunc::cap_words(&format!("{}, {}", item.title, item.detail), 180) } else { trunc::cap_words(&item.title, 180) };
    let r = row().key(format!("palette-item:{i}")).w_full().px(10.0).py(8.0).gap(8.0).center_y().radius(k.radius.md)
        .fill(if selected { theme::selected_fill(k) } else { rune::Color::TRANSPARENT }).hover(k.c.hover)
        .role("option").label(a11y_label).description(item.kind).checked(selected)
        .on_press(move |s: &mut UiState, tx: &mut Tx| run(s, action.clone(), tx)).children(avatar).child(lines).children(trail);
    col().key(format!("palette-wrap:{i}")).w_full().px(4.0).child(r)
}

fn palette_group_head(k: &Kit, key: &'static str, title: &'static str, ink: rune::Color) -> El {
    row().key(key).w_full().px(14.0).pt(6.0).pb(2.0).child(text(title).font(k.ty.text_xsmall_medium).color(ink).a11y_hidden())
}

fn is_messages_searching(s: &UiState, in_messages: bool) -> bool {
    let q = s.palette_query.text.trim();
    in_messages && !q.is_empty() && (s.palette_search.pending || (!s.harness.fixture && (s.palette_search.dispatched_for != q || s.current.as_deref() != Some(s.palette_search.dispatched_slug.as_str()))))
}

#[derive(Clone, Copy)]
enum PaletteBodyMode {
    All,
    MessagesIdle,
    MessagesSearching,
}

fn palette_body(s: &UiState, k: &Kit, list: &[Item], sel: usize, mode: PaletteBodyMode) -> El {
    let mut body = col().key("palette-list").w_full().py(4.0).role("listbox").label("Results");
    let in_messages = !matches!(mode, PaletteBodyMode::All);
    if list.is_empty() {
        let empty_msg = match mode {
            PaletteBodyMode::MessagesIdle if s.palette_query.text.trim().is_empty() => "Type to search messages",
            PaletteBodyMode::MessagesSearching => "Searching messages\u{2026}",
            PaletteBodyMode::All | PaletteBodyMode::MessagesIdle => "Nothing matches",
        };
        let empty = col().key("palette-empty").w_full().padding(18.0).center().child(text(empty_msg).font(k.ty.ui_medium).color(k.c.text_base));
        body = if in_messages { body.grow(1.0).child(empty.grow(1.0)) } else { body.child(empty) };
    }
    let urgent_n = list.iter().take_while(|it| it.urgent.is_some()).count();
    if urgent_n > 0 { body = body.child(palette_group_head(k, "palette-urgent-head", "Needs you across projects", theme::state_color(k, loom_core::model::DisplayState::WaitingOnYou))); }
    for (i, item) in list.iter().enumerate() {
        if urgent_n > 0 && i == urgent_n { body = body.child(palette_group_head(k, "palette-commands-head", "Commands", k.c.text_muted)); }
        body = body.child(palette_item_row(s, k, i, item, i == sel));
    }
    body
}

pub fn palette(s: &UiState, k: &Kit, layer: &mut Vec<El>) {
    if !s.palette_open { return; }
    let has_project = s.project().is_some();
    let in_messages = has_project && s.palette_scope == PaletteScope::Messages;
    let searching_messages = is_messages_searching(s, in_messages);
    let mode = if !in_messages { PaletteBodyMode::All } else if searching_messages { PaletteBodyMode::MessagesSearching } else { PaletteBodyMode::MessagesIdle };
    let query_empty = s.palette_query.text.trim().is_empty();
    let res = match_results(s);
    let list = res.items;
    let sel = s.palette_sel.min(list.len().saturating_sub(1));
    let a11y = ComboboxA11y { list_key: "palette-list", active_option: (!list.is_empty()).then(|| format!("palette-item:{sel}")), expanded: true };
    let head = palette_head(s, k, &a11y, has_project);
    let fallback_note = res.note.map(|msg| row().key("palette-fallback-note").w_full().px(12.0).py(6.0).border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak).role("status").label(msg.clone()).child(trunc::end(theme::faint(k, msg.clone()), msg)));
    let body = palette_body(s, k, &list, sel, mode);
    let hint = if has_project { "↑↓ move · ↩ pick · Tab scope · Esc close" } else { "↑↓ move · ↩ pick · Esc close" };
    let count_el = if searching_messages {
        Some(theme::faint(k, "Searching\u{2026}").nowrap().key("palette-count"))
    } else if in_messages && query_empty {
        None
    } else {
        Some(theme::faint(k, loom_core::words::plural(list.len(), "result")).nowrap().key("palette-count"))
    };
    let foot = row().w_full().px(12.0).py(6.0).gap(8.0).border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak).child(trunc::end(theme::faint(k, hint), hint).grow(1.0).shrink()).children(count_el);
    let mut scroll = col().key("palette-scroll").w_full().shrink().min_h(0.0).scroll(ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).scroll_margin(theme::SCROLL_FADE).child(body);
    let mut panel = col().key("palette").w_full().max_w(520.0).max_h(PALETTE_MAX_H).shrink().min_h(0.0);
    if in_messages { panel = panel.h(PALETTE_MAX_H); scroll = scroll.grow(1.0); }
    let panel = panel.radius(k.radius.lg).fill(if k.dark { k.c.layer_02 } else { k.c.bg_base }).border(1.0, k.c.border_strong).clip_rounded(k.radius.lg).role("dialog").label("Command palette")
        .modal_tx(true, |s: &mut UiState, tx: &mut Tx| { tx.instant(); s.close_palette(); }).child(head).children(fallback_note).child(scroll).child(foot);
    layer.push(el().key("palette-scrim").absolute(0.0, 0.0).w_full().h_full().fill(k.c.scrim).a11y_hidden());
    layer.push(col().key("palette-layer").absolute(0.0, 0.0).w_full().h_full().px(16.0).pt(88.0).items_center().child(k.elevate(panel, &k.elevation.overlay)));
}
