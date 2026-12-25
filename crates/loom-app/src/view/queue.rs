//! The "Needs you" queue: the right rail of the main screen, and the same panel floating from the
//! toolbar badge when the window is narrow. One ranked list: what asks you (a question, a
//! permission, a failure, a manual park), what is ready for review, what is in
//! progress, and the first few done threads. Its footer opens the Overview sheet on Files or
//! Scheduled; "Show all" opens it on Threads.

use crate::focus_recovery::{self, RecoveryItem};
use crate::state::{OverviewTab, ProjectView, Screen, UiState};
use crate::theme;
use crate::trunc;
use crate::urgency::{self, CrossProjectTriage, ReadyItem, UrgentItem, UrgentKind};
use loom_core::autopilot::{AutopilotResume, AutopilotStage, clamp_max_loops};
use loom_core::hub::{Command, MergeTarget, PermChoice, ProjectEdit};
use loom_core::land_queue::LandQueueEntry;
use loom_core::model::*;
use loom_core::pr::{PrProgress, PrState, PullRequest};
use loom_core::readiness::{self, Hold, Slot};
use loom_core::words;
use rune::{El, ScrollSpec, Transition, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, SegmentedControl, Switch};
use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::rc::Rc;

/// The centre is the work surface. Below this width the queue leaves the layout and opens as a
/// floating panel from the toolbar, so the centre keeps its width.
pub const CENTRE_MIN: f32 = 460.0;
/// Done threads the queue shows; the Overview sheet has the rest.
const DONE_SHOWN: usize = 3;
/// Indent per level of a held Ready to land card under its prerequisite.
const HELD_INDENT: f32 = 16.0;
pub const RAIL_HEAD_HEIGHT: f32 = 40.0;
/// Estimated row height in points for virtualizing the right rail (`needs-list`).
const QUEUE_ROW_ESTIMATE: f32 = 76.0;

#[derive(Clone, Copy, Hash)]
enum ProgressKind {
    Working,
    PeerWaiting,
}

#[derive(Clone, Copy, Hash)]
enum DoneAllState {
    Collapsed,
    Expanded,
}

#[derive(Clone, Copy, Hash)]
enum DoneKeyMode {
    Direct,
    HeldOverlap,
}

/// Lightweight descriptor for one row in the virtualized right rail (`needs-list`).
#[derive(Hash)]
enum QueueRow {
    EmptyNoThreads,
    Autopilot { thread_idx: usize, tid: String },
    Stalled { thread_idx: usize, tid: String },
    Ask { thread_idx: usize, tid: String },
    Unrouted { idx: usize },
    RemoteOp { op_idx: usize, op_id: String },
    ScheduleAlert { job_idx: usize, job_id: String },
    ProjectQuery { pq_idx: usize, pq_id: String },
    Safeguard { thread_idx: usize, tid: String },
    Review { thread_idx: usize, tid: String },
    ReadyHead { unheld: usize, held: usize, total: usize },
    LandQueue,
    ReadyCard { thread_idx: usize, tid: String, depth: usize },
    ReadyMore { more: usize },
    PushBase { base_idx: usize, repo: String },
    ProgressHead { count: usize },
    ProgressLine { thread_idx: usize, tid: String, kind: ProgressKind },
    DoneHead { count: usize, expanded: bool },
    DoneLine { thread_idx: usize, tid: String, mode: DoneKeyMode },
    DoneAll { total: usize, state: DoneAllState },
}

impl QueueRow {
    fn key(&self) -> Cow<'static, str> {
        match self {
            QueueRow::EmptyNoThreads => Cow::Borrowed("needs-empty-row"),
            QueueRow::Autopilot { tid, .. } => Cow::Owned(format!("needs-autopilot:{tid}")),
            QueueRow::Stalled { tid, .. } => Cow::Owned(format!("needs-stall:{tid}")),
            QueueRow::Ask { tid, .. } => Cow::Owned(format!("needs-ask:{tid}")),
            QueueRow::Unrouted { idx } => Cow::Owned(format!("needs-unrouted:{idx}")),
            QueueRow::RemoteOp { op_id, .. } => Cow::Owned(format!("needs-remote:{op_id}")),
            QueueRow::ScheduleAlert { job_id, .. } => Cow::Owned(format!("needs-sched:{job_id}")),
            QueueRow::ProjectQuery { pq_id, .. } => Cow::Owned(format!("needs-pq:{pq_id}")),
            QueueRow::Safeguard { tid, .. } => Cow::Owned(format!("needs-safeguard:{tid}")),
            QueueRow::Review { tid, .. } => Cow::Owned(format!("needs-ready:{tid}")),
            QueueRow::ReadyHead { .. } => Cow::Borrowed("needs-ready-group"),
            QueueRow::LandQueue => Cow::Borrowed("needs-land-queue"),
            QueueRow::ReadyCard { tid, depth, .. } => {
                if *depth > 0 {
                    Cow::Owned(format!("needs-ready-indent:{tid}"))
                } else {
                    Cow::Owned(format!("needs-ready:{tid}"))
                }
            }
            QueueRow::ReadyMore { .. } => Cow::Borrowed("needs-ready-more-row"),
            QueueRow::PushBase { repo, .. } => Cow::Owned(format!("needs-push-base:{repo}")),
            QueueRow::ProgressHead { .. } => Cow::Borrowed("needs-progress"),
            QueueRow::ProgressLine { tid, .. } => Cow::Owned(format!("needs-line:{tid}")),
            QueueRow::DoneLine { tid, mode, .. } => match mode {
                DoneKeyMode::Direct => Cow::Owned(format!("needs-line:{tid}")),
                DoneKeyMode::HeldOverlap => Cow::Owned(format!("needs-done-line:{tid}")),
            },
            QueueRow::DoneHead { .. } => Cow::Borrowed("needs-done"),
            QueueRow::DoneAll { .. } => Cow::Borrowed("needs-done-all-row"),
        }
    }
}

/// Which scope the Right Rail is showing (mounted only when `s.projects.len() >= 2`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum QueueScope {
    #[default]
    ThisProject,
    All,
}

/// The queue's own state.
#[derive(Clone, Debug, Default)]
pub struct QueueState {
    /// Right Rail scope (`This project` vs `All`). Ignored when `s.projects.len() < 2`.
    pub scope: QueueScope,
    /// While the pointer is in the queue: the Needs you cards it showed when the pointer came in.
    /// New cards wait behind "N new", so nothing moves under the pointer.
    pub hold: Option<Vec<String>>,
    /// While the pointer is in the queue: the Ready to land ids held in place so arriving or
    /// departing cards never shift rows under the pointer.
    pub ready_hold: Option<Vec<String>>,
    /// While the pointer is in the queue: the In progress ids held in place so finishing or
    /// starting turns never shift rows under the pointer.
    pub progress_hold: Option<Vec<String>>,
    /// Threads the user explicitly acted on during the current pointer hold (e.g. Allow once,
    /// Answer, Resume): allowed to transition immediately while unrelated background rows stay held.
    pub acted: Vec<String>,
    /// Pointer-hover hold for `All` mode urgent items (`UrgentItem.key`), freezing reorder under cursor.
    pub all_hold: Option<Vec<String>>,
    /// Pointer-hover hold for `All` mode Ready to land items (`ReadyItem.key`).
    pub all_ready_hold: Option<Vec<String>>,
    /// Cross-project `"{slug}:{tid}"` items acted on during an `All` mode hover hold.
    pub all_acted: Vec<String>,
    /// Signature `Vec<(slug, catch_up_entry_n)>` dismissed from the `All` mode away strip.
    pub away_strip_dismissed: Option<Vec<(String, u64)>>,
    /// The floating queue is open (narrow windows only).
    pub overlay: bool,
    /// Expand all Done threads inline in the rail instead of capping at `DONE_SHOWN`.
    pub done_all: bool,
    /// The last frame left no room to dock the queue (set by the main screen, read by the toggle).
    pub narrow: std::cell::Cell<bool>,
    /// The project and Needs you cards (id, title) the last announcement saw.
    announced: Option<(String, Vec<(String, String)>)>,
}

impl QueueState {
    /// Release all pointer holds (on pointer leave, "N new", scope toggle, or project switch).
    pub fn clear_holds(&mut self) {
        self.hold = None;
        self.ready_hold = None;
        self.progress_hold = None;
        self.acted.clear();
        self.all_hold = None;
        self.all_ready_hold = None;
        self.all_acted.clear();
    }

    /// Allow `tid` to move cleanly across rail sections during the current hover because the user
    /// just acted on it directly.
    pub fn follow_thread(&mut self, tid: &str) {
        if !self.acted.iter().any(|x| x == tid) {
            self.acted.push(tid.to_owned());
        }
    }

    /// Allow `(slug, tid)` to self-clear immediately during an `All` mode hover hold.
    pub fn follow_all(&mut self, slug: &str, tid: &str) {
        self.follow_thread(tid);
        let key = format!("{slug}:{tid}");
        if !self.all_acted.iter().any(|x| x == &key) {
            self.all_acted.push(key);
        }
    }
}

/// Active Right Rail scope: `All` is available only when two or more projects exist (SG-3).
pub fn effective_scope(s: &UiState) -> QueueScope {
    if s.projects.len() >= 2 { s.queue.scope } else { QueueScope::ThisProject }
}

fn done_safeguard_threads<'a>(s: &UiState, slug: &str, project_ap: bool, v: &'a ProjectView) -> Vec<&'a ThreadMeta> {
    let mut rows: Vec<&ThreadMeta> = v.threads.iter().filter(|t| {
        !super::model_deck::autopilot_needs_human(project_ap, t) && !super::model_deck::autopilot_hub_active(project_ap, t)
            && !is_ready_to_land(project_ap, v, t) && rank_for(v, t) == Rank::Done && urgency::needs_you_safeguards_live(s, slug, t) > 0
    }).collect();
    rows.sort_by_key(|t| Reverse(t.updated));
    rows
}

fn ready_safeguard_count(s: &UiState, slug: &str, project_ap: bool, v: &ProjectView) -> usize {
    v.threads.iter().filter(|t| is_ready_to_land(project_ap, v, t) && urgency::needs_you_safeguards_live(s, slug, t) > 0).count()
}

/// Canonical Needs-you count shared by both the toolbar badge (`needs-badge`) and the rail header (`needs-count`).
fn needs_you_count(s: &UiState, slug: &str, project_ap: bool, v: &ProjectView) -> usize {
    cards(project_ap, v).len() + urgency::unrouted_messages(v) + urgency::pending_remote_ops(v).len() + urgency::pending_project_queries(v).len()
        + done_safeguard_threads(s, slug, project_ap, v).len() + ready_safeguard_count(s, slug, project_ap, v)
}

/// How many items need you in the active Right Rail scope (`This project` or `All`).
pub(super) fn count(s: &UiState) -> usize {
    if effective_scope(s) == QueueScope::All {
        return urgency::select(s).urgent_count();
    }
    let Some((p, v)) = s.project().zip(s.view()) else { return 0 };
    needs_you_count(s, &p.slug, s.effective(p).autopilot, v)
}

/// Canonical `All · N` badge count derived directly from the unified cross-project selector (SG-1).
pub fn all_urgent_count(s: &UiState) -> usize {
    urgency::select(s).urgent_count()
}

/// Whether `tid` currently has a visible Needs-you card in the right rail (used by the Away
/// Summary card to decide between "Triage in rail →" and "Open thread →").
pub fn is_in_needs_you(s: &UiState, tid: &str) -> bool {
    let (Some(p), Some(v)) = (s.project(), s.view()) else { return false };
    let project_ap = s.effective(p).autopilot;
    cards(project_ap, v).iter().any(|t| t.id == tid)
}

/// The toolbar's way to the queue when it is not docked: the count, in the warning colour when
/// something needs you. `narrow` windows float the queue; wider ones open the rail.
pub(super) fn badge(s: &UiState, k: &Kit, narrow: bool) -> El {
    let n = count(s);
    let ink = if n > 0 { k.c.warning.icon } else { k.c.text_muted };
    let said = if n > 0 { format!("Needs you {}", words::number(n)) } else { "Needs you".to_owned() };
    let shown = narrow && s.queue.overlay;
    let tip = if shown { "Hide Needs you · ⌥⌘I" } else { "Show Needs you · ⌥⌘I" };
    let attention = s.view().is_some_and(|v| v.attention) && !s.queue_visible();
    let dot = if attention { theme::dot(ink).key("needs-dot") } else { theme::dot(ink) };
    theme::motion::appear(
        theme::motion::press(
            row()
                .key("needs-badge")
                .h(22.0)
                .px(8.0)
                .gap(5.0)
                .center_y()
                .radius(11.0)
                .fill(ink.alpha(0.14))
                .role("button")
                .label(said.clone())
                .help(tip)
                .focusable(true)
                .child(dot)
                .child(text(said).font(k.ty.text_xsmall_medium).color(ink).nowrap())
                .on_press(|s: &mut UiState| s.toggle_queue()),
        ),
        theme::motion::POPOVER,
    )
}

/// The queue as a floating panel under the toolbar. A press outside it, Escape, or its Close ×
/// button closes it. In Light mode a subtle 12% scrim separates white floating cards from the
/// white transcript underneath.
pub(super) fn floating(s: &UiState, k: &Kit) -> El {
    let mut catcher = rune::el()
        .key("needs-float-catcher")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .a11y_hidden()
        .on_press(|s: &mut UiState| s.queue.overlay = false);
    if let Some(scrim) = theme::float_scrim(k) {
        catcher = catcher.fill(scrim);
    }
    let panel = k
        .elevate(col().key("needs-float").role("region").label("Queue").w(384.0).radius(theme::PANE_RADIUS).fill(theme::rail(k)).clip_rounded(theme::PANE_RADIUS).child(needs_you_inner(s, k, true)), &k.elevation.floating)
        .pin(None, Some(56.0), Some(10.0), Some(10.0));
    // The fade sits on the layer, the element that mounts and unmounts: on the panel inside it,
    // the layer's own default fade (0.30 s in, 0.24 s out) would still hold it on screen.
    rune::el()
        .key("needs-float-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .child(catcher)
        .child(panel)
        .transition(Transition::opacity())
        .transition_motion(theme::motion::ease_out(theme::motion::POPOVER), theme::motion::ease_out(theme::motion::POPOVER * theme::motion::EXIT_RATIO))
}

/// Where a thread sits in the queue, most urgent first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    Asks,
    Review,
    InProgress,
    Done,
}

fn rank(t: &ThreadMeta) -> Rank {
    match t.display_state() {
        DisplayState::WaitingOnYou | DisplayState::ParkedOnLimit { manual: true } | DisplayState::Failed => Rank::Asks,
        DisplayState::ReadyForReview => Rank::Review,
        DisplayState::Working | DisplayState::Queued | DisplayState::Merging | DisplayState::ParkedOnLimit { manual: false } => Rank::InProgress,
        DisplayState::Stopped | DisplayState::Done => Rank::Done,
    }
}

fn needs_stall_card(v: &ProjectView, tid: &str) -> bool {
    v.stalls.get(tid).is_some_and(loom_core::stall::Stall::needs_you)
}

fn rank_for(v: &ProjectView, t: &ThreadMeta) -> Rank {
    if needs_stall_card(v, &t.id) {
        return Rank::Asks;
    }
    rank(t)
}

/// A ready thread that waits for another thread to land: nothing waits on you, so no card. A
/// hold only you can clear (its prerequisite closed without landing, a loop) keeps the card.
fn held_off(v: &ProjectView, t: &ThreadMeta) -> bool {
    let holds = loom_core::readiness::holds(t, &v.threads);
    !holds.is_empty() && holds.iter().all(|h| !h.needs_you())
}

fn is_ready_to_land(project_ap: bool, v: &ProjectView, t: &ThreadMeta) -> bool {
    !super::model_deck::autopilot_needs_human(project_ap, t)
        && !super::model_deck::autopilot_hub_active(project_ap, t)
        && matches!(readiness::slot(t, &readiness::holds(t, &v.threads)), Slot::Ready | Slot::Held)
}

/// Recovery card for a scheduled job auto-paused by the 3× failure circuit breaker or budget cap.
fn schedule_alert_card(k: &Kit, slug: &str, job: &loom_core::schedule::ScheduledJob) -> El {
    let is_breaker = matches!(job.pause_reason, Some(loom_core::schedule::SchedulePauseReason::FailureBreaker { .. }));
    let ink = theme::state_color(k, if is_breaker { DisplayState::Failed } else { DisplayState::WaitingOnYou });
    let reason = job.pause_reason.as_ref().map_or_else(|| "Paused".to_owned(), loom_core::schedule::SchedulePauseReason::summary);
    let sl = slug.to_owned();
    let jid = job.id.clone();
    let resume = Button::new("Resume job")
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Regular)
        .help("Resume this scheduled job and reset its failure counter")
        .on_press(move |s: &mut UiState| {
            s.send(Command::Schedule { slug: sl.clone(), op: loom_core::schedule::ScheduleOp::SetPaused { job_id: jid.clone(), paused: false } });
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(format!("needs-sched:{}:resume", job.id));
    let job_for_edit = job.clone();
    let edit = Button::new(if is_breaker { "Edit schedule" } else { "Adjust cap" })
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .help(if is_breaker { "Open Overview › Scheduled to edit this schedule" } else { "Open Overview › Scheduled to adjust spend caps" })
        .on_press(move |s: &mut UiState| {
            if is_breaker {
                s.schedule_form.load_job(&job_for_edit);
            } else {
                s.schedule_form.mode = crate::state::ScheduleFormMode::Guardrails;
            }
            s.open_overview(OverviewTab::Scheduled);
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(format!("needs-sched:{}:edit", job.id));
    theme::lifted_card(k)
        .key(format!("needs-sched:{}", job.id))
        .w_full()
        .padding(10.0)
        .gap(6.0)
        .role("region")
        .label(format!("{} paused: {reason}", job.name))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(theme::state_tile(k, &theme::WARN, ink))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(1.0)
                        .child(trunc::end(text(format!("{} paused", job.name)).font(k.ty.ui_medium).color(k.c.text_base), job.name.clone()))
                        .child(trunc::end(theme::tech(k, reason.clone()), reason)),
                ),
        )
        .child(row().w_full().gap(6.0).center_y().child(resume).child(edit))
}

fn is_peer_waiting(v: &ProjectView, t: &ThreadMeta) -> bool {
    readiness::slot(t, &readiness::holds(t, &v.threads)) == Slot::InProgressWaiting
}

/// The threads that get a `Needs you` card: asks, stalls, failures, manual parks, Auto-pilot
/// circuit-breaker/human escalations, and research Ready-for-review threads that do not belong to
/// `Ready to land` or `In progress` peer waits.
fn cards(project_ap: bool, v: &ProjectView) -> Vec<&ThreadMeta> {
    let mut c: Vec<&ThreadMeta> = v
        .threads
        .iter()
        .filter(|t| {
            if super::model_deck::autopilot_needs_human(project_ap, t) {
                return true;
            }
            if is_ready_to_land(project_ap, v, t) || is_peer_waiting(v, t) || super::model_deck::autopilot_hub_active(project_ap, t) {
                return false;
            }
            match rank_for(v, t) {
                Rank::Asks => true,
                Rank::Review => !held_off(v, t),
                Rank::InProgress | Rank::Done => false,
            }
        })
        .collect();
    // A stalled thread ranks after every direct ask (a question, a permission, a failure).
    c.sort_by_key(|t| {
        let r = if super::model_deck::autopilot_needs_human(project_ap, t) { Rank::Asks } else { rank_for(v, t) };
        (r, v.stalls.contains_key(&t.id) && rank(t) == Rank::InProgress, Reverse(t.updated))
    });
    c
}

fn card_ids(s: &UiState) -> Vec<String> {
    let project_ap = s.project().is_some_and(|p| s.effective(p).autopilot);
    s.view().map(|v| cards(project_ap, v).iter().map(|t| t.id.clone()).collect()).unwrap_or_default()
}

fn progress_threads_in<'a>(s: &UiState, p: &Project, v: &'a ProjectView) -> Vec<&'a ThreadMeta> {
    let project_ap = s.effective(p).autopilot;
    let mut rows: Vec<&ThreadMeta> = v.threads.iter().filter(|t| {
        !super::model_deck::autopilot_needs_human(project_ap, t)
            && !is_ready_to_land(project_ap, v, t)
            && (super::model_deck::autopilot_hub_active(project_ap, t) || is_peer_waiting(v, t) || rank_for(v, t) == Rank::InProgress
                || (is_current_thread_in(s, &p.slug, t) && v.stalls.contains_key(&t.id) && rank(t) == Rank::InProgress))
    }).collect();
    rows.sort_by_key(|t| Reverse(t.updated));
    rows
}

fn progress_threads<'a>(s: &UiState, project_ap: bool, v: &'a ProjectView) -> Vec<&'a ThreadMeta> {
    if let Some(p) = s.project() { return progress_threads_in(s, p, v); }
    let mut rows: Vec<&ThreadMeta> = v.threads.iter().filter(|t| {
        !super::model_deck::autopilot_needs_human(project_ap, t) && !is_ready_to_land(project_ap, v, t)
            && (super::model_deck::autopilot_hub_active(project_ap, t) || is_peer_waiting(v, t) || rank_for(v, t) == Rank::InProgress)
    }).collect();
    rows.sort_by_key(|t| Reverse(t.updated));
    rows
}

fn progress_ids(s: &UiState) -> Vec<String> {
    let project_ap = s.project().is_some_and(|p| s.effective(p).autopilot);
    s.view().map(|v| progress_threads(s, project_ap, v).into_iter().map(|t| t.id.clone()).collect()).unwrap_or_default()
}

#[derive(Clone, Copy)]
struct CardCtx<'a> {
    project: &'a Project,
    view: &'a ProjectView,
    all_mode: bool,
}

impl<'a> CardCtx<'a> {
    fn slug(self) -> &'a str {
        &self.project.slug
    }

    fn id_key(self, tid: &str) -> String {
        if self.all_mode { format!("{}:{tid}", self.project.slug) } else { tid.to_owned() }
    }

    fn perm_key(self, req: &str) -> String {
        if self.all_mode { format!("{}:{req}", self.project.slug) } else { req.to_owned() }
    }

    fn a11y_suffix(self) -> String {
        if self.all_mode { format!(" ({})", self.project.name) } else { String::new() }
    }

    fn stamp(self, k: &Kit) -> Option<El> {
        self.all_mode.then(|| project_stamp(k, self.project))
    }
}

fn project_stamp(k: &Kit, p: &Project) -> El {
    row()
        .key(format!("needs-stamp:{}", p.slug))
        .w_full()
        .gap(6.0)
        .center_y()
        .child(crate::icons::avatar(k, p, 16.0))
        .child(trunc::end(text(p.name.clone()).font(k.ty.caption()).color(k.c.text_muted), p.name.clone()).shrink().min_w(0.0))
        .a11y_hidden()
}

fn open_thread_in(s: &mut UiState, slug: &str, tid: &str, tx: &mut Tx) {
    tx.instant();
    if s.current.as_deref() != Some(slug) {
        s.select_project(slug);
    }
    s.open_thread(tid);
}

fn is_current_thread(s: &UiState, t: &ThreadMeta) -> bool {
    if s.screen == Screen::Review {
        s.review.as_ref().map(|r| r.tid.as_str()).or(s.open_thread.as_deref()) == Some(t.id.as_str())
    } else {
        s.open_thread.as_deref() == Some(t.id.as_str())
    }
}

fn is_current_thread_in(s: &UiState, slug: &str, t: &ThreadMeta) -> bool {
    s.current.as_deref() == Some(slug) && is_current_thread(s, t)
}

fn ask_wants_fill(s: &UiState, ctx: CardCtx<'_>, t: &ThreadMeta) -> bool {
    let viewing_transcript = s.screen == Screen::Main && s.current.as_deref() == Some(ctx.slug()) && s.open_thread.as_deref() == Some(t.id.as_str());
    if viewing_transcript {
        return false;
    }
    let items: &[TranscriptItem] = ctx.view.transcripts.get(&t.id).map(Vec::as_slice).unwrap_or(&[]);
    let report = items.iter().rev().find_map(|i| i.report().map(|r| (i.n, r)));
    if report.is_some_and(|(_, r)| r.is_decided() && !r.options.is_empty() && t.state.kind() == StateKind::WaitingOnYou) {
        return false;
    }
    let permission = items.iter().rev().filter_map(TranscriptItem::permission).find(|p| p.status == ReqStatus::Open);
    if permission.filter(|p| p.tool != "AskUserQuestion").is_some_and(|p| s.answering(&p.id).is_some()) {
        return false;
    }
    let decision = open_decision(items);
    if decision.as_ref().is_some_and(|d| s.answering(&super::thread::decision_key(ctx.slug(), &t.id, d.n)).is_some()) {
        return false;
    }
    if let Some(card) = decision {
        return card.requires_in_thread_review(t.kind())
            || card.recommended.is_some_and(|i| card.options.get(i).is_some_and(|o| !o.destructive));
    }
    permission.is_some_and(|it| it.tool != "AskUserQuestion" && it.scope.as_ref().is_none_or(|r| r.is_inside()))
}

fn ready_wants_fill(s: &UiState, p: &Project, t: &ThreadMeta, current: bool) -> bool {
    if current {
        return false;
    }
    let facts = super::board::facts_in(s, &p.slug, t);
    let eff = s.effective(p);
    let prs_on = eff.pull_requests;
    let two_step = prs_on && eff.pr_landing_mode == PrLandingMode::SignAndPushPr;
    let pr = t.pr.as_ref();
    let pr_live = pr.is_some_and(PullRequest::is_live);
    let merged_there = pr.filter(|p| p.state == PrState::Merged);
    let remote = pr.filter(|_| prs_on && pr_live);
    let pr_head_stale = remote.is_some_and(|p| p.state == PrState::Open && p.head.as_deref().is_some_and(|ph| t.git.head.as_deref().is_some_and(|lh| lh != ph)));
    let two_step_needs_sign_push = two_step && merged_there.is_none() && (remote.is_none_or(|p| p.state == PrState::Draft) || pr_head_stale);
    let show_open_pr = prs_on && !two_step && !pr_live && merged_there.is_none();
    let (can_land, landing, _) = land_gate(s, p, t, &facts);
    let pr_busy = !landing && s.pr_progress_in(&p.slug, &t.id).is_some_and(PrProgress::in_flight);
    let in_flight = matches!(t.state, ThreadState::Working | ThreadState::Queued { .. }) || t.pending_prompt;
    let can_open_pr = !landing && !in_flight && !pr_busy && t.git.ahead > 0 && !t.git.dirty;
    let checks_wait = loom_core::checks::refusal(&super::board::checks_shown_in(s, &p.slug, &t.id), t.git.head.as_deref());
    let conflict = readiness::Conflict::of(t) != readiness::Conflict::None;
    let blocked = readiness::blocked(&facts);
    let can_sign_push = can_open_pr && checks_wait.is_none() && !conflict && !blocked;
    let two_step_open_pr = two_step && !two_step_needs_sign_push && merged_there.is_none();
    let two_step_merge_ready = !two_step_open_pr || remote.is_some_and(|p| p.is_ready_to_merge());
    (two_step_needs_sign_push && can_sign_push)
        || (show_open_pr && can_open_pr)
        || (!two_step_needs_sign_push && !show_open_pr && can_land && two_step_merge_ready)
}

fn build_progress_line_in(s: &UiState, k: &Kit, ctx: CardCtx<'_>, t: &ThreadMeta, kind: ProgressKind, activity: &crate::strip::Model) -> El {
    let (p, v) = (ctx.project, ctx.view);
    let slug = p.slug.as_str();
    let eff = s.effective(p);
    let (project_ap, ap_cap) = (eff.autopilot, clamp_max_loops(eff.autopilot_max_loops));
    let now = s.now();
    let current = is_current_thread_in(s, slug, t);
    match kind {
        ProgressKind::PeerWaiting => {
            let holds = super::board::holds_in(s, slug, t);
            let stopped = holds.iter().any(|h| matches!(h, Hold::Waiting { on_stopped: true, .. }));
            let words = readiness::waiting_words(&holds).unwrap_or_else(|| "Waiting on peer".to_owned());
            let ink = if stopped { k.c.warning.icon } else { k.c.text_muted };
            waiting_line(k, ctx, t, words, ink, now, current)
        }
        ProgressKind::Working => {
            let act = v.activity.iter().find(|a| a.tid == t.id);
            let stale_done = match (act, t.steps.as_ref()) {
                (Some(a), Some(list)) if list.written_at < a.turn_started => {
                    let (d, n) = list.progress();
                    n > 0 && d == n
                }
                (Some(a), None) => a.action == loom_core::activity::STARTING && a.steps.as_ref().is_some_and(|g| g.step.is_none() && g.done >= g.total),
                _ => false,
            };
            let glance = (!stale_done).then(|| act.and_then(|a| a.steps.clone())).flatten();
            let chip = activity.chip(slug, &t.id);
            let step_line = match (chip, glance.as_ref().and_then(|g| g.step.clone())) {
                (Some(c), Some(step)) if c.tone != crate::strip::Tone::Warn => Some(match &c.elapsed {
                    Some(e) => format!("{step} · {e}"),
                    None => step,
                }),
                _ => None,
            };
            let wait = act.and_then(|a| a.wait.as_ref()).filter(|(_, until)| *until > now).map(|(job, until)| format!("Waiting for {job} until {}", loom_core::clock::format_clock(*until)));
            let phase = act.and_then(|a| v.transcripts.get(&t.id).and_then(|items| crate::strip::settled_phase(items, a.turn_started)));
            let phase_line = match (chip, act) {
                (Some(c), Some(a)) if step_line.is_none() && c.tone != crate::strip::Tone::Warn && c.elapsed.is_some() && (phase.is_some() || a.action != loom_core::activity::STARTING) => {
                    let queued = if a.queued > 0 { format!(" · {} queued", words::number(a.queued)) } else { String::new() };
                    Some(format!("{}{queued} · {}", phase.map_or("Working", |p| p.words()), c.elapsed.as_deref().unwrap_or_default()))
                }
                _ => None,
            };
            let base_sub = wait.or(step_line).or(phase_line).or_else(|| chip.map(|c| c.subtitle())).or_else(|| (!t.reason().is_empty()).then(|| super::mention::with_titles(&v.threads, &t.reason_words()))).unwrap_or_default();
            let ap_active = super::model_deck::autopilot_shepherding(project_ap, t);
            let sub = if ap_active { autopilot_row_subtitle(t, &base_sub, ap_cap) } else { base_sub };
            let sub = match v.stalls.get(&t.id) {
                Some(st) => (format!("{} · {}", st.label(), st.age_text(now)), Some(theme::state_color(k, DisplayState::WaitingOnYou))),
                None => (sub, None),
            };
            line(k, ctx, t, sub, now, current, (glance.as_ref(), ap_active))
        }
    }
}

fn build_queue_tail_row(s: &UiState, k: &Kit, ctx: CardCtx<'_>, row_spec: &QueueRow, activity_cell: &std::cell::OnceCell<crate::strip::Model>) -> El {
    let v = ctx.view;
    let now = s.now();
    match row_spec {
        QueueRow::ReadyMore { more } => row().key("needs-ready-more-row").w_full().px(4.0).child(
            Button::new(format!("+{} more", words::number(*more)))
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut UiState| s.board.all = true)
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key("needs-ready-more"),
        ),
        QueueRow::ProgressHead { count } => section_head(k, "progress", "In progress", *count, theme::state_color(k, DisplayState::Working)),
        QueueRow::ProgressLine { thread_idx, kind, .. } => match v.threads.get(*thread_idx) {
            Some(t) => build_progress_line_in(s, k, ctx, t, *kind, activity_cell.get_or_init(|| crate::strip::model(s))),
            None => col(),
        },
        QueueRow::DoneHead { count, expanded } => done_section_head(k, *count, *expanded),
        QueueRow::DoneLine { thread_idx, tid, mode } => match v.threads.get(*thread_idx) {
            Some(t) => {
                let sub = super::plan::outcome(v, t).unwrap_or_default();
                let el = line(k, ctx, t, (sub, None), now, is_current_thread(s, t), (None, false));
                match mode {
                    DoneKeyMode::Direct => el,
                    DoneKeyMode::HeldOverlap => col().key(format!("needs-done-line:{tid}")).w_full().child(el),
                }
            }
            None => col(),
        },
        QueueRow::DoneAll { total, state } => {
            let lbl = match state {
                DoneAllState::Expanded => "Show fewer".to_owned(),
                DoneAllState::Collapsed => format!("Show all {}", words::number(*total)),
            };
            row().key("needs-done-all-row").w_full().px(4.0).child(
                Button::new(lbl)
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Regular)
                    .on_press(|s: &mut UiState| s.queue.done_all = !s.queue.done_all)
                    .build(k)
                    .press_scale(theme::motion::PRESS_SCALE)
                    .key("needs-done-all"),
            )
        }
        QueueRow::EmptyNoThreads | QueueRow::Autopilot { .. } | QueueRow::Stalled { .. } | QueueRow::Ask { .. }
        | QueueRow::Unrouted { .. } | QueueRow::RemoteOp { .. } | QueueRow::ScheduleAlert { .. } | QueueRow::ProjectQuery { .. } | QueueRow::Safeguard { .. }
        | QueueRow::Review { .. } | QueueRow::ReadyHead { .. } | QueueRow::LandQueue | QueueRow::ReadyCard { .. } | QueueRow::PushBase { .. } => col(),
    }
}

fn build_queue_row(s: &UiState, k: &Kit, row_spec: &QueueRow, allow_fill: bool, activity_cell: &std::cell::OnceCell<crate::strip::Model>) -> El {
    let (Some(p), Some(v)) = (s.project(), s.view()) else { return col() };
    let ctx = CardCtx { project: p, view: v, all_mode: false };
    let ap_cap = clamp_max_loops(s.effective(p).autopilot_max_loops);
    let now = s.now();
    let mut fill = allow_fill;
    match row_spec {
        QueueRow::EmptyNoThreads => col().key("needs-empty-row").w_full().px(4.0).child(text("No threads yet. Describe work in the conversation and Loom hands it to a thread.").key("needs-empty").font(k.ty.caption()).color(k.c.text_muted).wrap()),
        QueueRow::Autopilot { thread_idx, .. } => v.threads.get(*thread_idx).map_or_else(col, |t| autopilot_card(k, ctx, t, ap_cap, now, is_current_thread(s, t), Some(&mut fill))),
        QueueRow::Stalled { thread_idx, .. } => v.threads.get(*thread_idx).and_then(|t| v.stalls.get(&t.id).map(|st| (t, st))).map_or_else(col, |(t, st)| stalled_card(k, ctx, t, st, now, is_current_thread(s, t))),
        QueueRow::Ask { thread_idx, .. } => v.threads.get(*thread_idx).map_or_else(col, |t| ask_card(s, k, ctx, t, now, is_current_thread(s, t), &mut fill)),
        QueueRow::Unrouted { idx } => {
            let ts = v.conv.iter().rev().find(|e| e.body.is_unrouted()).map_or(p.created, |e| e.ts);
            unrouted_card_for(k, ctx, &format!("unrouted:{idx}"), ts, now)
        }
        QueueRow::RemoteOp { op_idx, .. } => v.remote_ops.get(*op_idx).map_or_else(col, |op| remote_op_queue_card(k, ctx, op, now)),
        QueueRow::ScheduleAlert { job_idx, .. } => v.schedules.jobs.get(*job_idx).map_or_else(col, |j| schedule_alert_card(k, &p.slug, j)),
        QueueRow::ProjectQuery { pq_idx, .. } => v.project_queries.get(*pq_idx).map_or_else(col, |q| project_query_queue_card(k, ctx, q, now)),
        QueueRow::Safeguard { thread_idx, .. } => v.threads.get(*thread_idx).map_or_else(col, |t| safeguard_card(s, k, ctx, t, now, is_current_thread(s, t))),
        QueueRow::Review { thread_idx, .. } => v.threads.get(*thread_idx).map_or_else(col, |t| review_card(s, k, ctx, t, now, is_current_thread(s, t))),
        QueueRow::ReadyHead { unheld, held, total } => ready_head(k, *unheld, *held, *total),
        QueueRow::LandQueue => land_queue_card(s, k, p, v),
        QueueRow::ReadyCard { thread_idx, depth, .. } => v.threads.get(*thread_idx).map_or_else(col, |t| ready_land_card(s, k, ctx, t, now, is_current_thread(s, t), *depth, &mut fill)),
        QueueRow::PushBase { base_idx, .. } => v.base_ahead.get(*base_idx).map_or_else(col, |a| push_base_card(k, p, v, a, p.repos.len() > 1, &mut fill)),
        QueueRow::ReadyMore { .. } | QueueRow::ProgressHead { .. } | QueueRow::ProgressLine { .. }
        | QueueRow::DoneHead { .. } | QueueRow::DoneLine { .. } | QueueRow::DoneAll { .. } => build_queue_tail_row(s, k, ctx, row_spec, activity_cell),
    }
}

pub(super) fn needs_you(s: &UiState, k: &Kit) -> El {
    needs_you_inner(s, k, false)
}

struct QueueSections<'a> {
    all: Vec<&'a ThreadMeta>,
    shown: Vec<&'a ThreadMeta>,
    unrouted: usize,
    remote_ops: Vec<(usize, &'a loom_core::remote::RemoteOpRecord)>,
    schedule_alerts: Vec<(usize, &'a loom_core::schedule::ScheduledJob)>,
    project_queries: Vec<(usize, &'a loom_core::model::ProjectQueryRecord)>,
    safeguards: Vec<&'a ThreadMeta>,
    ready_safeguards: usize,
    ready: Vec<&'a ThreadMeta>,
    progress: Vec<&'a ThreadMeta>,
    done: Vec<&'a ThreadMeta>,
    idx_of: HashMap<&'a str, usize>,
    waiting: usize,
}

fn collect_queue_sections<'a>(s: &'a UiState, p: &'a Project, v: &'a ProjectView) -> QueueSections<'a> {
    let project_ap = s.effective(p).autopilot;
    let all: Vec<&ThreadMeta> = cards(project_ap, v);
    let shown: Vec<&ThreadMeta> = match &s.queue.hold {
        Some(held) => all.iter().copied().filter(|t| held.contains(&t.id)).collect(),
        None => all.clone(),
    };
    let unrouted = urgency::unrouted_messages(v);
    let remote_ops = urgency::pending_remote_ops(v);
    let schedule_alerts: Vec<(usize, &loom_core::schedule::ScheduledJob)> = v
        .schedules
        .jobs
        .iter()
        .enumerate()
        .filter(|(_, j)| j.paused && j.pause_reason.as_ref().is_some_and(loom_core::schedule::SchedulePauseReason::needs_attention))
        .collect();
    let project_queries = urgency::pending_project_queries(v);
    let safeguards = done_safeguard_threads(s, &p.slug, project_ap, v);
    let ready_safeguards = ready_safeguard_count(s, &p.slug, project_ap, v);
    let live_ready_ids = super::board::ready_ids(s);
    let shown_ready_ids: Vec<String> = match &s.queue.ready_hold {
        Some(held) => {
            let mut ids = held.clone();
            for id in &live_ready_ids {
                if s.queue.acted.contains(id) && !ids.contains(id) { ids.push(id.clone()); }
            }
            ids
        }
        None => live_ready_ids.clone(),
    };
    let idx_of: HashMap<&str, usize> = v.threads.iter().enumerate().map(|(i, t)| (t.id.as_str(), i)).collect();
    let ready: Vec<&ThreadMeta> = shown_ready_ids.iter().filter_map(|id| idx_of.get(id.as_str()).map(|&i| &v.threads[i])).collect();
    let waiting = all.len().saturating_sub(shown.len()) + live_ready_ids.iter().filter(|id| !shown_ready_ids.contains(id)).count();
    let live_progress = progress_threads(s, project_ap, v);
    let progress: Vec<&ThreadMeta> = match &s.queue.progress_hold {
        Some(held) => {
            let mut out: Vec<&ThreadMeta> = held.iter().filter_map(|id| {
                if shown_ready_ids.contains(id) || (s.queue.acted.contains(id) && !live_progress.iter().any(|t| &t.id == id)) { return None; }
                idx_of.get(id.as_str()).map(|&i| &v.threads[i])
            }).collect();
            for t in &live_progress {
                if s.queue.acted.contains(&t.id) && !out.iter().any(|x| x.id == t.id) { out.push(t); }
            }
            out
        }
        None => live_progress,
    };
    let mut done: Vec<&ThreadMeta> = v.threads.iter().filter(|t| {
        rank_for(v, t) == Rank::Done && !shown_ready_ids.contains(&t.id) && !is_ready_to_land(project_ap, v, t)
            && !safeguards.iter().any(|sg| sg.id == t.id)
            && !super::model_deck::autopilot_needs_human(project_ap, t) && !super::model_deck::autopilot_hub_active(project_ap, t)
    }).collect();
    done.sort_by_key(|t| Reverse(t.updated));
    QueueSections { all, shown, unrouted, remote_ops, schedule_alerts, project_queries, safeguards, ready_safeguards, ready, progress, done, idx_of, waiting }
}

fn build_queue_rows(s: &UiState, p: &Project, v: &ProjectView, sec: &QueueSections<'_>) -> (Vec<QueueRow>, Option<usize>) {
    let project_ap = s.effective(p).autopilot;
    let ready_visible_count = if s.board.all { sec.ready.len() } else { sec.ready.len().min(super::board::READY_SHOWN) };
    let ready_visible = &sec.ready[..ready_visible_count];
    let done_limit = if s.queue.done_all { sec.done.len() } else { DONE_SHOWN };
    let mut rows: Vec<QueueRow> = Vec::with_capacity(sec.shown.len() + sec.unrouted + sec.remote_ops.len() + sec.schedule_alerts.len() + sec.project_queries.len() + sec.safeguards.len() + ready_visible.len() + v.base_ahead.len() + sec.progress.len() + sec.done.len().min(done_limit) + 8);
    let mut fill_row: Option<usize> = None;
    let has_needs_you = !sec.all.is_empty() || sec.unrouted > 0 || !sec.remote_ops.is_empty() || !sec.schedule_alerts.is_empty() || !sec.project_queries.is_empty() || !sec.safeguards.is_empty() || sec.ready_safeguards > 0;
    if v.threads.is_empty() && !has_needs_you { rows.push(QueueRow::EmptyNoThreads); }
    for t in &sec.shown {
        let Some(&thread_idx) = sec.idx_of.get(t.id.as_str()) else { continue };
        let current = is_current_thread(s, t);
        if super::model_deck::autopilot_needs_human(project_ap, t) {
            if fill_row.is_none() && sec.ready.is_empty() && !current { fill_row = Some(rows.len()); }
            rows.push(QueueRow::Autopilot { thread_idx, tid: t.id.clone() });
        } else if needs_stall_card(v, &t.id) {
            if current && rank(t) != Rank::Asks && rank(t) != Rank::Review { continue; }
            rows.push(QueueRow::Stalled { thread_idx, tid: t.id.clone() });
        } else if rank(t) == Rank::Asks {
            let ctx = CardCtx { project: p, view: v, all_mode: false };
            if fill_row.is_none() && ask_wants_fill(s, ctx, t) { fill_row = Some(rows.len()); }
            rows.push(QueueRow::Ask { thread_idx, tid: t.id.clone() });
        } else {
            rows.push(QueueRow::Review { thread_idx, tid: t.id.clone() });
        }
    }
    for idx in 0..sec.unrouted { rows.push(QueueRow::Unrouted { idx }); }
    for &(op_idx, op) in &sec.remote_ops { rows.push(QueueRow::RemoteOp { op_idx, op_id: op.id.clone() }); }
    for &(job_idx, job) in &sec.schedule_alerts { rows.push(QueueRow::ScheduleAlert { job_idx, job_id: job.id.clone() }); }
    for &(pq_idx, q) in &sec.project_queries { rows.push(QueueRow::ProjectQuery { pq_idx, pq_id: q.id.clone() }); }
    for t in &sec.safeguards { if let Some(&thread_idx) = sec.idx_of.get(t.id.as_str()) { rows.push(QueueRow::Safeguard { thread_idx, tid: t.id.clone() }); } }
    if !sec.ready.is_empty() {
        let held = sec.ready.iter().filter(|t| super::board::slot(s, t) == Slot::Held).count();
        rows.push(QueueRow::ReadyHead { unheld: sec.ready.len().saturating_sub(held), held, total: sec.ready.len() });
        if v.land_queue.is_visible() { rows.push(QueueRow::LandQueue); }
        for t in ready_visible {
            let Some(&thread_idx) = sec.idx_of.get(t.id.as_str()) else { continue };
            if fill_row.is_none() && ready_wants_fill(s, p, t, is_current_thread(s, t)) { fill_row = Some(rows.len()); }
            rows.push(QueueRow::ReadyCard { thread_idx, tid: t.id.clone(), depth: readiness::depth(t, ready_visible) });
        }
        if ready_visible_count < sec.ready.len() { rows.push(QueueRow::ReadyMore { more: sec.ready.len() - ready_visible_count }); }
    }
    for (base_idx, a) in v.base_ahead.iter().enumerate() {
        let err = v.push_base_error.as_ref().filter(|(rn, _)| rn == &a.repo);
        if fill_row.is_none() && err.is_none() && a.behind == 0 && v.push_base != crate::state::PushBaseState::InFlight { fill_row = Some(rows.len()); }
        rows.push(QueueRow::PushBase { base_idx, repo: a.repo.clone() });
    }
    if !sec.progress.is_empty() {
        rows.push(QueueRow::ProgressHead { count: sec.progress.len() });
        rows.extend(sec.progress.iter().filter_map(|t| sec.idx_of.get(t.id.as_str()).map(|&thread_idx| QueueRow::ProgressLine { thread_idx, tid: t.id.clone(), kind: if is_peer_waiting(v, t) { ProgressKind::PeerWaiting } else { ProgressKind::Working } })));
    }
    if !sec.done.is_empty() {
        rows.push(QueueRow::DoneHead { count: sec.done.len(), expanded: s.queue.done_all && sec.done.len() > DONE_SHOWN });
        rows.extend(sec.done.iter().take(done_limit).filter_map(|t| sec.idx_of.get(t.id.as_str()).map(|&thread_idx| {
            let mode = if sec.progress.iter().any(|p| p.id == t.id) { DoneKeyMode::HeldOverlap } else { DoneKeyMode::Direct };
            QueueRow::DoneLine { thread_idx, tid: t.id.clone(), mode }
        })));
        if sec.done.len() > DONE_SHOWN { rows.push(QueueRow::DoneAll { total: sec.done.len(), state: if s.queue.done_all { DoneAllState::Expanded } else { DoneAllState::Collapsed } }); }
    }
    (rows, fill_row)
}

fn scope_control(s: &UiState, k: &Kit, all_urgent: usize) -> Option<El> {
    if s.projects.len() < 2 { return None; }
    let active = usize::from(effective_scope(s) == QueueScope::All);
    let seg_k = theme::segmented_kit(k);
    let mut seg = SegmentedControl::new(&["This project", "All"], Some(active)).label("Needs you scope").fit().scrolls(false).on_pick(|s: &mut UiState, i, tx| {
        tx.instant();
        let next = if i == 1 { QueueScope::All } else { QueueScope::ThisProject };
        if s.queue.scope != next { s.queue.scope = next; s.queue.clear_holds(); }
    });
    if all_urgent > 0 {
        let warn_ink = theme::state_color(k, DisplayState::WaitingOnYou);
        let badge = row().key("needs-scope-urgent-badge").h(16.0).px(5.0).radius(8.0).fill(warn_ink.alpha(0.16)).center().a11y_hidden()
            .child(text(words::number(all_urgent)).font(theme::mono(k.ty.text_xsmall)).color(warn_ink).nowrap());
        seg = seg.trailing(1, badge).description(1, format!("{} urgent across projects", words::number(all_urgent)));
    }
    Some(seg.build(&seg_k).key("needs-scope"))
}

fn scope_header(s: &UiState, k: &Kit, all_urgent: usize, is_floating: bool) -> Option<El> {
    let ctrl = scope_control(s, k, all_urgent)?;
    let mut r = row().key("needs-scope-head").w_full().h(RAIL_HEAD_HEIGHT).px(12.0).gap(8.0).center_y().child(ctrl).child(spacer());
    if is_floating {
        r = r.child(theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Close").row().help("Close Needs you").on_press(|s: &mut UiState| s.queue.overlay = false).build().key("needs-float-close"));
    }
    Some(r)
}

fn all_clear_summary(ready: usize, working: usize, done: usize) -> String {
    let mut parts = Vec::new();
    if ready > 0 { parts.push(format!("{} ready", words::number(ready))); }
    if working > 0 { parts.push(format!("{} working", words::number(working))); }
    if !parts.is_empty() {
        parts.join(" · ")
    } else if done > 0 {
        format!("{} done", words::number(done))
    } else {
        "All quiet".to_owned()
    }
}

fn needs_you_head(k: &Kit, needs_n: usize, waiting: usize, show_close: bool, all_clear: Option<String>) -> El {
    let mut head = row().key("needs-head").w_full().h(RAIL_HEAD_HEIGHT).px(16.0).pt(8.0).pb(4.0).gap(8.0).center_y();
    let clear_summary = (needs_n == 0).then_some(all_clear).flatten();
    if clear_summary.is_some() {
        head = head.child(
            row().key("needs-all-clear").gap(6.0).center_y()
                .child(rune::icon(&theme::CHECK, 12.0).color(k.c.text_muted).a11y_hidden())
                .child(text("All clear").font(k.ty.text_xsmall_medium).color(k.c.text_muted).nowrap()),
        );
    } else {
        let head_ink = if needs_n == 0 { k.c.text_muted } else { theme::state_color(k, DisplayState::WaitingOnYou) };
        head = head.child(text("Needs you").font(k.ty.text_xsmall_medium).color(head_ink).nowrap());
    }
    head = head.child(spacer());
    if waiting > 0 {
        head = head.child(Button::new(format!("{} new", words::number(waiting))).variant(ButtonVariant::Ghost).control_size(ControlSize::Regular)
            .help("Show the new items. They wait while the pointer is in the queue, so nothing moves under it.")
            .on_press(|s: &mut UiState| s.queue.clear_holds()).build(k).press_scale(theme::motion::PRESS_SCALE).key("needs-new"));
    }
    if let Some(summary) = clear_summary {
        head = head.child(theme::tech(k, summary).key("needs-summary").nowrap());
    } else if needs_n > 0 {
        head = head.child(theme::tech(k, words::number(needs_n)).key("needs-count").nowrap());
    }
    if show_close {
        head = head.child(theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Close").row().help("Close Needs you").on_press(|s: &mut UiState| s.queue.overlay = false).build().key("needs-float-close"));
    }
    head
}

fn all_projects_pulse(s: &UiState, k: &Kit, triage: &CrossProjectTriage, active_n: usize) -> El {
    const MAX_DOTS: usize = 6;
    let project_count = s.projects.len();
    let (urgent_n, ready_n) = (triage.urgent_count(), triage.ready.len());
    let mut parts = Vec::new();
    if urgent_n > 0 { parts.push(format!("{} urgent", words::number(urgent_n))); }
    if active_n > 0 { parts.push(format!("{} active", words::number(active_n))); }
    if ready_n > 0 { parts.push(format!("{} ready", words::number(ready_n))); }
    let summary = if parts.is_empty() { "All quiet".to_owned() } else { parts.join(" · ") };
    let mut dots = row().key("needs-all-pulse-dots").gap(4.0).center_y().a11y_hidden();
    for p in s.projects.iter().take(MAX_DOTS) {
        let tc = crate::icons::tint_colors(loom_core::icons::resolve(&p.icon).color.id, k.dark);
        dots = dots.child(rune::el().key(format!("needs-all-pulse-dot:{}", p.slug)).size(7.0, 7.0).radius(3.5).fill(tc.swatch));
    }
    if project_count > MAX_DOTS { dots = dots.child(theme::tech(k, format!("+{}", words::number(project_count - MAX_DOTS)))); }
    let head = row().w_full().gap(8.0).center_y()
        .child(rune::icon(&theme::HUB, 12.0).color(k.c.text_muted).a11y_hidden())
        .child(text(words::plural(project_count, "project")).font(k.ty.ui_medium).color(k.c.text_base))
        .child(spacer()).child(dots);
    let sub_el = trunc::end(text(summary.clone()).key("needs-all-pulse:sub").font(k.ty.text_xsmall).color(k.c.text_muted), summary.clone()).pl(20.0);
    theme::lifted_card(k).key("needs-all-pulse").px(theme::CARD_PAD).py(8.0).gap(2.0)
        .role("region").label(format!("{}, {summary}", words::plural(project_count, "project"))).child(head).child(sub_el)
}

/// Projects with an unfolded `catch_up` Away Summary entry containing at least one update item.
fn away_catch_up_signature(s: &UiState) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    for p in &s.projects {
        let Some(v) = s.views.get(&p.slug) else { continue };
        let Some((idx, entry)) = v
            .conv
            .iter()
            .enumerate()
            .rev()
            .find(|(_, e)| matches!(&e.body, ConvBody::Coordinator { event, .. } if event == "catch_up"))
        else {
            continue;
        };
        if s.is_away_folded(&p.slug, entry.n) {
            continue;
        }
        let (items, _) = super::conversation::away_summary_data(s, v, idx);
        if !items.is_empty() {
            out.push((p.slug.clone(), entry.n));
        }
    }
    out
}

fn away_catch_up_strip(k: &Kit, sig: Vec<(String, u64)>) -> El {
    let count = sig.len();
    let meta = format!("· {}", words::plural(count, "project"));
    let dismiss = Button::new("Dismiss")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .help("Dismiss this cross-project notice. Each project keeps its own Away Summary card.")
        .on_press(move |s: &mut UiState| s.queue.away_strip_dismissed = Some(sig.clone()))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .label("Dismiss while you were away strip")
        .key("needs-all-away-dismiss");
    let strip = theme::lifted_card(k)
        .key("needs-all-away")
        .px(12.0)
        .py(7.0)
        .role("region")
        .label(format!("While you were away, {}", words::plural(count, "project")))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(rune::icon(&theme::CLOCK, 14.0).color(theme::state_color(k, DisplayState::WaitingOnYou)).a11y_hidden())
                .child(text("While you were away").font(k.ty.text_xsmall_medium).color(k.c.text_base).nowrap())
                .child(theme::tech(k, meta).key("needs-all-away-count").nowrap())
                .child(spacer())
                .child(dismiss),
        );
    col().key("needs-all-away-row").w_full().px(12.0).pb(4.0).child(strip)
}

#[derive(Clone, Hash)]
struct AllProgressItem { slug: String, tid: String, kind: ProgressKind }

#[derive(Clone, Hash)]
struct AllDoneItem { slug: String, tid: String }

fn collect_all_progress(s: &UiState) -> Vec<AllProgressItem> {
    let mut items: Vec<(i64, AllProgressItem)> = s.projects.iter().filter_map(|p| Some((p, s.views.get(&p.slug)?)))
        .flat_map(|(p, v)| progress_threads_in(s, p, v).into_iter().map(move |t| (t.updated, AllProgressItem { slug: p.slug.clone(), tid: t.id.clone(), kind: if is_peer_waiting(v, t) { ProgressKind::PeerWaiting } else { ProgressKind::Working } })))
        .collect();
    items.sort_by_key(|(updated, _)| Reverse(*updated));
    items.into_iter().map(|(_, item)| item).collect()
}

fn collect_all_done(s: &UiState, triage: &CrossProjectTriage) -> Vec<AllDoneItem> {
    let mut items: Vec<(i64, AllDoneItem)> = s.projects.iter().filter_map(|p| Some((p, s.views.get(&p.slug)?)))
        .flat_map(|(p, v)| {
            let ap = s.effective(p).autopilot;
            v.threads.iter().filter(move |t| {
                let key = format!("{}:{}", p.slug, t.id);
                rank_for(v, t) == Rank::Done && !is_ready_to_land(ap, v, t)
                    && !super::model_deck::autopilot_needs_human(ap, t) && !super::model_deck::autopilot_hub_active(ap, t)
                    && !triage.urgent.iter().any(|u| u.key == key) && !triage.ready.iter().any(|r| r.key == key)
            }).map(move |t| (t.updated, AllDoneItem { slug: p.slug.clone(), tid: t.id.clone() }))
        })
        .collect();
    items.sort_by_key(|(updated, _)| Reverse(*updated));
    items.into_iter().take(DONE_SHOWN).map(|(_, item)| item).collect()
}

#[derive(Hash)]
enum AllRow {
    Urgent { item_idx: usize, key: String },
    ReadyHead { unheld: usize, held: usize, total: usize },
    Ready { item_idx: usize, key: String },
    ProgressHead { count: usize },
    ProgressLine { slug: String, tid: String, kind: ProgressKind },
    DoneHead { count: usize },
    DoneLine { slug: String, tid: String },
}

impl AllRow {
    fn key(&self) -> Cow<'static, str> {
        match self {
            AllRow::Urgent { key, .. } => Cow::Owned(format!("needs-all-urgent:{key}")),
            AllRow::ReadyHead { .. } => Cow::Borrowed("needs-ready-group"),
            AllRow::Ready { key, .. } => Cow::Owned(format!("needs-all-ready:{key}")),
            AllRow::ProgressHead { .. } => Cow::Borrowed("needs-progress"),
            AllRow::ProgressLine { slug, tid, .. } => Cow::Owned(format!("needs-line:{slug}:{tid}")),
            AllRow::DoneHead { .. } => Cow::Borrowed("needs-done"),
            AllRow::DoneLine { slug, tid } => Cow::Owned(format!("needs-line:{slug}:{tid}")),
        }
    }
}

fn filter_all_urgent<'a>(s: &UiState, triage: &'a CrossProjectTriage) -> Vec<&'a UrgentItem> {
    match &s.queue.all_hold {
        Some(held) => triage.urgent.iter().filter(|u| held.contains(&u.key)).collect(),
        None => triage.urgent.iter().collect(),
    }
}

fn filter_all_ready<'a>(s: &UiState, triage: &'a CrossProjectTriage) -> Vec<&'a ReadyItem> {
    match &s.queue.all_ready_hold {
        Some(held) => {
            let mut out: Vec<&ReadyItem> = held
                .iter()
                .filter_map(|k| triage.ready.iter().find(|r| &r.key == k))
                .collect();
            for r in &triage.ready {
                if s.queue.all_acted.contains(&r.key) && !out.iter().any(|x| x.key == r.key) {
                    out.push(r);
                }
            }
            out
        }
        None => triage.ready.iter().collect(),
    }
}

fn build_all_rows(s: &UiState, triage: &CrossProjectTriage, shown_urgent: &[&UrgentItem], shown_ready: &[&ReadyItem], progress: &[AllProgressItem], done: &[AllDoneItem]) -> (Vec<AllRow>, Option<usize>) {
    let mut rows = Vec::with_capacity(shown_urgent.len() + shown_ready.len() + progress.len() + done.len() + 6);
    let mut fill_row: Option<usize> = None;
    for u in shown_urgent {
        let Some(item_idx) = triage.urgent.iter().position(|x| x.key == u.key) else { continue };
        if fill_row.is_none()
            && let (Some(p), Some(v), Some(tid)) = (s.projects.iter().find(|p| p.slug == u.slug), s.views.get(&u.slug), u.tid.as_deref())
            && let Some(t) = v.threads.iter().find(|t| t.id == tid)
        {
            let ctx = CardCtx { project: p, view: v, all_mode: true };
            let wants = match u.kind {
                UrgentKind::AutopilotEscalated => shown_ready.is_empty() && !is_current_thread_in(s, &p.slug, t),
                UrgentKind::Permission | UrgentKind::Waiting | UrgentKind::ManualPark | UrgentKind::Failed => ask_wants_fill(s, ctx, t),
                UrgentKind::Stalled | UrgentKind::UnroutedMessage | UrgentKind::PendingRemoteOp | UrgentKind::PendingProjectQuery | UrgentKind::NeedsYouSafeguard => false,
            };
            if wants { fill_row = Some(rows.len()); }
        }
        rows.push(AllRow::Urgent { item_idx, key: u.key.clone() });
    }
    if !shown_ready.is_empty() {
        let held = shown_ready.iter().filter(|r| r.landable && s.views.get(&r.slug).and_then(|v| v.threads.iter().find(|t| t.id == r.tid)).is_some_and(|t| super::board::slot_in(s, &r.slug, t) == Slot::Held)).count();
        rows.push(AllRow::ReadyHead { unheld: shown_ready.len().saturating_sub(held), held, total: shown_ready.len() });
        for r in shown_ready {
            let Some(item_idx) = triage.ready.iter().position(|x| x.key == r.key) else { continue };
            if fill_row.is_none() && r.landable && let (Some(p), Some(v)) = (s.projects.iter().find(|p| p.slug == r.slug), s.views.get(&r.slug))
                && let Some(t) = v.threads.iter().find(|t| t.id == r.tid) && ready_wants_fill(s, p, t, is_current_thread_in(s, &p.slug, t)) { fill_row = Some(rows.len()); }
            rows.push(AllRow::Ready { item_idx, key: r.key.clone() });
        }
    }
    if !progress.is_empty() {
        rows.push(AllRow::ProgressHead { count: progress.len() });
        rows.extend(progress.iter().map(|i| AllRow::ProgressLine { slug: i.slug.clone(), tid: i.tid.clone(), kind: i.kind }));
    }
    if !done.is_empty() {
        rows.push(AllRow::DoneHead { count: done.len() });
        rows.extend(done.iter().map(|i| AllRow::DoneLine { slug: i.slug.clone(), tid: i.tid.clone() }));
    }
    (rows, fill_row)
}

fn register_queue_focus(s: &UiState, v: &ProjectView, sec: &QueueSections<'_>) {
    let ready_visible_count = if s.board.all { sec.ready.len() } else { sec.ready.len().min(super::board::READY_SHOWN) };
    let done_limit = if s.queue.done_all { sec.done.len() } else { DONE_SHOWN };
    focus_recovery::with_group(s, "queue", "needs-coordinator", |items| {
        for t in &sec.shown {
            if let Some(st) = v.stalls.get(&t.id).filter(|st| st.needs_you()) {
                if is_current_thread(s, t) && rank(t) != Rank::Asks && rank(t) != Rank::Review { continue; }
                items.push(RecoveryItem::QueueCard { tid: t.id.clone(), stall: st.nudge().is_some(), perm_req: None });
            } else {
                let perm_req = v.transcripts.get(&t.id).and_then(|ts| ts.iter().rev().filter_map(TranscriptItem::permission).find(|p| p.status == ReqStatus::Open)).map(|p| p.id.clone());
                items.push(RecoveryItem::QueueCard { tid: t.id.clone(), stall: false, perm_req });
            }
        }
        for idx in 0..sec.unrouted { items.push(RecoveryItem::QueueCard { tid: format!("unrouted:{idx}"), stall: false, perm_req: None }); }
        for (_, op) in &sec.remote_ops { items.push(RecoveryItem::QueueCard { tid: format!("remote:{}", op.id), stall: false, perm_req: None }); }
        for t in &sec.safeguards { items.push(RecoveryItem::QueueCard { tid: t.id.clone(), stall: false, perm_req: None }); }
        for t in &sec.ready[..ready_visible_count] { items.push(RecoveryItem::QueueCard { tid: t.id.clone(), stall: false, perm_req: None }); }
        for t in &sec.progress { items.push(RecoveryItem::QueueLine(t.id.clone())); }
        for t in sec.done.iter().take(done_limit) { items.push(RecoveryItem::QueueLine(t.id.clone())); }
    });
}

fn register_all_focus(
    s: &UiState,
    shown_urgent: &[&UrgentItem],
    shown_ready: &[&ReadyItem],
    progress: &[AllProgressItem],
    done: &[AllDoneItem],
) {
    focus_recovery::with_group(s, "queue", "needs-scope", |items| {
        for u in shown_urgent {
            match &u.tid {
                Some(tid) => {
                    let v = s.views.get(&u.slug);
                    let stall = u.kind == UrgentKind::Stalled
                        && v.and_then(|v| v.stalls.get(tid)).and_then(|st| st.nudge()).is_some();
                    let perm_req = v
                        .and_then(|v| v.transcripts.get(tid))
                        .and_then(|ts| ts.iter().rev().filter_map(TranscriptItem::permission).find(|p| p.status == ReqStatus::Open))
                        .map(|p| format!("{}:{}", u.slug, p.id));
                    items.push(RecoveryItem::QueueCard { tid: u.key.clone(), stall, perm_req });
                }
                None => items.push(RecoveryItem::QueueCard { tid: u.key.clone(), stall: false, perm_req: None }),
            }
        }
        for r in shown_ready {
            items.push(RecoveryItem::QueueCard { tid: r.key.clone(), stall: false, perm_req: None });
        }
        for item in progress {
            items.push(RecoveryItem::QueueLine(format!("{}:{}", item.slug, item.tid)));
        }
        for item in done {
            items.push(RecoveryItem::QueueLine(format!("{}:{}", item.slug, item.tid)));
        }
    });
}

fn build_all_urgent_row(s: &UiState, k: &Kit, u: &UrgentItem, now: i64, fill: &mut bool) -> El {
    let (Some(p), Some(v)) = (s.projects.iter().find(|p| p.slug == u.slug), s.views.get(&u.slug)) else { return col() };
    let ctx = CardCtx { project: p, view: v, all_mode: true };
    let Some(tid) = u.tid.as_deref() else {
        let card = match u.kind {
            UrgentKind::PendingRemoteOp => v.remote_ops.iter().find(|op| format!("{}:remote:{}", p.slug, op.id) == u.key)
                .map_or_else(|| unrouted_card(k, ctx, u, now), |op| remote_op_queue_card(k, ctx, op, now)),
            UrgentKind::PendingProjectQuery => v.project_queries.iter().find(|q| format!("{}:pq:{}", p.slug, q.id) == u.key)
                .map_or_else(|| unrouted_card(k, ctx, u, now), |q| project_query_queue_card(k, ctx, q, now)),
            UrgentKind::UnroutedMessage => unrouted_card(k, ctx, u, now),
            UrgentKind::Permission | UrgentKind::Waiting | UrgentKind::ManualPark | UrgentKind::AutopilotEscalated | UrgentKind::Failed | UrgentKind::Stalled | UrgentKind::NeedsYouSafeguard => col(),
        };
        return col().key(format!("needs-all-urgent:{}", u.key)).w_full().child(card);
    };
    let Some(t) = v.threads.iter().find(|t| t.id == tid) else { return col() };
    let current = is_current_thread_in(s, &p.slug, t);
    let card = match u.kind {
        UrgentKind::AutopilotEscalated => autopilot_card(k, ctx, t, clamp_max_loops(s.effective(p).autopilot_max_loops), now, current, Some(fill)),
        UrgentKind::Stalled => v.stalls.get(tid).map_or_else(|| ask_card(s, k, ctx, t, now, current, fill), |st| stalled_card(k, ctx, t, st, now, current)),
        UrgentKind::NeedsYouSafeguard => safeguard_card(s, k, ctx, t, now, current),
        UrgentKind::Permission | UrgentKind::Waiting | UrgentKind::ManualPark | UrgentKind::Failed => ask_card(s, k, ctx, t, now, current, fill),
        UrgentKind::UnroutedMessage | UrgentKind::PendingRemoteOp | UrgentKind::PendingProjectQuery => unrouted_card(k, ctx, u, now),
    };
    col().key(format!("needs-all-urgent:{}", u.key)).w_full().child(card)
}

fn build_all_row(s: &UiState, k: &Kit, triage: &CrossProjectTriage, row_spec: &AllRow, allow_fill: bool, activity_cell: &std::cell::OnceCell<crate::strip::Model>) -> El {
    let (now, mut fill) = (s.now(), allow_fill);
    match row_spec {
        AllRow::Urgent { item_idx, .. } => triage.urgent.get(*item_idx).map_or_else(col, |u| build_all_urgent_row(s, k, u, now, &mut fill)),
        AllRow::ReadyHead { unheld, held, total } => ready_head(k, *unheld, *held, *total),
        AllRow::Ready { item_idx, .. } => {
            let Some(r) = triage.ready.get(*item_idx) else { return col() };
            let (Some(p), Some(v)) = (s.projects.iter().find(|p| p.slug == r.slug), s.views.get(&r.slug)) else { return col() };
            let Some(t) = v.threads.iter().find(|t| t.id == r.tid) else { return col() };
            let ctx = CardCtx { project: p, view: v, all_mode: true };
            let current = is_current_thread_in(s, &p.slug, t);
            let card = if r.landable {
                ready_land_card(s, k, ctx, t, now, current, 0, &mut fill)
            } else {
                review_card(s, k, ctx, t, now, current)
            };
            col().key(format!("needs-all-ready:{}", r.key)).w_full().child(card)
        }
        AllRow::ProgressHead { count } => section_head(k, "progress", "In progress", *count, theme::state_color(k, DisplayState::Working)),
        AllRow::ProgressLine { slug, tid, kind } => {
            let (Some(p), Some(v)) = (s.projects.iter().find(|p| p.slug == *slug), s.views.get(slug)) else { return col() };
            let Some(t) = v.threads.iter().find(|t| t.id == *tid) else { return col() };
            let ctx = CardCtx { project: p, view: v, all_mode: true };
            build_progress_line_in(s, k, ctx, t, *kind, activity_cell.get_or_init(|| crate::strip::model(s)))
        }
        AllRow::DoneHead { count } => section_head(k, "done", "Recent done", *count, theme::state_color(k, DisplayState::Done)),
        AllRow::DoneLine { slug, tid } => {
            let (Some(p), Some(v)) = (s.projects.iter().find(|p| p.slug == *slug), s.views.get(slug)) else { return col() };
            let Some(t) = v.threads.iter().find(|t| t.id == *tid) else { return col() };
            let ctx = CardCtx { project: p, view: v, all_mode: true };
            let sub = super::plan::outcome(v, t).unwrap_or_default();
            line(k, ctx, t, (sub, None), now, is_current_thread_in(s, slug, t), (None, false))
        }
    }
}

fn on_all_hover_change(s: &mut UiState, inside: bool, _: &mut Tx) {
    if inside {
        let t = urgency::select(s);
        if s.queue.all_hold.is_none() {
            s.queue.all_hold = Some(t.urgent.iter().map(|u| u.key.clone()).collect());
        }
        if s.queue.all_ready_hold.is_none() {
            s.queue.all_ready_hold = Some(t.ready.iter().map(|r| r.key.clone()).collect());
        }
    } else {
        s.queue.clear_holds();
    }
}

fn on_this_hover_change(s: &mut UiState, inside: bool, _: &mut Tx) {
    if inside {
        if s.queue.hold.is_none() { s.queue.hold = Some(card_ids(s)); }
        if s.queue.ready_hold.is_none() { s.queue.ready_hold = Some(super::board::ready_ids(s)); }
        if s.queue.progress_hold.is_none() { s.queue.progress_hold = Some(progress_ids(s)); }
    } else {
        s.queue.clear_holds();
    }
}

fn needs_you_all_inner(s: &UiState, k: &Kit, is_floating: bool, triage: CrossProjectTriage) -> El {
    let shown_urgent = filter_all_urgent(s, &triage);
    let shown_ready = filter_all_ready(s, &triage);
    let progress = collect_all_progress(s);
    let done = collect_all_done(s, &triage);
    let waiting = triage.urgent.len().saturating_sub(shown_urgent.len())
        + triage.ready.iter().filter(|r| !shown_ready.iter().any(|x| x.key == r.key)).count();
    let scope_head = scope_header(s, k, triage.urgent_count(), is_floating);
    let anchor = col().key("needs-anchor").w_full().px(12.0).pt(4.0).child(all_projects_pulse(s, k, &triage, progress.len()));
    let all_clear = Some(all_clear_summary(triage.ready.len(), progress.len(), done.len()));
    let head = needs_you_head(k, triage.urgent_count(), waiting, false, all_clear);
    let away_sig = away_catch_up_signature(s);
    let away_el = (away_sig.len() >= 2 && s.queue.away_strip_dismissed.as_ref() != Some(&away_sig)).then(|| away_catch_up_strip(k, away_sig));
    let (rows, fill_row) = build_all_rows(s, &triage, &shown_urgent, &shown_ready, &progress, &done);
    register_all_focus(s, &shown_urgent, &shown_ready, &progress, &done);
    let (row_count, rows_rc, triage_rc) = (rows.len(), Rc::new(rows), Rc::new(triage));
    let (rows_k, rows_b, dark) = (Rc::clone(&rows_rc), Rc::clone(&rows_rc), k.dark);
    let kit_cell: std::cell::OnceCell<Kit> = std::cell::OnceCell::new();
    let activity_cell: std::cell::OnceCell<crate::strip::Model> = std::cell::OnceCell::new();
    let list = col()
        .key("needs-list").w_full().px(12.0).pt(6.0).pb(16.0).gap(8.0).growth(rune::GrowthSpec::default())
        .virtual_rows(
            row_count,
            QUEUE_ROW_ESTIMATE,
            move |_s: &UiState, i: usize| rows_k[i].key(),
            move |s: &UiState, i: usize| build_all_row(s, kit_cell.get_or_init(|| theme::kit(dark)), &triage_rc, &rows_b[i], fill_row == Some(i), &activity_cell),
        )
        .virtual_rows_version(("__all__", &*rows_rc));
    let foot = s.project().zip(s.view()).map(|(p, v)| queue_footer(s, k, &p.slug, v));
    let scroll_list = k.scroll_bar(col().key("needs-scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).child(list));
    let body = col().key("needs-body").w_full().grow(1.0).min_h(0.0).children(scope_head).child(anchor).child(head).children(away_el).child(scroll_list);
    col().key("needs-you").w_full().h_full().min_h(0.0).on_hover_change(on_all_hover_change).on_key(rail_key).child(body).children(foot)
}

fn queue_footer(s: &UiState, k: &Kit, slug: &str, v: &ProjectView) -> El {
    let n_ctx = super::context::total_count(s, slug, v);
    let sheet = |label: String, key: &'static str, tab: OverviewTab| {
        Button::new(label).variant(ButtonVariant::Outline).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| s.open_overview(tab)).build(k).press_scale(theme::motion::PRESS_SCALE).w(0.0).grow(1.0).key(key)
    };
    col().key("needs-foot").w_full().child(
        row().w_full().px(12.0).pt(6.0).pb(12.0).gap(8.0).center_y()
            .child(sheet(super::plan::footer_label(v), "needs-sheet-plan", OverviewTab::Plan))
            .child(sheet(if n_ctx > 0 { format!("Files {}", words::number(n_ctx)) } else { "Files".to_owned() }, "needs-sheet-context", OverviewTab::Context)),
    )
}

fn needs_you_inner(s: &UiState, k: &Kit, is_floating: bool) -> El {
    let triage = (s.projects.len() >= 2).then(|| urgency::select(s));
    if effective_scope(s) == QueueScope::All && let Some(t) = triage {
        return needs_you_all_inner(s, k, is_floating, t);
    }
    let (Some(p), Some(v)) = (s.project(), s.view()) else { return col() };
    let slug = p.slug.clone();
    let sec = collect_queue_sections(s, p, v);
    let scope_head = triage.as_ref().and_then(|t| scope_header(s, k, t.urgent_count(), is_floating));
    let has_scope = scope_head.is_some();
    let all_clear = (!v.threads.is_empty()).then(|| all_clear_summary(sec.ready.len(), sec.progress.len(), sec.done.len()));
    let needs_n = sec.all.len() + sec.unrouted + sec.remote_ops.len() + sec.schedule_alerts.len() + sec.project_queries.len() + sec.safeguards.len() + sec.ready_safeguards;
    let head = needs_you_head(k, needs_n, sec.waiting, is_floating && !has_scope, all_clear);
    let (rows, fill_row) = build_queue_rows(s, p, v, &sec);
    register_queue_focus(s, v, &sec);
    let (row_count, rows_rc, dark) = (rows.len(), Rc::new(rows), k.dark);
    let (rows_k, rows_b) = (Rc::clone(&rows_rc), Rc::clone(&rows_rc));
    let kit_cell: std::cell::OnceCell<Kit> = std::cell::OnceCell::new();
    let activity_cell: std::cell::OnceCell<crate::strip::Model> = std::cell::OnceCell::new();
    let list = col()
        .key("needs-list").w_full().px(12.0).pt(6.0).pb(16.0).gap(8.0).growth(rune::GrowthSpec::default())
        .virtual_rows(
            row_count,
            QUEUE_ROW_ESTIMATE,
            move |_s: &UiState, i: usize| rows_k[i].key(),
            move |s: &UiState, i: usize| build_queue_row(s, kit_cell.get_or_init(|| theme::kit(dark)), &rows_b[i], fill_row == Some(i), &activity_cell),
        )
        .virtual_rows_version((&slug, &*rows_rc));
    let foot = queue_footer(s, k, &slug, v);
    let anchor = col().key("needs-anchor").w_full().px(12.0).pt(if has_scope || is_floating { 4.0 } else { 12.0 }).child(coordinator_line(s, k, p));
    let scroll_list = k.scroll_bar(col().key("needs-scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).child(list));
    let body = if is_floating && !has_scope {
        col().key("needs-body").w_full().grow(1.0).min_h(0.0).child(head).child(anchor).child(scroll_list)
    } else {
        col().key("needs-body").w_full().grow(1.0).min_h(0.0).children(scope_head).child(anchor).child(head).child(scroll_list)
    };
    col().key("needs-you").w_full().h_full().min_h(0.0).on_hover_change(on_this_hover_change).on_key(rail_key).child(body).child(foot)
}

/// Map a focus target inside the right rail (`needs-open:<tid>`, `needs-stall:<tid>:nudge`,
/// `needs-line:<tid>`, or `needs-coordinator`) to the virtual row key `scroll_into_view` needs to
/// mount and scroll to it even when off-screen.
fn queue_row_key_for_focus(s: &UiState, focus_key: &str) -> String {
    if effective_scope(s) == QueueScope::All {
        if focus_key == "needs-scope" {
            return "needs-scope-head".to_owned();
        }
        if let Some(id_key) = focus_key.strip_prefix("needs-stall:").and_then(|r| r.strip_suffix(":nudge")) {
            return format!("needs-all-urgent:{id_key}");
        }
        if let Some(id_key) = focus_key.strip_prefix("needs-open:") {
            let triage = urgency::select(s);
            if triage.urgent.iter().any(|u| u.key == id_key) {
                return format!("needs-all-urgent:{id_key}");
            }
            if triage.ready.iter().any(|r| r.key == id_key) {
                return format!("needs-all-ready:{id_key}");
            }
        }
        return focus_key.to_owned();
    }
    if let Some(tid) = focus_key.strip_prefix("needs-stall:").and_then(|r| r.strip_suffix(":nudge")) {
        return format!("needs-stall:{tid}");
    }
    let Some(tid) = focus_key.strip_prefix("needs-open:") else { return focus_key.to_owned(); };
    if let Some(op_id) = tid.strip_prefix("remote:") { return format!("needs-remote:{op_id}"); }
    if let Some(idx) = tid.strip_prefix("unrouted:") { return format!("needs-unrouted:{idx}"); }
    let (Some(p), Some(v)) = (s.project(), s.view()) else { return focus_key.to_owned() };
    let Some(t) = v.threads.iter().find(|t| t.id == tid) else { return focus_key.to_owned() };
    let project_ap = s.effective(p).autopilot;
    if super::model_deck::autopilot_needs_human(project_ap, t) {
        return format!("needs-autopilot:{tid}");
    }
    if needs_stall_card(v, tid) {
        return format!("needs-stall:{tid}");
    }
    if is_ready_to_land(project_ap, v, t) {
        let ready_ids = super::board::ready_ids(s);
        let ready: Vec<&ThreadMeta> = ready_ids.iter().filter_map(|id| v.threads.iter().find(|x| &x.id == id)).collect();
        let vis = if s.board.all { ready.len() } else { ready.len().min(super::board::READY_SHOWN) };
        return if readiness::depth(t, &ready[..vis]) > 0 { format!("needs-ready-indent:{tid}") } else { format!("needs-ready:{tid}") };
    }
    if rank_for(v, t) == Rank::Done && urgency::needs_you_safeguards_live(s, &p.slug, t) > 0 {
        return format!("needs-safeguard:{tid}");
    }
    if rank(t) == Rank::Asks { format!("needs-ask:{tid}") } else { format!("needs-ready:{tid}") }
}

/// A key the focused rail control did not take. ↑/↓ step the keyboard through the visible cards
/// and rows, the Coordinator row first; Return opens the focused head or row (they press on
/// Return); Esc gives the keyboard back to the centre composer (the floating queue's Esc closes
/// it instead). Letters do nothing: there is no single-key triage.
fn rail_key(s: &mut UiState, ev: &rune::KeyEvent, tx: &mut Tx) -> bool {
    if ev.mods != rune::Mods::default() {
        return false;
    }
    if matches!(ev.key, rune::Key::Up | rune::Key::Down) {
        let delta = if ev.key == rune::Key::Up { -1 } else { 1 };
        let Some(to) = tx.focused().and_then(|cur| focus_recovery::step(s, "queue", cur, delta)) else { return false };
        tx.instant();
        let scroll_key = queue_row_key_for_focus(s, &to);
        tx.focus_when_shown(to, true);
        tx.scroll_into_view(scroll_key);
        true
    } else if ev.key == rune::Key::Escape && !s.queue.overlay && s.screen == Screen::Main {
        tx.focus(if s.open_thread.is_some() { "thread-composer-input" } else { "composer-input" }, false);
        true
    } else {
        false
    }
}

/// Say, politely, which Needs you cards arrived or left since the last look. The first look at a
/// project says nothing, so opening it never reads out its whole queue.
pub fn announce(s: &mut UiState, tx: &mut Tx) {
    let Some((p, v)) = s.project().zip(s.view()) else { return };
    let ap = s.effective(p).autopilot;
    let slug = p.slug.clone();
    let now: Vec<(String, String)> = cards(ap, v).iter().map(|t| (t.id.clone(), t.title.clone())).collect();
    let Some((was_slug, was)) = s.queue.announced.replace((slug.clone(), now.clone())) else { return };
    if was_slug == slug {
        for said in arrivals_and_departures(&was, &now) {
            tx.announce(said, rune::LiveRegion::Polite);
        }
    }
}

/// What a screen reader hears when the Needs you cards go from `was` to `now` (id, title): who
/// arrived by name (or how many), then who left.
fn arrivals_and_departures(was: &[(String, String)], now: &[(String, String)]) -> Vec<String> {
    let named = |list: Vec<&(String, String)>, one: &str, many: &str| match list.as_slice() {
        [] => None,
        [(_, title)] => Some(one.replace("{}", title)),
        more => Some(many.replace("{}", &words::number(more.len()))),
    };
    let arrived = named(now.iter().filter(|c| !was.iter().any(|w| w.0 == c.0)).collect(), "Needs you: {}", "{} new items need you");
    let left = named(was.iter().filter(|w| !now.iter().any(|c| c.0 == w.0)).collect(), "{} no longer needs you", "{} items no longer need you");
    arrived.into_iter().chain(left).collect()
}

fn card_icon(t: &ThreadMeta, has_perm: bool) -> &'static rune::Icon {
    if has_perm {
        return &theme::LOCK;
    }
    match t.display_state() {
        DisplayState::ReadyForReview => &theme::CHECK,
        DisplayState::Failed => &theme::WARN,
        DisplayState::ParkedOnLimit { .. } => &theme::CLOCK,
        DisplayState::WaitingOnYou => &theme::USER,
        DisplayState::Working | DisplayState::Queued | DisplayState::Merging | DisplayState::Stopped | DisplayState::Done => &theme::THREAD,
    }
}

/// The card's head (Mix 2): a concentric 28 × 28 pt semantic icon tile, title (two lines before
/// cut), and state and age (with a quiet "Viewing" chip when open in the centre). There is no
/// Open button: the whole card opens the thread (`pressable`), and the head is its one keyboard
/// and screen-reader target ("Open <title>", `needs-open:<id_key>`).
fn card_head(k: &Kit, ctx: CardCtx<'_>, t: &ThreadMeta, now: i64, current: bool, icon: &'static rune::Icon) -> El {
    let id_key = ctx.id_key(&t.id);
    let ink = theme::state_color(k, t.display_state());
    let state = row().gap(4.0).center_y().child(text(t.display_state().label()).font(k.ty.text_xsmall).color(ink)).child(theme::tech(k, "·").a11y_hidden()).child(theme::tech(k, theme::age(now, t.updated)));
    let head = row()
        .w_full()
        .gap(10.0)
        .items_start()
        .child(theme::state_tile(k, icon, ink))
        .child(col().grow(1.0).shrink().min_w(0.0).gap(1.0).child(trunc::wrap(text(t.title.clone()).key(format!("needs-title:{id_key}")).font(k.ty.ui_medium).color(k.c.text_base).wrap_anywhere().w_full().min_w(0.0), t.title.clone())).child(state));
    if current {
        return head.child(theme::meta_badge(k, None, theme::faint(k, "Viewing").nowrap()));
    }
    open_target(head, ctx, t)
}

/// A card head as the card's one keyboard and screen-reader target: a button named "Open <title>"
/// (`needs-open:<id_key>`) that jumps to that project & thread.
fn open_target(head: El, ctx: CardCtx<'_>, t: &ThreadMeta) -> El {
    let (sl, tid, id_key, suffix) = (ctx.slug().to_owned(), t.id.clone(), ctx.id_key(&t.id), ctx.a11y_suffix());
    head.role("button")
        .label(format!("Open {}{suffix}", t.title))
        .focusable(true)
        .press_on_return()
        .on_press(move |s: &mut UiState, tx: &mut Tx| open_thread_in(s, &sl, &tid, tx))
        .key(format!("needs-open:{id_key}"))
}

/// A queue card that opens its thread from a press anywhere on it, with the kit hover and press
/// fills. Its own buttons (answers, Allow, Review, Resume) keep their actions. The open thread's
/// card is not pressable: it is already in the centre.
fn pressable(k: &Kit, card: El, ctx: CardCtx<'_>, tid: &str, current: bool) -> El {
    if current {
        return card;
    }
    let (sl, tid) = (ctx.slug().to_owned(), tid.to_owned());
    k.interactive(card).on_press(move |s: &mut UiState, tx: &mut Tx| open_thread_in(s, &sl, &tid, tx))
}

/// Mix 2 card framing: inactive cards stay pure neutral lifted cards (anchored by their 28 pt
/// semantic icon tile); the open thread's card takes `selected_fill`, with zero outer border ring
/// or static dotted strand bar (Single Focal Strand: only the active composer carries the Strand).
fn mark(k: &Kit, card: El, current: bool) -> El {
    if current { card.fill(theme::selected_fill(k)) } else { card }
}

fn autopilot_card_actions(k: &Kit, ctx: CardCtx<'_>, t: &ThreadMeta, current: bool, fill_budget: Option<&mut bool>) -> El {
    let (slug, tid, id_key, suffix) = (ctx.slug(), &t.id, ctx.id_key(&t.id), ctx.a11y_suffix());
    let use_fill = match fill_budget {
        Some(budget) if !current && *budget => { *budget = false; true }
        _ => false,
    };
    let (sl_open, th_open) = (slug.to_owned(), tid.clone());
    let open_btn = Button::new("Open thread")
        .variant(if use_fill { ButtonVariant::Contrast } else { theme::SECONDARY_BUTTON })
        .control_size(ControlSize::Regular)
        .disabled(current)
        .help(if current { "Already viewing this thread" } else { "Open this thread to inspect findings and safeguards" })
        .on_press(move |s: &mut UiState, tx: &mut Tx| open_thread_in(s, &sl_open, &th_open, tx))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .label(format!("Open thread {}{suffix}", t.title))
        .key(format!("needs-autopilot:{id_key}:open"));
    let (sl_r, th_r) = (slug.to_owned(), tid.clone());
    let retry_btn = Button::new("Retry 1 loop")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Regular)
        .help("Grant one additional Auto-pilot loop for this thread")
        .on_press(move |s: &mut UiState| {
            s.queue.follow_all(&sl_r, &th_r);
            s.send(Command::ResumeAutopilot { slug: sl_r.clone(), tid: th_r.clone(), mode: AutopilotResume::RetryOne });
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .label(format!("Retry 1 loop for {}{suffix}", t.title))
        .key(format!("needs-autopilot:{id_key}:retry"));
    let (sl_o, th_o) = (slug.to_owned(), tid.clone());
    let off_btn = Button::new("Turn off for thread")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .help("Turn off Auto-pilot for this thread and keep manual control")
        .on_press(move |s: &mut UiState| {
            s.queue.follow_all(&sl_o, &th_o);
            s.send(Command::SetThreadAutopilot { slug: sl_o.clone(), tid: th_o.clone(), autopilot: Some(false) });
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .label(format!("Turn off Auto-pilot for {}{suffix}", t.title))
        .key(format!("needs-autopilot:{id_key}:off"));
    row().w_full().gap(6.0).flex_wrap().center_y().children((!current).then_some(open_btn)).child(retry_btn).child(off_btn)
}

/// A Tripped or PausedForHuman Auto-pilot escalation card in Needs you (Mix 2, Waiting Amber):
/// concentric 28 × 28 pt amber icon tile, plain cause, and Open thread / Retry 1 loop / Turn off
/// for thread recovery controls. Keeps at most one Contrast button in the queue rail so a Ready to
/// sign PR below always keeps the single Contrast Sign & Merge fill.
fn autopilot_card(k: &Kit, ctx: CardCtx<'_>, t: &ThreadMeta, cap: u8, now: i64, current: bool, fill_budget: Option<&mut bool>) -> El {
    let (id_key, suffix) = (ctx.id_key(&t.id), ctx.a11y_suffix());
    let ink = theme::state_color(k, DisplayState::WaitingOnYou);
    let is_tripped = t.autopilot_state.stage == AutopilotStage::CircuitTripped;
    let lead = if is_tripped { "Auto-pilot paused" } else { "Auto-pilot needs you" };
    let meta = if is_tripped {
        let (used, kind) = t.autopilot_state.display_budget(cap);
        format!("{kind} {used}/{cap}")
    } else {
        theme::age(now, t.updated)
    };
    let state = row().gap(4.0).center_y().child(text(lead).font(k.ty.text_xsmall).color(ink)).child(theme::tech(k, "·").a11y_hidden()).child(theme::tech(k, meta));
    let head = row()
        .w_full()
        .gap(10.0)
        .items_start()
        .child(theme::state_tile(k, &theme::WARN, ink))
        .child(col().grow(1.0).shrink().min_w(0.0).gap(1.0).child(trunc::wrap(text(t.title.clone()).key(format!("needs-title:{id_key}")).font(k.ty.ui_medium).color(k.c.text_base).wrap_anywhere().w_full().min_w(0.0), t.title.clone())).child(state));
    let head = if current { head.child(theme::meta_badge(k, None, theme::faint(k, "Viewing").nowrap())) } else { open_target(head, ctx, t) };
    let reason = t.autopilot_state.reason.clone().unwrap_or_else(|| if is_tripped { "Circuit breaker tripped after repeated loops.".to_owned() } else { "Paused until you reply or resume.".to_owned() });
    let body = text(reason).key(format!("needs-autopilot:{id_key}:reason")).font(k.ty.caption()).color(k.c.text_muted).wrap_anywhere().w_full().min_w(0.0);
    let card = theme::lifted_card(k).key(format!("needs-autopilot:{id_key}")).role("group").label(format!("{}, {lead}{suffix}", t.title))
        .min_w(0.0).clip_rounded(k.radius.lg).px(14.0).py(10.0).gap(8.0)
        .children(ctx.stamp(k))
        .child(head)
        .child(body)
        .child(autopilot_card_actions(k, ctx, t, current, fill_budget));
    theme::motion::appear(pressable(k, mark(k, card, current), ctx, &t.id, current), theme::motion::CARD)
}

/// Calm single-line subtitle for an In progress row while Auto-pilot is actively shepherding it
/// (Option A: fixed 2-line row height, 0 px CLS).
fn autopilot_row_subtitle(t: &ThreadMeta, base_sub: &str, cap: u8) -> String {
    let st = &t.autopilot_state;
    if st.stage.is_active() {
        let (used, kind) = st.display_budget(cap);
        if used > 0 {
            if kind == "rebase" {
                format!("Auto-pilot rebase {used}/{cap} · {}", st.stage.label())
            } else {
                format!("Auto-pilot {used}/{cap} · {}", st.stage.label())
            }
        } else {
            format!("Auto-pilot · {}", st.stage.label())
        }
    } else if base_sub.trim().is_empty() || base_sub.trim() == t.display_state().label() {
        "Auto-pilot".to_owned()
    } else {
        format!("{base_sub} · Auto-pilot")
    }
}

/// A stalled thread card in Needs you: Waiting Amber (a stall is not Failed), one cause line
/// (`"No progress · 25m"` or `"Wait ran over · 8m"` with the age in Tech), one plain sentence,
/// and a secondary nudge control when one helps (dropped while the thread is open in the centre
/// so the Stop button is never duplicated). A press anywhere else on it opens the thread.
fn stall_nudge_btn(k: &Kit, ctx: CardCtx<'_>, t: &ThreadMeta, stall: &loom_core::stall::Stall, current: bool) -> Option<El> {
    let nudge = stall.nudge().filter(|_| !current)?;
    let (label, help) = match nudge {
        loom_core::stall::Nudge::StopTurn => ("Stop turn", "End the stuck turn so the thread can take a message"),
        loom_core::stall::Nudge::RestartAgent => ("Restart agent", "Start the agent again on the same session"),
        loom_core::stall::Nudge::RetryTurn => ("Retry turn", "Restart the agent and continue this turn"),
    };
    let (sl, th, id_key, suffix) = (ctx.slug().to_owned(), t.id.clone(), ctx.id_key(&t.id), ctx.a11y_suffix());
    Some(
        Button::new(label)
            .variant(theme::SECONDARY_BUTTON)
            .control_size(ControlSize::Regular)
            .help(help)
            .on_press(move |s: &mut UiState| {
                s.queue.follow_all(&sl, &th);
                s.send(Command::NudgeThread { slug: sl.clone(), tid: th.clone() });
            })
            .build(k)
            .press_scale(theme::motion::PRESS_SCALE)
            .label(format!("{label}: {}{suffix}", t.title))
            .key(format!("needs-stall:{id_key}:nudge")),
    )
}

fn stalled_card(k: &Kit, ctx: CardCtx<'_>, t: &ThreadMeta, stall: &loom_core::stall::Stall, now: i64, current: bool) -> El {
    let (id_key, suffix) = (ctx.id_key(&t.id), ctx.a11y_suffix());
    let ink = theme::state_color(k, DisplayState::WaitingOnYou);
    let state = row().gap(4.0).center_y().child(text(stall.label()).font(k.ty.text_xsmall).color(ink)).child(theme::tech(k, "·").a11y_hidden()).child(theme::tech(k, stall.age_text(now)));
    let head = row()
        .w_full().gap(10.0).items_start().child(theme::state_tile(k, &theme::STOP, ink))
        .child(col().grow(1.0).shrink().min_w(0.0).gap(1.0).child(trunc::wrap(text(t.title.clone()).key(format!("needs-title:{id_key}")).font(k.ty.ui_medium).color(k.c.text_base).wrap_anywhere().w_full().min_w(0.0), t.title.clone())).child(state));
    let body = match &stall.kind {
        loom_core::stall::StallKind::PlannedWaitOverran { job, until } => row()
            .w_full().min_w(0.0).gap(4.0).center_y().flex_wrap()
            .child(text(format!("It planned to wait for {job} until")).font(k.ty.caption()).color(k.c.text_muted).wrap_anywhere().shrink().min_w(0.0))
            .child(theme::tech(k, format!("{}.", loom_core::clock::format_clock(*until))).nowrap()),
        loom_core::stall::StallKind::NoProgress | loom_core::stall::StallKind::RetryingApi { .. } | loom_core::stall::StallKind::AgentNotRunning | loom_core::stall::StallKind::ModelSilent => {
            row().w_full().min_w(0.0).child(text(stall.sentence()).font(k.ty.caption()).color(k.c.text_muted).wrap_anywhere().grow(1.0).shrink().min_w(0.0))
        }
    };
    let head = if current { head } else { open_target(head, ctx, t) };
    let mut c = theme::lifted_card(k)
        .key(format!("needs-stall:{id_key}")).role("group").label(format!("{}, {} · {}{suffix}", t.title, stall.label(), stall.age_text(now)))
        .min_w(0.0).clip_rounded(k.radius.lg).px(14.0).py(10.0).gap(8.0).children(ctx.stamp(k)).child(head).child(body);
    if let Some(btn) = stall_nudge_btn(k, ctx, t, stall, current) {
        c = c.child(row().w_full().gap(8.0).center_y().child(btn));
    }
    theme::motion::appear(pressable(k, mark(k, c, current), ctx, &t.id, current), theme::motion::CARD)
}

fn open_project_coordinator(s: &mut UiState, slug: &str, tx: &mut Tx) {
    tx.instant();
    if s.current.as_deref() != Some(slug) {
        s.select_project(slug);
    }
    s.open_thread = None;
    s.screen = Screen::Main;
}

struct CoordAskSpec<'a> { icon: &'static rune::Icon, card_key: String, open_key: String, title: String, state_label: &'a str, head_a11y: String, group_a11y: String, body: String, ts: i64 }

fn coord_ask_card(k: &Kit, ctx: CardCtx<'_>, sp: CoordAskSpec<'_>, now: i64) -> El {
    let ink = theme::state_color(k, DisplayState::WaitingOnYou);
    let (sl, sl_head) = (ctx.slug().to_owned(), ctx.slug().to_owned());
    let state = row().gap(4.0).center_y().child(text(sp.state_label).font(k.ty.text_xsmall).color(ink)).child(theme::tech(k, "·").a11y_hidden()).child(theme::tech(k, theme::age(now, sp.ts)));
    let head = row().w_full().gap(10.0).items_start().child(theme::state_tile(k, sp.icon, ink))
        .child(col().grow(1.0).shrink().min_w(0.0).gap(1.0).child(trunc::wrap(text(sp.title.clone()).font(k.ty.ui_medium).color(k.c.text_base).wrap_anywhere().w_full().min_w(0.0), sp.title)).child(state))
        .role("button").label(sp.head_a11y).focusable(true).press_on_return().on_press(move |s: &mut UiState, tx: &mut Tx| open_project_coordinator(s, &sl_head, tx)).key(sp.open_key);
    let card = theme::lifted_card(k).key(sp.card_key).role("group").label(sp.group_a11y).min_w(0.0).clip_rounded(k.radius.lg).px(14.0).py(10.0).gap(8.0).children(ctx.stamp(k)).child(head)
        .child(trunc::end_lines(text(sp.body.clone()).font(k.ty.text_xsmall).color(k.c.text_muted).wrap_anywhere().w_full().min_w(0.0), sp.body, 2));
    theme::motion::appear(k.interactive(card).on_press(move |s: &mut UiState, tx: &mut Tx| open_project_coordinator(s, &sl, tx)), theme::motion::CARD)
}

fn unrouted_card(k: &Kit, ctx: CardCtx<'_>, u: &UrgentItem, now: i64) -> El { unrouted_card_for(k, ctx, &u.key, u.updated, now) }

fn unrouted_card_for(k: &Kit, ctx: CardCtx<'_>, key_suffix: &str, ts: i64, now: i64) -> El {
    let body = ctx.view.conv.iter().rev().find_map(|e| if let ConvBody::RouteChoice { text, route: None, .. } = &e.body { (!text.trim().is_empty()).then(|| text.trim().to_owned()) } else { None })
        .unwrap_or_else(|| "A message in Coordinator needs a routing choice.".to_owned());
    coord_ask_card(k, ctx, CoordAskSpec {
        icon: &theme::USER, card_key: format!("needs-{key_suffix}"), open_key: format!("needs-open:{key_suffix}"), title: "Route your message".into(),
        state_label: "Route message", head_a11y: format!("Open Coordinator in {} to route message", ctx.project.name), group_a11y: format!("Unrouted message in {}", ctx.project.name), body, ts,
    }, now)
}

fn remote_op_queue_card(k: &Kit, ctx: CardCtx<'_>, op: &loom_core::remote::RemoteOpRecord, now: i64) -> El {
    let id_key = if ctx.all_mode { format!("{}:remote:{}", ctx.slug(), op.id) } else { format!("remote:{}", op.id) };
    let title = urgency::remote_op_heading(op);
    let body = op.reason.as_deref().map(str::trim).filter(|r| !r.is_empty()).unwrap_or("Waiting for your approval in Coordinator.").to_owned();
    coord_ask_card(k, ctx, CoordAskSpec {
        icon: &theme::BRANCH, card_key: format!("needs-remote:{}", op.id), open_key: format!("needs-open:{id_key}"),
        head_a11y: format!("Review {title} in Coordinator{}", ctx.a11y_suffix()), group_a11y: format!("{title}, waiting on you{}", ctx.a11y_suffix()),
        title, state_label: "Waiting on you", body, ts: op.previewed_at,
    }, now)
}

fn project_query_queue_card(k: &Kit, ctx: CardCtx<'_>, q: &loom_core::model::ProjectQueryRecord, now: i64) -> El {
    let id_key = if ctx.all_mode { format!("{}:pq:{}", ctx.slug(), q.id) } else { format!("pq:{}", q.id) };
    let (title, body, state_label) = match &q.action {
        None => (format!("Message {}?", q.to_name), format!("“{}”", q.question), if q.ask_every_time { "Approve message" } else { "First message" }),
        Some(loom_core::model::ProjectQueryAction::SpawnThread { title, .. }) => (format!("Start thread in {}?", q.to_name), title.clone(), "Approve action"),
        Some(loom_core::model::ProjectQueryAction::OpenThreadInProject { title, .. }) => (format!("Open thread in {}?", q.to_name), title.clone(), "Open thread"),
    };
    coord_ask_card(k, ctx, CoordAskSpec {
        icon: &theme::EXCHANGE, card_key: format!("needs-pq:{}", q.id), open_key: format!("needs-open:{id_key}"),
        head_a11y: format!("Review cross-project request for {} in Coordinator{}", q.to_name, ctx.a11y_suffix()),
        group_a11y: format!("{title}, waiting on you{}", ctx.a11y_suffix()),
        title, state_label, body, ts: q.created_at,
    }, now)
}

/// A thread with `Status::NeedsYou` safeguard(s) in `All` mode: inline `Confirm` dispatches
/// `Command::UpdateCheck` in place without switching projects, and self-clears immediately.
fn safeguard_card(s: &UiState, k: &Kit, ctx: CardCtx<'_>, t: &ThreadMeta, now: i64, current: bool) -> El {
    let (slug, id_key, suffix) = (ctx.slug(), ctx.id_key(&t.id), ctx.a11y_suffix());
    let ink = theme::state_color(k, DisplayState::WaitingOnYou);
    let needs_you: Vec<loom_core::checks::Check> = super::board::checks_shown_in(s, slug, &t.id).into_iter().filter(|c| c.status == loom_core::checks::Status::NeedsYou).collect();
    let state = row().gap(4.0).center_y().child(text("Confirm safeguard").font(k.ty.text_xsmall).color(ink)).child(theme::tech(k, "·").a11y_hidden()).child(theme::tech(k, theme::age(now, t.updated)));
    let head = row()
        .w_full().gap(10.0).items_start().child(theme::state_tile(k, &theme::SHIELD, ink))
        .child(col().grow(1.0).shrink().min_w(0.0).gap(1.0).child(trunc::wrap(text(t.title.clone()).key(format!("needs-title:{id_key}")).font(k.ty.ui_medium).color(k.c.text_base).wrap_anywhere().w_full().min_w(0.0), t.title.clone())).child(state));
    let head = if current { head.child(theme::meta_badge(k, None, theme::faint(k, "Viewing").nowrap())) } else { open_target(head, ctx, t) };
    let mut rows = col().w_full().min_w(0.0).gap(6.0);
    for chk in &needs_you {
        let (sl, th, cid) = (slug.to_owned(), t.id.clone(), chk.id);
        let confirm_btn = Button::new("Confirm")
            .variant(theme::SECONDARY_BUTTON).control_size(ControlSize::Regular)
            .help("Confirm this safeguard holds. Merge will not wait for it.")
            .on_press(move |s: &mut UiState| { s.queue.follow_all(&sl, &th); super::board::tick_in(s, &sl, &th, cid, true); })
            .build(k).press_scale(theme::motion::PRESS_SCALE)
            .label(format!("Confirm {} in {}{suffix}", chk.text, t.title))
            .key(format!("needs-safeguard:{id_key}:{cid}:confirm"));
        rows = rows.child(row().w_full().min_w(0.0).gap(8.0).center_y().child(trunc::end_lines(text(chk.text.clone()).font(k.ty.text_xsmall).color(k.c.text_base).wrap_anywhere(), chk.text.clone(), 2).grow(1.0).shrink().min_w(0.0)).child(confirm_btn));
    }
    let card = theme::lifted_card(k)
        .key(format!("needs-safeguard:{id_key}")).role("group").label(format!("{}, confirm safeguard{suffix}", t.title))
        .min_w(0.0).clip_rounded(k.radius.lg).px(14.0).py(10.0).gap(8.0).children(ctx.stamp(k)).child(head).child(rows);
    theme::motion::appear(pressable(k, mark(k, card, current), ctx, &t.id, current), theme::motion::CARD)
}

/// A thread that asks, with the control that answers it on the card.
fn ask_card(s: &UiState, k: &Kit, ctx: CardCtx<'_>, t: &ThreadMeta, now: i64, current: bool, allow_fill: &mut bool) -> El {
    let (slug, id_key, suffix) = (ctx.slug(), ctx.id_key(&t.id), ctx.a11y_suffix());
    let items: &[TranscriptItem] = ctx.view.transcripts.get(&t.id).map(Vec::as_slice).unwrap_or(&[]);
    let report = items.iter().rev().find_map(|i| i.report().map(|r| (i.n, r)));
    let decision = open_decision(items);
    let permission = items.iter().rev().filter_map(TranscriptItem::permission).find(|p| p.status == ReqStatus::Open);
    let has_perm = permission.is_some_and(|p| p.tool != "AskUserQuestion");
    let viewing_transcript = s.screen == Screen::Main && s.current.as_deref() == Some(slug) && s.open_thread.as_deref() == Some(t.id.as_str());
    let mut c = theme::lifted_card(k).key(format!("needs-ask:{id_key}")).role("group").label(format!("{} needs you{suffix}", t.title))
        .min_w(0.0).clip_rounded(k.radius.lg).px(14.0).py(10.0).gap(8.0)
        .children(ctx.stamp(k))
        .child(card_head(k, ctx, t, now, current, card_icon(t, has_perm)));
    c = if let Some((n, r)) = report.filter(|(_, r)| r.is_decided() && !r.options.is_empty() && t.state.kind() == StateKind::WaitingOnYou) {
        // Answered: the pick shows until the thread moves on, so the card never falls back to its reason.
        c.child(sent(k, &id_key, n, r))
    } else if let Some((it, said)) = permission.filter(|p| p.tool != "AskUserQuestion").and_then(|p| s.answering(&p.id).map(|w| (p, w))) {
        // Answered by a press here or in the thread: both cards settle on the same frame.
        c.child(sending(k, &ctx.perm_key(&it.id), said))
    } else if let Some((card, said)) = decision.as_ref().and_then(|d| s.answering(&super::thread::decision_key(slug, &t.id, d.n)).map(|w| (d, w))) {
        // Answered by a press here or in the thread: both cards settle on the same frame.
        c.child(super::thread::pending_answer_line(k, format!("needs-answer:{id_key}:{}:pending", card.n), said))
    } else if viewing_transcript && (decision.is_some() || permission.is_some()) {
        c.child(text("Viewing · waiting for your answer").key(format!("needs-ask:{id_key}:viewing")).font(k.ty.text_xsmall).color(k.c.text_muted))
    } else if let Some(card) = decision {
        let fill = !viewing_transcript && *allow_fill;
        let q_text = super::mention::with_titles(&ctx.view.threads, card.question);
        if card.requires_in_thread_review(t.kind()) {
            if fill { *allow_fill = false; }
            c.child(review_decision_body(k, ctx, t, &q_text, &card, fill))
        } else {
            if fill && card.recommended.is_some_and(|i| card.options.get(i).is_some_and(|o| !o.destructive)) { *allow_fill = false; }
            c.child(text(q_text).font(k.ty.ui).color(k.c.text_base).wrap_anywhere().w_full().min_w(0.0)).child(answers(k, ctx, &t.id, &card, fill))
        }
    } else if let Some(it) = permission {
        let fill = !viewing_transcript && *allow_fill && it.tool != "AskUserQuestion" && it.scope.as_ref().is_none_or(|r| r.is_inside());
        if fill {
            *allow_fill = false;
        }
        c.child(permission_body(k, ctx, t, it, fill))
    } else if t.state.kind() == StateKind::Failed {
        c.child(failed_body(s, k, ctx, t))
    } else if let Some(park) = t.state.park() {
        c.child(parked_body(k, ctx, t, park))
    } else {
        // No reason: the head already says the state, so there is no body line to repeat it.
        let words = super::mention::with_titles(&ctx.view.threads, &t.reason_words());
        if words.trim().is_empty() || words.trim() == t.display_state().label() { c } else { c.child(text(words).font(k.ty.text_xsmall).color(k.c.text_muted).wrap_anywhere().w_full().min_w(0.0)) }
    };
    theme::motion::appear(pressable(k, mark(k, c, current), ctx, &t.id, current), theme::motion::CARD)
}

/// Research / multi-choice / follow-up decisions route into the thread ("Review options") so the
/// user inspects all options in context before committing (t-0289 Trade-off).
fn review_decision_body(k: &Kit, ctx: CardCtx<'_>, t: &ThreadMeta, question: &str, card: &OpenDecision, fill: bool) -> El {
    let (sl, tid, id_key, suffix) = (ctx.slug().to_owned(), t.id.clone(), ctx.id_key(&t.id), ctx.a11y_suffix());
    let variant = if fill { ButtonVariant::Contrast } else { theme::SECONDARY_BUTTON };
    let count = format!("{} options{}", card.options.len(), if card.multi_select { " · multi-choice" } else { "" });
    let btn = Button::new("Review options")
        .variant(variant)
        .control_size(ControlSize::Regular)
        .help("Open this thread to inspect all options before deciding")
        .on_press(move |s: &mut UiState, tx: &mut Tx| open_thread_in(s, &sl, &tid, tx))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .w_full()
        .label(format!("Review options for {}{suffix}", t.title))
        .key(format!("needs-review-options:{id_key}"));
    col()
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .child(text(question.to_owned()).font(k.ty.ui).color(k.c.text_base).wrap_anywhere().w_full().min_w(0.0))
        .child(theme::tech(k, count).key(format!("needs-review-count:{id_key}")))
        .child(btn)
}

/// A decision's answers: one button each, the recommended one filled (when this card owns the
/// queue's single filled action, else ringed in Loom Indigo). What each one does is its tooltip;
/// the thread has the full card.
fn answers(k: &Kit, ctx: CardCtx<'_>, tid: &str, card: &OpenDecision, allow_fill: bool) -> El {
    let (slug, id_key, suffix) = (ctx.slug(), ctx.id_key(tid), ctx.a11y_suffix());
    let mut list = col().key(format!("needs-answers:{id_key}")).w_full().gap(6.0).role("list").label("Answers");
    let sec = theme::SECONDARY_BUTTON;
    for (i, c) in card.options.iter().enumerate() {
        // Core never recommends a destructive option; the queue says which one is.
        let recommended = card.recommended == Some(i) && !c.destructive;
        let mark = if c.destructive { "Destructive" } else if recommended { "Recommended" } else { "" };
        let help = match (mark.is_empty(), c.description.is_empty()) {
            (true, _) => c.description.clone(),
            (false, true) => mark.to_owned(),
            (false, false) => format!("{mark}. {}", c.description),
        };
        let said = if mark.is_empty() { format!("{}{suffix}", c.label) } else { format!("{}. {mark}{suffix}", c.label) };
        let (sl, th, n, key) = (slug.to_owned(), tid.to_owned(), card.n, super::thread::decision_key(slug, tid, card.n));
        let full = c.label.clone();
        let said_label = c.label.clone();
        // A label wider than the card is cut at its end (The Truthful Cut Rule): 40 characters of
        // CJK are twice as wide as Latin. The cut label's tooltip is the whole label and what the
        // answer does, so the cut never hides the consequence.
        let tip = if help.is_empty() { full.clone() } else { format!("{full}. {help}") };
        let filled = recommended && allow_fill;
        let mut b = Button::new(c.label.clone())
            .label_with(move |font, ink| trunc::end(text(full.clone()).font(font).color(ink), tip).shrink().min_w(0.0))
            .variant(if c.destructive { ButtonVariant::Danger } else if filled { ButtonVariant::Contrast } else { sec })
            .control_size(ControlSize::Regular);
        if !help.is_empty() {
            b = b.help(help);
        }
        let mut btn = b.on_press(move |s: &mut UiState| {
            s.queue.follow_all(&sl, &th);
            s.answer_card(&key, said_label.clone(), Command::AnswerDecision { slug: sl.clone(), tid: th.clone(), n, pick: i });
        }).build(k).press_scale(theme::motion::PRESS_SCALE).w_full().label(said).key(format!("needs-answer:{id_key}:{i}"));
        if recommended && !allow_fill {
            btn = btn.border(1.0, k.c.text_accent);
        }
        list = list.child(btn);
        // Colour alone does not say it: a destructive answer shows its consequence before the press.
        if c.destructive {
            let words = if c.description.is_empty() { "Destructive.".to_owned() } else { format!("Destructive. {}", c.description) };
            list = list.child(text(words).key(format!("needs-answer:{id_key}:{i}:destructive")).font(k.ty.text_xsmall).color(k.c.danger.icon).wrap_anywhere().w_full().min_w(0.0));
        }
    }
    list.child(text("Hover an answer to see what it does, or open the thread to reply in your own words.").font(k.ty.caption()).color(k.c.text_faint).wrap())
}

/// The answer that was sent, while the thread takes it.
fn sent(k: &Kit, id_key: &str, n: u64, r: &TurnReport) -> El {
    let label = r.picked.and_then(|i| r.options.get(i)).map(|c| c.label.clone()).unwrap_or_default();
    row()
        .key(format!("needs-sent:{id_key}:{n}"))
        .w_full()
        .px(10.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .radius(k.radius.md)
        .fill(theme::selected_fill(k))
        .role("status")
        .label(format!("Sent: {label}"))
        .child(trunc::end(text(label.clone()).font(k.ty.ui_medium).color(k.c.text_base), label).grow(1.0).shrink())
        .child(theme::pill(k, "Sent", k.c.success.icon))
}

/// A tool request: what it runs, and Allow or Deny. A worker's question opens in the thread.
/// Its answers are named for the thread ("Allow once: <title>"), so two cards' buttons differ.
fn permission_body(k: &Kit, ctx: CardCtx<'_>, t: &ThreadMeta, it: &PermissionAsk, allow_fill: bool) -> El {
    let (slug, tid, suffix) = (ctx.slug(), t.id.as_str(), ctx.a11y_suffix());
    if it.tool == "AskUserQuestion" {
        let qs = serde_json::from_str::<serde_json::Value>(&it.detail).map(|v| loom_core::questions::parse(&v)).unwrap_or_default();
        let words = qs.first().map(|q| q.question.clone()).unwrap_or_else(|| "It asks you a question.".to_owned());
        return col().w_full().min_w(0.0).gap(4.0).child(text(words).font(k.ty.ui).color(k.c.text_base).wrap_anywhere().w_full().min_w(0.0)).child(theme::faint(k, "Open the thread to answer."));
    }
    let req = it.id.clone();
    let pkey = ctx.perm_key(&req);
    let heading = loom_core::activity::permission_heading(&it.tool, &it.detail);
    // Outside the worktree the scope guard decides which grants exist (thread::permission). The
    // queue does not repeat that card: it says why, and the thread has the answers.
    if let Some(reach) = it.scope.as_ref().filter(|r| !r.is_inside()) {
        // A live ask: the reason is a caution in Waiting Amber, never the Failed ink.
        let ink = k.c.warning.icon;
        return col()
            .w_full()
            .min_w(0.0)
            .gap(6.0)
            .child(text(heading).font(k.ty.ui).color(k.c.text_base).wrap_anywhere().w_full().min_w(0.0))
            .child(trunc::end_lines(text(it.detail.clone()).key(format!("needs-perm:{pkey}:detail")).font(k.ty.mono).color(k.c.text_muted).wrap_anywhere().w_full().min_w(0.0), it.detail.clone(), 4))
            .child(text(reach.reason().to_owned()).key(format!("needs-perm:{pkey}:scope")).font(k.ty.text_xsmall_medium).color(ink).wrap_anywhere().w_full().min_w(0.0))
            .child(theme::faint(k, "Open the thread to answer."));
    }
    let sec = theme::SECONDARY_BUTTON;
    let btn = |label: &str, variant: ButtonVariant, choice: PermChoice, suffix_key: &str| {
        let (sl, th, rq) = (slug.to_owned(), tid.to_owned(), req.clone());
        Button::new(label)
            .variant(variant)
            .control_size(ControlSize::Regular)
            .on_press({ let said = label.to_owned(); move |s: &mut UiState| answer_permission(s, &sl, &th, &rq, &said, &choice) })
            .build(k)
            .press_scale(theme::motion::PRESS_SCALE)
            .label(format!("{label}: {}{suffix}", t.title))
            .key(format!("needs-perm:{pkey}:{suffix_key}"))
    };
    col()
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .child(text(heading).font(k.ty.ui).color(k.c.text_base).wrap_anywhere().w_full().min_w(0.0))
        .child(trunc::end_lines(text(it.detail.clone()).key(format!("needs-perm:{pkey}:detail")).font(k.ty.mono).color(k.c.text_muted).wrap_anywhere().w_full().min_w(0.0), it.detail.clone(), 4))
        .children((!it.text.trim().is_empty()).then(|| text(it.text.clone()).key(format!("needs-perm:{pkey}:caution")).font(k.ty.text_xsmall_medium).color(k.c.warning.icon).wrap_anywhere().w_full().min_w(0.0)))
        .child(
            col()
                .w_full()
                .gap(6.0)
                .child(row().w_full().gap(6.0).child(btn("Allow once", if allow_fill { ButtonVariant::Contrast } else { sec }, PermChoice::AllowOnce, "allow").grow(1.0)).child(btn("Deny", sec, PermChoice::Deny(None), "deny").grow(1.0)))
                .child(btn("Allow for this thread", sec, PermChoice::AllowSession, "allow-session").w_full()),
        )
}

/// A queue press answers through the same state as the thread's card, so both settle at once.
/// Deny carries any note typed on the thread's card.
fn answer_permission(s: &mut UiState, slug: &str, tid: &str, req: &str, said: &str, choice: &PermChoice) {
    s.queue.follow_all(slug, tid);
    if matches!(choice, PermChoice::Deny(_)) {
        return s.answer_permission_deny(slug.to_owned(), tid.to_owned(), req.to_owned());
    }
    s.perm_deny_notes.remove(req);
    s.answer_card(req, said, Command::AnswerPermission { slug: slug.to_owned(), tid: tid.to_owned(), req: req.to_owned(), choice: choice.clone() });
}

/// A permission answered by a press and not yet recorded: one Faint line in place of its buttons.
fn sending(k: &Kit, req_key: &str, said: &str) -> El {
    let words = format!("Sending your answer: {said}");
    row()
        .key(format!("needs-perm:{req_key}:pending"))
        .w_full()
        .role("status")
        .label(words.clone())
        .child(trunc::end(theme::faint(k, words.clone()), words).grow(1.0).shrink())
}

/// A failed turn in one sentence, the raw error on one line under it, and Resume.
fn failed_body(s: &UiState, k: &Kit, ctx: CardCtx<'_>, t: &ThreadMeta) -> El {
    let (slug, id_key, suffix) = (ctx.slug(), ctx.id_key(&t.id), ctx.a11y_suffix());
    let (sl, th) = (slug.to_owned(), t.id.clone());
    let setup = t.setup_failed();
    let resume = Button::new(if setup { "Re-run setup" } else { "Resume" })
        .variant(theme::SECONDARY_BUTTON)
        .control_size(ControlSize::Regular)
        .help(if setup { "Run the setup command again, then send the first request again." } else { "Continue the same session. Nothing is sent again." })
        .on_press(move |s: &mut UiState| {
            s.queue.follow_all(&sl, &th);
            s.send(Command::ResumeThread { slug: sl.clone(), tid: th.clone() });
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .label(format!("{} {}{suffix}", if setup { "Re-run setup for" } else { "Resume" }, t.title))
        .key(format!("needs-resume:{id_key}"));
    let (said, raw) = plain_error(&t.reason(), &t.model);
    let mut c = col().w_full().min_w(0.0).gap(6.0).child(text(said).font(k.ty.text_xsmall).color(k.c.text_base).wrap_anywhere().w_full().min_w(0.0));
    if let Some(raw) = raw {
        c = c.child(trunc::middle(text(raw.clone()).key(format!("needs-error:{id_key}")).font(k.ty.mono).color(k.c.text_faint), raw).w_full().min_w(0.0));
    }
    let lead_slot = if let Some(hint) = ctx.view.diagnostics.get(&t.id).and_then(|d| d.fixes.first()).map(|f| f.rail_hint.clone()) {
        let amber = theme::state_color(k, DisplayState::WaitingOnYou);
        row()
            .key(format!("needs-missing:{id_key}"))
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .h(18.0)
            .gap(5.0)
            .center_y()
            .child(rune::icon(&theme::ASK, 12.0).color(amber).a11y_hidden())
            .child(trunc::end(text(hint.clone()).font(k.ty.text_xsmall).color(k.c.text_muted), hint).grow(1.0).shrink().min_w(0.0))
    } else {
        // Shares the 28 pt action row so diagnostic arrival/removal produces 0 px rail CLS without adding empty card height (Safeguard #14).
        spacer()
    };
    let fix_key = if ctx.all_mode { format!("needs-fix:{slug}") } else { "needs-fix".to_owned() };
    c.child(row().w_full().min_w(0.0).gap(6.0).center_y().child(lead_slot).children(super::thread::fix_buttons(s, k, slug, t, theme::SECONDARY_BUTTON, &fix_key)).child(resume))
}

/// A manual park: when the limit resets, if Loom knows, and Resume now.
fn parked_body(k: &Kit, ctx: CardCtx<'_>, t: &ThreadMeta, park: &LimitPark) -> El {
    let (slug, id_key, suffix) = (ctx.slug(), ctx.id_key(&t.id), ctx.a11y_suffix());
    let (sl, th) = (slug.to_owned(), t.id.clone());
    let resume = Button::new("Resume now")
        .variant(theme::SECONDARY_BUTTON)
        .control_size(ControlSize::Regular)
        .on_press(move |s: &mut UiState| {
            s.queue.follow_all(&sl, &th);
            s.send(Command::ContinueAfterLimit { slug: sl.clone(), tid: th.clone() });
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .label(format!("Resume {} now{suffix}", t.title))
        .key(format!("needs-continue:{id_key}"));
    let words = match park.resets_at {
        Some(r) => format!("Parked on the usage limit, which resets {}.", loom_core::clock::format_local(r)),
        None => "Parked on the usage limit. No reset time was reported, so resume it when your limit has reset.".to_owned(),
    };
    col().w_full().min_w(0.0).gap(6.0).child(text(words).font(k.ty.text_xsmall).color(k.c.text_base).wrap_anywhere().w_full().min_w(0.0)).child(row().w_full().child(spacer()).child(resume))
}

/// The backend a model id names ("anthropic" for `anthropic/claude-opus-5-5`), or
/// "The model" for a bare alias.
fn backend(model: &str) -> String {
    match model.split_once('/') {
        Some((b, _)) if !b.is_empty() => b.to_owned(),
        _ => "The model".to_owned(),
    }
}

/// An engine error as one sentence a person can act on, and the raw text when it was not one.
/// It names the backend of the thread's `model`, which is what refused.
fn plain_error(reason: &str, model: &str) -> (String, Option<String>) {
    let reason = reason.trim();
    if reason.is_empty() {
        return ("The turn failed. Resume to try again.".to_owned(), None);
    }
    let code = loom_engine::event::http_status(reason);
    let said = match code {
        Some(529) => format!("{} was overloaded (error 529). Resume to try again.", backend(model)),
        Some(429) => format!("{} hit a rate limit (error 429). Resume to try again.", backend(model)),
        Some(c @ (401 | 403)) => format!("{} refused the sign-in (error {c}). Sign in again, then resume.", backend(model)),
        Some(c) => format!("{} returned error {c}. Resume to try again.", backend(model)),
        None if reason.contains('{') => {
            let lead = reason.split('{').next().unwrap_or(reason).trim().trim_end_matches(':').trim();
            format!("{lead}. Resume to try again.")
        }
        None => return (reason.to_owned(), None),
    };
    (said, Some(reason.to_owned()))
}

/// Research work ready for review (no branch to land): what it did in two lines, facts, and Review.
fn review_card(s: &UiState, k: &Kit, ctx: CardCtx<'_>, t: &ThreadMeta, now: i64, current: bool) -> El {
    let (slug, id_key, suffix) = (ctx.slug(), ctx.id_key(&t.id), ctx.a11y_suffix());
    let (sl, th) = (slug.to_owned(), t.id.clone());
    let review = Button::new("Review")
        .variant(theme::SECONDARY_BUTTON)
        .control_size(ControlSize::Regular)
        .on_press(move |s: &mut UiState| super::board::open_review(s, &sl, &th))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .label(format!("Review {}{suffix}", t.title))
        .key(format!("needs-review:{id_key}"));
    let facts = super::board::facts_in(s, slug, t);
    let mut c = theme::lifted_card(k).key(format!("needs-ready:{id_key}")).role("group").label(format!("{} is ready for review{suffix}", t.title))
        .min_w(0.0).clip_rounded(k.radius.lg).px(14.0).py(10.0).gap(8.0)
        .children(ctx.stamp(k))
        .child(card_head(k, ctx, t, now, current, card_icon(t, false)));
    if !t.last_report.is_empty() {
        let words = super::mention::with_titles(&ctx.view.threads, &t.last_report.replace('\n', " "));
        c = c.child(trunc::end_lines(text(words.clone()).font(k.ty.text_xsmall).color(k.c.text_muted).wrap_anywhere().w_full().min_w(0.0), words, 2));
    }
    let c = c.child(row().w_full().gap(8.0).center_y().child(super::board::facts_line(k, &facts, format!("needs-ready:{id_key}:facts")).grow(1.0).shrink()).child(review));
    theme::motion::appear(pressable(k, mark(k, c, current), ctx, &t.id, current), theme::motion::CARD)
}

/// Whether a Ready to land thread can land right now, honoring hard Safeguards landing gates (D1),
/// land-order holds, merge conflicts, uncommitted changes, draft PRs, active turns (when a card
/// stays held under the pointer), and in-flight merges.
fn land_gate(s: &UiState, p: &Project, t: &ThreadMeta, facts: &[readiness::Fact]) -> (bool, bool, String) {
    let base = t.base().unwrap_or("base");
    let landing = t.state.kind() == StateKind::Landing || s.merge_pending(&p.slug, &t.id);
    let in_flight = matches!(t.state, ThreadState::Working | ThreadState::Queued { .. }) || t.pending_prompt;
    let on_board = readiness::on_board(t);
    let is_merged = super::review::merged(t);
    let checks = super::board::checks_shown_in(s, &p.slug, &t.id);
    let checks_wait = loom_core::checks::refusal(&checks, t.git.head.as_deref());
    let holds = super::board::holds_in(s, &p.slug, t);
    let pr = t.pr.as_ref();
    let prs_on = s.effective(p).pull_requests;
    let merged_there = pr.filter(|p| p.state == PrState::Merged);
    let remote = pr.filter(|p| prs_on && p.is_live());
    let draft = remote.is_some_and(|p| p.state == PrState::Draft);
    let conflict = readiness::Conflict::of(t) != readiness::Conflict::None;
    let blocked = readiness::blocked(facts);
    let has_work = t.git.ahead > 0 || remote.is_some() || merged_there.is_some();
    let can_land = !landing && !in_flight && on_board && !is_merged && checks_wait.is_none() && holds.is_empty()
        && !t.git.dirty && !draft && !conflict && !blocked && (remote.is_some() || merged_there.is_none_or(|_| prs_on)) && has_work;
    let help = if landing { "Merging. The result shows here.".to_owned() }
        else if in_flight { "Thread is working. Wait for its turn to finish before landing.".to_owned() }
        else if is_merged { format!("This branch is already in {base}.") }
        else if !on_board { format!("Thread is {}. Cannot land right now.", t.display_state().label()) }
        else if let Some(h) = holds.first() {
            match h {
                Hold::After { title, .. } => format!("Land {title} first"),
                Hold::Waiting { title, .. } => format!("Waiting on {title} to answer"),
                Hold::AfterGone { .. } | Hold::Loop { .. } => h.words(),
            }
        } else if let Some(why) = checks_wait { why }
        else if conflict { "Resolve merge conflicts first. Open Details to ask the thread to rebase.".to_owned() }
        else if t.git.dirty { "The thread has uncommitted changes. Ask it to commit first.".to_owned() }
        else if let Some(pr) = remote.filter(|_| draft) { format!("Pull request #{} is a draft. Mark it ready for review on GitHub, then land.", pr.number) }
        else if let Some(pr) = merged_there.filter(|_| !prs_on) { format!("Pull request #{} is already merged on GitHub. Turn on Pull requests in Settings to mark this thread merged.", pr.number) }
        else if blocked { readiness::line(&facts.iter().filter(|f| f.tone == readiness::Tone::Blocks).cloned().collect::<Vec<_>>()) }
        else if let Some(pr) = remote { format!("Merge pull request #{} on GitHub with gh, then fast-forward your local {base} when it is clean", pr.number) }
        else if let Some(pr) = merged_there { format!("Pull request #{} is already merged on GitHub. Mark this thread merged and fast-forward your local {base} when it is clean.", pr.number) }
        else { format!("Merge this branch into {base} locally. Nothing is pushed.") };
    (can_land, landing, help)
}

struct ReadyCardFlags<'a> {
    remote: Option<&'a PullRequest>,
    merged_there: Option<&'a PullRequest>,
    checks_wait: Option<String>,
    bits: u16,
}

impl ReadyCardFlags<'_> {
    const PRS_ON: u16 = 1 << 0;
    const TWO_STEP: u16 = 1 << 1;
    const PR_HEAD_STALE: u16 = 1 << 2;
    const TWO_STEP_NEEDS_SIGN_PUSH: u16 = 1 << 3;
    const TWO_STEP_OPEN_PR: u16 = 1 << 4;
    const SHOW_OPEN_PR: u16 = 1 << 5;
    const HELD: u16 = 1 << 6;
    const BLOCKED: u16 = 1 << 7;
    const CONFLICT: u16 = 1 << 8;
    const AP_READY: u16 = 1 << 9;
    const ALL_SG_VERIFIED: u16 = 1 << 10;

    fn has(&self, mask: u16) -> bool {
        self.bits & mask != 0
    }
}

fn ready_card_flags<'a>(s: &UiState, p: &Project, t: &'a ThreadMeta, facts: &[readiness::Fact]) -> ReadyCardFlags<'a> {
    let eff = s.effective(p);
    let prs_on = eff.pull_requests;
    let two_step = prs_on && eff.pr_landing_mode == PrLandingMode::SignAndPushPr;
    let pr = t.pr.as_ref();
    let pr_live = pr.is_some_and(PullRequest::is_live);
    let merged_there = pr.filter(|p| p.state == PrState::Merged);
    let remote = pr.filter(|_| prs_on && pr_live);
    let pr_head_stale = remote.is_some_and(|p| p.state == PrState::Open && p.head.as_deref().is_some_and(|ph| t.git.head.as_deref().is_some_and(|lh| lh != ph)));
    let two_step_needs_sign_push = two_step && merged_there.is_none() && (remote.is_none_or(|p| p.state == PrState::Draft) || pr_head_stale);
    let checks_list = super::board::checks_shown_in(s, &p.slug, &t.id);
    let mut bits = 0u16;
    for (flag, mask) in [
        (prs_on, ReadyCardFlags::PRS_ON),
        (two_step, ReadyCardFlags::TWO_STEP),
        (pr_head_stale, ReadyCardFlags::PR_HEAD_STALE),
        (two_step_needs_sign_push, ReadyCardFlags::TWO_STEP_NEEDS_SIGN_PUSH),
        (two_step && !two_step_needs_sign_push && merged_there.is_none(), ReadyCardFlags::TWO_STEP_OPEN_PR),
        (prs_on && !two_step && !pr_live && merged_there.is_none(), ReadyCardFlags::SHOW_OPEN_PR),
        (super::board::slot_in(s, &p.slug, t) == Slot::Held, ReadyCardFlags::HELD),
        (readiness::blocked(facts), ReadyCardFlags::BLOCKED),
        (readiness::Conflict::of(t) != readiness::Conflict::None, ReadyCardFlags::CONFLICT),
        (super::model_deck::autopilot_ready_to_sign(eff.autopilot, t), ReadyCardFlags::AP_READY),
        (super::review::all_safeguards_verified(&checks_list, t.git.head.as_deref()), ReadyCardFlags::ALL_SG_VERIFIED),
    ] {
        if flag { bits |= mask; }
    }
    ReadyCardFlags { remote, merged_there, checks_wait: loom_core::checks::refusal(&checks_list, t.git.head.as_deref()), bits }
}

fn ready_card_head(s: &UiState, k: &Kit, ctx: CardCtx<'_>, t: &ThreadMeta, f: &ReadyCardFlags<'_>, now: i64, current: bool) -> (El, Option<&'static str>) {
    let (slug, id_key) = (ctx.slug(), ctx.id_key(&t.id));
    let display_label = t.display_state().label();
    let non_redundant_label = (t.display_state() != DisplayState::ReadyForReview).then_some(display_label);
    let (tile_icon, tile_ink, state_label) = if f.has(ReadyCardFlags::HELD) {
        (&theme::CHAIN, k.c.warning.icon, Some("Held"))
    } else if f.has(ReadyCardFlags::BLOCKED) {
        (&theme::WARN, k.c.warning.icon, non_redundant_label)
    } else if f.has(ReadyCardFlags::TWO_STEP) && f.has(ReadyCardFlags::PR_HEAD_STALE) {
        (&theme::WARN, k.c.warning.icon, Some("Unpushed commits"))
    } else if f.has(ReadyCardFlags::TWO_STEP_OPEN_PR) && let Some(p) = f.remote {
        if !p.failing_checks.is_empty() || f.has(ReadyCardFlags::CONFLICT) { (&theme::WARN, k.c.danger.icon, Some("CI failing")) }
        else if p.review.as_deref() == Some("Changes requested") { (&theme::WARN, k.c.warning.icon, Some("Changes requested")) }
        else if p.is_ready_to_merge() { (&theme::CHECK, theme::state_color(k, DisplayState::ReadyForReview), Some("PR ready")) }
        else { (&theme::BRANCH, theme::state_color(k, DisplayState::Working), Some("PR open")) }
    } else if f.has(ReadyCardFlags::AP_READY) {
        (&theme::CHECK, theme::state_color(k, DisplayState::ReadyForReview), Some("Ready to sign"))
    } else {
        (&theme::CHECK, theme::state_color(k, DisplayState::ReadyForReview), non_redundant_label)
    };
    let mut state_row = row().gap(4.0).center_y();
    if let Some(label) = state_label {
        state_row = state_row.child(text(label).font(k.ty.text_xsmall).color(tile_ink)).child(theme::tech(k, "·").a11y_hidden());
    }
    if let Some(pos) = readiness::stack_info(t, &ctx.view.threads) {
        let verdict = readiness::stack_verdict(&pos, &ctx.view.threads, &|id| super::board::checks_shown_in(s, slug, id));
        let s_ink = match verdict.tone {
            readiness::Tone::Plain => k.c.success.icon,
            readiness::Tone::Blocks | readiness::Tone::Warn => k.c.warning.icon,
        };
        let tip = verdict.blocker.unwrap_or_else(|| format!("Stack {}/{}", pos.index, pos.total));
        state_row = state_row
            .child(theme::inked_badge(k, Some(&theme::CHAIN), theme::tech(k, format!("{}/{}", pos.index, pos.total)).color(s_ink).nowrap(), s_ink).key(format!("needs-stack:{id_key}")).help(tip))
            .child(theme::tech(k, "·").a11y_hidden());
    }
    let ready_ink = theme::state_color(k, DisplayState::ReadyForReview);
    let tile = if f.has(ReadyCardFlags::ALL_SG_VERIFIED) && tile_ink == ready_ink {
        theme::woven_mail_tile(k, &theme::SHIELD, tile_ink).key(format!("needs-ready:{id_key}:woven-tile"))
    } else {
        theme::state_tile(k, tile_icon, tile_ink)
    };
    let head = row().w_full().gap(10.0).items_start().child(tile).child(
        col().grow(1.0).shrink().min_w(0.0).gap(1.0)
            .child(trunc::wrap(text(t.title.clone()).key(format!("needs-title:{id_key}")).font(k.ty.ui_medium).color(k.c.text_base).wrap_anywhere().w_full().min_w(0.0), t.title.clone()))
            .child(state_row.child(theme::tech(k, theme::age(now, t.updated)))),
    );
    let head = if current { head.child(theme::meta_badge(k, None, theme::faint(k, "Viewing").nowrap())) } else { open_target(head, ctx, t) };
    (head, state_label)
}

fn ready_details_button(s: &UiState, k: &Kit, ctx: CardCtx<'_>, t: &ThreadMeta) -> El {
    let (slug, tid, id_key, suffix, all_mode) = (ctx.slug().to_owned(), t.id.clone(), ctx.id_key(&t.id), ctx.a11y_suffix(), ctx.all_mode);
    let open = if all_mode {
        s.board.open_all.as_ref().is_some_and(|(sl, id)| sl == &slug && id == &tid)
    } else {
        s.board.open.as_deref() == Some(tid.as_str())
    };
    let anchor = format!("needs-ready:{id_key}");
    Button::new(if open { "Hide details" } else { "Details" })
        .variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).icon(if open { &theme::CHEVRON_DOWN } else { &theme::CHEVRON })
        .help(if open { "Hide readiness details" } else { "Show readiness details: safeguards, findings and fixes" })
        .on_press(move |s: &mut UiState, tx: &mut Tx| {
            tx.instant();
            tx.keep_on_screen(anchor.clone());
            if all_mode {
                let want = (slug.clone(), tid.clone());
                s.board.open_all = if s.board.open_all.as_ref() == Some(&want) { None } else { Some(want) };
            } else {
                s.board.open = if s.board.open.as_deref() == Some(tid.as_str()) { None } else { Some(tid.clone()) };
            }
        })
        .build(k).min_w(124.0).press_scale(theme::motion::PRESS_SCALE).expanded(open).label(format!("Details for {}{suffix}", t.title)).key(format!("needs-ready-toggle:{id_key}"))
}

#[expect(clippy::too_many_arguments, reason = "card action row renders from independent state, context, thread, flags, and fill-budget inputs")]
fn ready_card_actions(s: &UiState, k: &Kit, ctx: CardCtx<'_>, t: &ThreadMeta, f: &ReadyCardFlags<'_>, facts: &[readiness::Fact], current: bool, allow_fill: &mut bool) -> El {
    let p = ctx.project;
    let (slug, tid, id_key, suffix) = (p.slug.clone(), t.id.clone(), ctx.id_key(&t.id), ctx.a11y_suffix());
    let (can_land, landing, land_help) = land_gate(s, p, t, facts);
    let merge_target = if f.remote.is_some() || f.merged_there.is_some() { MergeTarget::GitHubPr } else { MergeTarget::LocalOnly };
    let pr_progress = s.pr_progress_in(&slug, &tid);
    let pr_busy = !landing && pr_progress.is_some_and(PrProgress::in_flight);
    let in_flight = matches!(t.state, ThreadState::Working | ThreadState::Queued { .. }) || t.pending_prompt;
    let can_open_pr = !landing && !in_flight && !pr_busy && t.git.ahead > 0 && !t.git.dirty;
    let (conflict, blocked) = (f.has(ReadyCardFlags::CONFLICT), f.has(ReadyCardFlags::BLOCKED));
    let can_sign_push = can_open_pr && f.checks_wait.is_none() && !conflict && !blocked;
    let (sl_r, th_r) = (slug.clone(), tid.clone());
    let review_btn = Button::new("Review").variant(theme::SECONDARY_BUTTON).control_size(ControlSize::Regular).help("Open the diff, its comments and Merge").on_press(move |s: &mut UiState| super::board::open_review(s, &sl_r, &th_r)).build(k).press_scale(theme::motion::PRESS_SCALE).label(format!("Review {}{suffix}", t.title)).key(format!("needs-review:{id_key}"));
    let (two_step, ap_ready, needs_sp, show_open_pr) = (f.has(ReadyCardFlags::TWO_STEP), f.has(ReadyCardFlags::AP_READY), f.has(ReadyCardFlags::TWO_STEP_NEEDS_SIGN_PUSH), f.has(ReadyCardFlags::SHOW_OPEN_PR));
    let (land_label, land_a11y) = if landing { ("Merging…".to_owned(), format!("Merging {}{suffix}", t.title)) }
        else if let Some(pr) = f.remote {
            let pfx = if !two_step && ap_ready { "Sign & Merge" } else { "Merge" };
            (format!("{pfx} PR #{}", pr.number), format!("{pfx} PR #{} for {}{suffix}", pr.number, t.title))
        } else if f.merged_there.is_some() { ("Mark merged".to_owned(), format!("Mark {} merged{suffix}", t.title)) }
        else if ap_ready { ("Sign & Merge locally".to_owned(), format!("Sign & Merge {} locally{suffix}", t.title)) }
        else { ("Merge locally".to_owned(), format!("Merge {} locally{suffix}", t.title)) };
    let sign_push_fill = needs_sp && can_sign_push && !current && *allow_fill;
    if sign_push_fill { *allow_fill = false; }
    let open_pr_fill = show_open_pr && can_open_pr && !current && *allow_fill;
    if open_pr_fill { *allow_fill = false; }
    let two_step_merge_ready = !f.has(ReadyCardFlags::TWO_STEP_OPEN_PR) || f.remote.is_some_and(|p| p.is_ready_to_merge());
    let land_fill = !needs_sp && !show_open_pr && can_land && two_step_merge_ready && !current && *allow_fill;
    if land_fill { *allow_fill = false; }
    let land_variant = if land_fill { ButtonVariant::Contrast } else if show_open_pr || !can_land || !two_step_merge_ready { ButtonVariant::Outline } else { theme::SECONDARY_BUTTON };
    let (sl_l, th_l) = (slug.clone(), tid.clone());
    let land_btn = (!needs_sp).then(|| {
        Button::new(land_label).variant(land_variant).control_size(ControlSize::Regular).disabled(!can_land).help(land_help)
            .on_press(move |s: &mut UiState| { s.queue.follow_all(&sl_l, &th_l); s.press_merge(&sl_l, &th_l, merge_target); })
            .build(k).press_scale(theme::motion::PRESS_SCALE).label(land_a11y).key(format!("needs-land:{id_key}"))
    });
    let sign_push_btn = needs_sp.then(|| {
        let sp_help = if pr_busy { "Signing commits and pushing PR. The result shows here.".to_owned() }
            else if let Some(why) = &f.checks_wait { why.clone() }
            else if t.git.dirty { "The thread has uncommitted changes. Ask it to commit first.".to_owned() }
            else if conflict { "Resolve merge conflicts first. Open Details to ask the thread to rebase.".to_owned() }
            else if blocked { readiness::line(&facts.iter().filter(|x| x.tone == readiness::Tone::Blocks).cloned().collect::<Vec<_>>()) }
            else { "Sign commits, push with lease, and open or mark PR ready without merging".to_owned() };
        ready_sign_push_button(k, ctx, t, pr_progress, &sp_help, can_sign_push.then_some(sign_push_fill))
    });
    let open_pr_btn = show_open_pr.then(|| {
        let open_help = if pr_busy { "Working on it. The result shows here." } else if t.git.dirty { "The thread has uncommitted changes. Ask it to commit first." } else { "Push branch to origin and open a pull request on GitHub" };
        ready_open_pr_button(k, ctx, t, pr_progress, open_help, can_open_pr.then_some(open_pr_fill))
    });
    let primary_actions = row().gap(6.0).flex_wrap().center_y().shrink().min_w(0.0).child(review_btn).children(land_btn).children(sign_push_btn).children(open_pr_btn);
    row().key(format!("needs-ready-actions:{id_key}")).w_full().gap(6.0).flex_wrap().justify_between().center_y().child(primary_actions).child(ready_details_button(s, k, ctx, t))
}

/// One Ready to land card in the right rail: semantic icon tile, title, readiness facts line,
/// Review + Land actions (honoring hard Safeguards gates D1), progressive-disclosure Details
/// drawer with scroll-anchor stability, and After-chain hairline elbow indentation when held.
#[expect(clippy::too_many_arguments, reason = "card renders from independent context, thread, layout, and fill-budget inputs")]
fn ready_land_card(s: &UiState, k: &Kit, ctx: CardCtx<'_>, t: &ThreadMeta, now: i64, current: bool, depth: usize, allow_fill: &mut bool) -> El {
    let (p, id_key, suffix) = (ctx.project, ctx.id_key(&t.id), ctx.a11y_suffix());
    let tid = &t.id;
    let mut facts = super::board::facts_in(s, &p.slug, t);
    let f = ready_card_flags(s, p, t, &facts);
    if t.pr.is_none() {
        for fact in &mut facts {
            if fact.kind == readiness::Kind::Pr && fact.text == "never pushed" {
                if f.has(ReadyCardFlags::PRS_ON) { fact.text = "No PR yet".to_owned(); fact.tone = readiness::Tone::Warn; } else { fact.text = "Local only".to_owned(); }
            }
        }
    }
    let open = if ctx.all_mode {
        s.board.open_all.as_ref().is_some_and(|(sl, id)| sl == &p.slug && id == tid)
    } else {
        s.board.open.as_deref() == Some(tid.as_str())
    };
    let (head, state_label) = ready_card_head(s, k, ctx, t, &f, now, current);
    let actions = ready_card_actions(s, k, ctx, t, &f, &facts, current, allow_fill);
    let mut c = theme::lifted_card(k)
        .key(format!("needs-ready:{id_key}"))
        .role("group")
        .label(format!("{}, {}. {}{suffix}", t.title, state_label.unwrap_or(t.display_state().label()), readiness::line(&facts)))
        .px(14.0)
        .py(10.0)
        .gap(8.0)
        .children(ctx.stamp(k))
        .child(head)
        .child(super::board::facts_line(k, &facts, format!("needs-ready:{id_key}:facts")))
        .child(actions);
    if open {
        c = c.child(super::board::details(s, k, &p.slug, t, &facts, current));
    }
    let card = theme::motion::appear(pressable(k, mark(k, c, current), ctx, tid, current), theme::motion::CARD);
    if depth > 0 {
        let elbow = col().w(9.0).child(rune::el().w(1.0).h(24.0).fill(k.c.border_strong)).child(rune::el().w(9.0).h(1.0).fill(k.c.border_strong)).a11y_hidden();
        let gutter = row().key(format!("needs-ready-elbow:{id_key}")).w(HELD_INDENT * depth as f32).justify_end().child(elbow);
        return row().key(format!("needs-ready-indent:{id_key}")).w_full().items_start().child(gutter).child(card.grow(1.0).shrink().min_w(0.0));
    }
    card
}

/// `Open PR` button on a `Ready to land` card when Pull requests is enabled and no PR exists yet.
/// `enabled_fill`: `None` when disabled, `Some(true)` for Contrast fill, `Some(false)` for secondary.
fn ready_open_pr_button(k: &Kit, ctx: CardCtx<'_>, t: &ThreadMeta, pr_progress: Option<&PrProgress>, open_help: &str, enabled_fill: Option<bool>) -> El {
    let (id_key, suffix) = (ctx.id_key(&t.id), ctx.a11y_suffix());
    let open_label = match pr_progress {
        Some(PrProgress::Pushing) => "Pushing…",
        Some(PrProgress::Opening) => "Opening PR…",
        _ => "Open PR",
    };
    let variant = match enabled_fill {
        Some(true) => ButtonVariant::Contrast,
        Some(false) => theme::SECONDARY_BUTTON,
        None => ButtonVariant::Outline,
    };
    let (sl_o, th_o) = (ctx.slug().to_owned(), t.id.clone());
    Button::new(open_label)
        .variant(variant)
        .control_size(ControlSize::Regular)
        .disabled(enabled_fill.is_none())
        .help(open_help)
        .on_press(move |s: &mut UiState| {
            s.queue.follow_all(&sl_o, &th_o);
            s.press_open_pr(&sl_o, &th_o);
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .label(format!("Open PR for {}{suffix}", t.title))
        .key(format!("needs-open-pr:{id_key}"))
}

/// `Sign & push PR` button on a `Ready to land` card in two-step PR landing mode.
/// `enabled_fill`: `None` when disabled, `Some(true)` for Contrast fill, `Some(false)` for secondary.
fn ready_sign_push_button(k: &Kit, ctx: CardCtx<'_>, t: &ThreadMeta, pr_progress: Option<&PrProgress>, help: &str, enabled_fill: Option<bool>) -> El {
    let (id_key, suffix) = (ctx.id_key(&t.id), ctx.a11y_suffix());
    let label = match pr_progress {
        Some(PrProgress::Signing { count }) if *count > 0 => format!("Signing {}…", loom_core::words::plural(*count, "commit")),
        Some(PrProgress::Signing { .. }) => "Signing…".to_owned(),
        Some(PrProgress::Pushing) => "Pushing…".to_owned(),
        Some(PrProgress::Opening) => "Opening PR…".to_owned(),
        _ => "Sign & push PR".to_owned(),
    };
    let variant = match enabled_fill {
        Some(true) => ButtonVariant::Contrast,
        Some(false) => theme::SECONDARY_BUTTON,
        None => ButtonVariant::Outline,
    };
    let (sl, th) = (ctx.slug().to_owned(), t.id.clone());
    Button::new(label)
        .variant(variant)
        .control_size(ControlSize::Regular)
        .disabled(enabled_fill.is_none())
        .help(help)
        .on_press(move |s: &mut UiState| {
            s.queue.follow_all(&sl, &th);
            s.press_sign_and_push_pr(&sl, &th);
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .label(format!("Sign & push PR for {}{suffix}", t.title))
        .key(format!("needs-sign-push-pr:{id_key}"))
}

fn push_base_actions(k: &Kit, p: &Project, v: &ProjectView, a: &loom_core::git::BaseAhead, multi: bool, allow_fill: &mut bool) -> El {
    let pushing = v.push_base == crate::state::PushBaseState::InFlight;
    let err = v.push_base_error.as_ref().filter(|(rn, _)| rn == &a.repo);
    let fill = err.is_none() && a.behind == 0 && !pushing && *allow_fill;
    if fill { *allow_fill = false; }
    let btn_label = if pushing { "Pushing…".to_owned() } else if err.is_some() { "Retry push".to_owned() } else { format!("Push {}", a.base) };
    let a11y_label = if multi { format!("Push {} for {}", a.base, a.repo) } else { format!("Push {} to origin", a.base) };
    let (sl, rn) = (p.slug.clone(), a.repo.clone());
    let push_btn = Button::new(btn_label)
        .variant(if fill { ButtonVariant::Contrast } else { ButtonVariant::Outline })
        .control_size(ControlSize::Regular)
        .disabled(pushing)
        .help(format!("Push local {} to origin/{} (fast-forward only, never force-pushes)", a.base, a.base))
        .on_press(move |s: &mut UiState| s.press_push_base(&sl, Some(rn.clone())))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .label(a11y_label)
        .key(format!("needs-push-base-btn:{}", a.repo));
    let move_elig = a.move_to_origin.as_ref().filter(|e| e.eligible);
    let confirming_move = v.move_base_confirm.as_deref() == Some(a.repo.as_str());
    let mut actions = row().w_full().gap(6.0).flex_wrap().center_y().child(push_btn);
    if move_elig.is_some() && !confirming_move {
        let (sl_m, rn_m) = (p.slug.clone(), a.repo.clone());
        let move_btn = Button::new(format!("Move {} to origin…", a.base))
            .variant(ButtonVariant::Outline)
            .control_size(ControlSize::Regular)
            .help(format!("All 4 safety checks passed: move local {} to origin/{} with a backup ref for Undo", a.base, a.base))
            .on_press(move |s: &mut UiState| { s.views.entry(sl_m.clone()).or_default().move_base_confirm = Some(rn_m.clone()); })
            .build(k)
            .press_scale(theme::motion::PRESS_SCALE)
            .label(format!("Move {} to origin for {}", a.base, a.repo))
            .key(format!("needs-move-base-btn:{}", a.repo));
        actions = actions.child(move_btn);
    }
    actions
}

/// Compact lifted card in the right rail when local `<base>` is ahead of `origin/<base>` (for
/// example right after a local merge), offering a fast-forward-only `Push <base>` action.
fn push_base_card(k: &Kit, p: &Project, v: &ProjectView, a: &loom_core::git::BaseAhead, multi: bool, allow_fill: &mut bool) -> El {
    let err = v.push_base_error.as_ref().filter(|(rn, _)| rn == &a.repo).map(|(_, m)| m.as_str());
    let ink = if err.is_some() { k.c.danger.icon } else { k.c.warning.icon };
    let title = if multi { format!("Local {} ahead · {}", a.base, a.repo) } else { format!("Local {} ahead", a.base) };
    let detail = if let Some(err_msg) = err {
        err_msg.to_owned()
    } else if a.behind > 0 {
        format!("{} local, {} remote · run `git pull --rebase origin {}` before pushing", words::number(a.ahead), words::number(a.behind), a.base)
    } else {
        format!("{} ahead of origin/{} · nothing pushed", words::plural(a.ahead, "commit"), a.base)
    };
    let head = row()
        .w_full()
        .gap(10.0)
        .items_start()
        .child(theme::state_tile(k, &theme::WARN, ink))
        .child(
            col().grow(1.0).shrink().min_w(0.0).gap(2.0)
                .child(text(title.clone()).font(k.ty.ui_medium).color(k.c.text_base).wrap_anywhere().w_full().min_w(0.0))
                .child(text(detail.clone()).font(k.ty.caption()).color(if err.is_some() { k.c.danger.icon } else { k.c.text_muted }).wrap_anywhere().w_full().min_w(0.0)),
        );
    let mut card = theme::lifted_card(k).key(format!("needs-push-base:{}", a.repo)).role("group").label(format!("{title}. {detail}"))
        .min_w(0.0).clip_rounded(k.radius.lg).px(14.0).py(10.0).gap(8.0)
        .child(head)
        .child(push_base_actions(k, p, v, a, multi, allow_fill));
    let confirming_move = v.move_base_confirm.as_deref() == Some(a.repo.as_str());
    if let Some(elig) = a.move_to_origin.as_ref().filter(|e| e.eligible && confirming_move) {
        card = card.child(move_base_confirm_well(k, &p.slug, a, elig));
    }
    theme::motion::appear(card, theme::motion::CARD)
}

fn move_base_confirm_well(k: &Kit, slug: &str, a: &loom_core::git::BaseAhead, elig: &loom_core::git::MoveBaseEligibility) -> El {
    let from_s = &elig.local_oid[..elig.local_oid.len().min(7)];
    let to_s = &elig.remote_oid[..elig.remote_oid.len().min(7)];
    let (sl_c, sl_ok, rn_ok) = (slug.to_owned(), slug.to_owned(), a.repo.clone());
    let (el_ok, er_ok) = (elig.local_oid.clone(), elig.remote_oid.clone());
    col()
        .key(format!("needs-move-base-confirm:{}", a.repo))
        .w_full()
        .padding(8.0)
        .gap(6.0)
        .radius(k.radius.md)
        .fill(k.c.layer_02.alpha(0.55))
        .border(1.0, k.c.border_weak)
        .child(text(format!("All 4 safety checks passed. Moves local {} ({from_s}) to origin/{} ({to_s}) and saves a backup ref for Undo.", a.base, a.base)).font(k.ty.small).color(k.c.text_base).wrap_anywhere().w_full().min_w(0.0))
        .child(
            row().w_full().gap(6.0).flex_wrap().center_y().justify_end()
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Regular)
                        .on_press(move |s: &mut UiState| {
                            if let Some(v) = s.views.get_mut(&sl_c) {
                                v.move_base_confirm = None;
                            }
                        })
                        .build(k)
                        .press_scale(theme::motion::PRESS_SCALE)
                        .key(format!("needs-move-base-cancel:{}", a.repo)),
                )
                .child(
                    Button::new(format!("Move {} to origin", a.base))
                        .variant(ButtonVariant::Contrast)
                        .control_size(ControlSize::Regular)
                        .on_press(move |s: &mut UiState| s.press_move_base_to_origin(&sl_ok, &rn_ok, &el_ok, &er_ok))
                        .build(k)
                        .press_scale(theme::motion::PRESS_SCALE)
                        .key(format!("needs-move-base-ok:{}", a.repo)),
                ),
        )
}

fn line_project_tag(k: &Kit, p: &Project, id_key: &str) -> El {
    let tc = crate::icons::tint_colors(loom_core::icons::resolve(&p.icon).color.id, k.dark);
    row().key(format!("needs-line:{id_key}:project")).gap(4.0).center_y().a11y_hidden()
        .child(rune::el().size(6.0, 6.0).radius(3.0).fill(tc.swatch))
        .child(text(p.name.clone()).font(k.ty.text_xsmall_medium).color(k.c.text_faint).nowrap())
}

/// One In progress row for a thread waiting on a peer's answer (`Slot::InProgressWaiting`):
/// chain icon in place of the state dot, middle-cut "Waiting on <peer>" subtitle, and inline
/// `Stop waiting` button so the user can move it straight to Ready to land with Undo.
fn waiting_line(k: &Kit, ctx: CardCtx<'_>, t: &ThreadMeta, words: String, ink: rune::Color, now: i64, current: bool) -> El {
    let (sl, tid, id_key, suffix) = (ctx.slug().to_owned(), t.id.clone(), ctx.id_key(&t.id), ctx.a11y_suffix());
    let slot = row()
        .size(20.0, 20.0)
        .center()
        .child(rune::icon(&theme::CHAIN, 14.0).color(ink).key(format!("needs-line:{id_key}:link")))
        .a11y_hidden();
    let title = trunc::thread_title(text(t.title.clone()).key(format!("needs-line:{id_key}:title")).font(k.ty.ui_medium).color(k.c.text_base), trunc::Mode::End(1), &t.title, &tid);
    let age = theme::tech(k, theme::age(now, t.updated)).key(format!("needs-line:{id_key}:age")).nowrap();
    let head = row().w_full().gap(8.0).center_y().child(title.grow(1.0).shrink().min_w(0.0)).child(age);
    let sub = trunc::middle(text(words.clone()).key(format!("needs-line:{id_key}:sub")).font(k.ty.text_xsmall).color(ink), words.clone());
    let (sl_stop, th_stop) = (sl.clone(), tid.clone());
    let stop = Button::new("Stop waiting")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .help("Land without the answer. Undo starts waiting again.")
        .on_press(move |s: &mut UiState| {
            let Some(on) = s.thread_in(&sl_stop, &th_stop).and_then(|t| {
                super::board::holds_in(s, &sl_stop, t).into_iter().find_map(|h| if let Hold::Waiting { on, .. } = h { Some(on) } else { None })
            }) else { return };
            super::board::stop_waiting_on_in(s, &sl_stop, &th_stop, &on);
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .label(format!("Stop waiting: {}{suffix}", t.title))
        .key(format!("needs-line:{id_key}:stop-waiting"));
    let sub_lead = if ctx.all_mode {
        row()
            .gap(5.0)
            .center_y()
            .min_w(0.0)
            .child(line_project_tag(k, ctx.project, &id_key))
            .child(theme::tech(k, "·").a11y_hidden())
            .child(sub.grow(1.0).shrink().min_w(0.0))
    } else {
        sub
    };
    let sub_row = row().w_full().gap(6.0).center_y().child(sub_lead.grow(1.0).shrink().min_w(0.0)).child(stop);
    let body = col().grow(1.0).shrink().min_w(0.0).gap(2.0).child(head).child(sub_row);
    let content = row().w_full().gap(10.0).center_y().child(slot).child(body);
    let r = k.interactive(col().w_full().px(theme::CARD_PAD).py(9.0).radius(k.radius.lg).role("button").label(format!("{}, {words}{suffix}", t.title)).focusable(true).focus_selected(current).child(content));
    let r = if current { selected(k, r, true) } else { k.elevate(r.fill(k.c.layer_01), &k.elevation.raised) };
    r.on_press(move |s: &mut UiState, tx: &mut Tx| open_thread_in(s, &sl, &tid, tx))
        .press_on_return()
        .key(format!("needs-line:{id_key}"))
}

/// A section heading row ("In progress", "Done") with its count at the trailing edge, the label
/// in its state's ink.
fn section_head(k: &Kit, key: &str, label: &str, n: usize, ink: rune::Color) -> El {
    col()
        .key(format!("needs-{key}"))
        .w_full()
        .pt(8.0)
        .role("group")
        .label(format!("{label}, {}", words::plural(n, "thread")))
        .child(section_label(k, label, ink).child(theme::tech(k, words::number(n))))
}

fn done_section_head(k: &Kit, n: usize, expanded: bool) -> El {
    let mut head = section_label(k, "Done", theme::state_color(k, DisplayState::Done)).child(theme::tech(k, words::number(n)));
    if expanded {
        head = head.child(
            Button::new("Show fewer").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular)
                .help("Collapse Done back to the 3 most recent threads").on_press(|s: &mut UiState, tx: &mut Tx| { tx.instant(); s.queue.done_all = false; })
                .build(k).press_scale(theme::motion::PRESS_SCALE).label("Show fewer done threads").key("needs-done-fewer"),
        );
    }
    col().key("needs-done").w_full().pt(8.0).role("group").label(format!("Done, {}", words::plural(n, "thread"))).child(head)
}

/// The Ready for review section heading row (`needs-ready-group` + `needs-ready-head`).
fn ready_head(k: &Kit, unheld: usize, held: usize, total: usize) -> El {
    let ready_ink = theme::state_color(k, DisplayState::ReadyForReview);
    let mut rhead = section_label(k, "Ready for review", ready_ink)
        .key("needs-ready-head")
        .child(theme::tech(k, words::number(unheld)).key("needs-ready-count"));
    if held > 0 {
        rhead = rhead.child(theme::tech(k, format!("+{} held", words::number(held))).key("needs-ready-held").nowrap());
    }
    col()
        .key("needs-ready-group")
        .w_full()
        .pt(8.0)
        .role("group")
        .label(format!("Ready for review, {}", words::plural(total, "thread")))
        .child(rhead)
}

/// Coordinator Land Queue & Overlap Map card (`needs-land-queue`).
/// Shown only when `v.land_queue.is_visible()` (`>= 2` open PRs or Land-ready threads; SG-1).
/// Renders thread titles only (never raw `t-NNNN` IDs; SG-3) and uses `DESIGN.md` semantic tokens
/// for Light and Dark mode parity (SG-2).
fn land_queue_card(s: &UiState, k: &Kit, p: &Project, v: &ProjectView) -> El {
    let plan = &v.land_queue;
    if !plan.is_visible() { return col(); }
    let has_overlaps = plan.has_overlaps();
    let tile_ink = if has_overlaps { k.c.warning.icon } else { k.c.success.icon };
    let tile_icon = if has_overlaps { &theme::BRANCH } else { &theme::CHECK };
    let subtitle = if has_overlaps {
        format!("{} · recommended landing order", words::plural(plan.clusters.len(), "overlap cluster"))
    } else {
        "No file overlaps · safe to land in any order".to_owned()
    };
    let head = row().w_full().gap(10.0).center_y().child(theme::state_tile(k, tile_icon, tile_ink)).child(
        col().grow(1.0).shrink().min_w(0.0).gap(1.0)
            .child(text("Land queue").font(k.ty.ui_medium).color(k.c.text_base).nowrap())
            .child(trunc::end(text(subtitle.clone()).font(k.ty.caption()).color(k.c.text_muted), subtitle)),
    );
    let mut card = theme::lifted_card(k)
        .key("needs-land-queue").role("group").label(format!("Land queue, {}", words::plural(plan.order.len(), "thread")))
        .px(14.0).py(10.0).gap(8.0).child(head);
    if has_overlaps {
        card = card.child(land_queue_toggle_row(k, p));
    }
    let mut list = col().key("needs-land-queue-list").w_full().gap(6.0);
    for entry in &plan.order {
        list = list.child(land_queue_entry_row(s, k, p, entry));
    }
    card = card.child(list);
    if has_overlaps {
        let files_label = if s.board.land_queue_files_open { "Hide shared files" } else { "Show shared files" };
        let btn = Button::new(files_label).variant(ButtonVariant::Ghost).control_size(ControlSize::Regular)
            .help("Toggle the list of modified files shared across overlapping pull requests")
            .on_press(|s: &mut UiState| { s.board.land_queue_files_open = !s.board.land_queue_files_open; })
            .build(k).press_scale(theme::motion::PRESS_SCALE).label(files_label).key("needs-land-queue-files-toggle");
        card = card.child(row().w_full().center_y().justify_between().child(btn).child(theme::tech(k, format!("{} shared", words::number(plan.total_shared_files()))).nowrap()));
    }
    theme::motion::appear(card, theme::motion::CARD)
}

fn land_queue_toggle_row(k: &Kit, p: &Project) -> El {
    let (slug, on) = (p.slug.clone(), p.land_in_order);
    let hint = "Auto-pilot waits to rebase until predecessor merges";
    row().key("needs-land-order-row").w_full().px(10.0).py(7.0).gap(8.0).center_y().radius(k.radius.md).fill(k.c.bg_base)
        .child(
            col().grow(1.0).shrink().min_w(0.0).gap(1.0)
                .child(text("Land in order").font(k.ty.text_xsmall_medium).color(k.c.text_base).nowrap())
                .child(trunc::end(text(hint).font(k.ty.small).color(k.c.text_faint), hint)),
        )
        .child(
            Switch::new(on).label("Land in order").hide_label()
                .on_toggle(move |s: &mut UiState| s.send(Command::UpdateProject { slug: slug.clone(), edit: ProjectEdit::LandInOrder(!on) }))
                .build(k)
                .help("Wait to rebase conflicting PRs under Auto-pilot (At Land) until the preceding overlapping PR merges. Merges remain user-gated.")
                .key("needs-land-order-toggle"),
        )
}

fn land_queue_entry_row(s: &UiState, k: &Kit, p: &Project, entry: &LandQueueEntry) -> El {
    let tid = entry.tid.clone();
    let (pill_ink, pill_bg) = if entry.wait_for_title.is_some() {
        (k.c.warning.icon, k.c.warning.icon.alpha(if k.dark { 0.16 } else { 0.12 }))
    } else if entry.cluster_id.is_some() {
        (k.c.success.icon, k.c.success.icon.alpha(if k.dark { 0.16 } else { 0.12 }))
    } else {
        (k.c.text_muted, k.c.hover)
    };
    let rank_badge = row().size(20.0, 20.0).center().radius(6.0).fill(pill_bg).a11y_hidden()
        .child(text(words::number(entry.rank)).font(theme::mono(k.ty.text_xsmall)).color(pill_ink).nowrap());
    let (meta_line, meta_ink) = match &entry.wait_for_title {
        Some(prev) if p.land_in_order => (format!("Rebase waits for {prev}"), k.c.warning.icon),
        Some(prev) => (format!("Overlaps {prev} · {}", words::plural(entry.shared_with_prev.len(), "shared file")), k.c.text_muted),
        None if entry.cluster_id.is_some() => (format!("Land first in cluster · {}", words::plural(entry.file_count, "file")), k.c.text_muted),
        None => (format!("Independent · {}", words::plural(entry.file_count, "file")), k.c.text_muted),
    };
    let mut body = col().grow(1.0).shrink().min_w(0.0).gap(2.0)
        .child(trunc::end(text(entry.title.clone()).font(k.ty.text_xsmall_medium).color(k.c.text_base), entry.title.clone()))
        .child(trunc::end(text(meta_line.clone()).font(k.ty.small).color(meta_ink), meta_line.clone()));
    if s.board.land_queue_files_open && !entry.shared_with_prev.is_empty() {
        let mut files_col = col().w_full().pt(2.0).gap(1.0);
        for path in entry.shared_with_prev.iter().take(4) {
            files_col = files_col.child(trunc::middle(text(path.clone()).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_faint), path.clone()));
        }
        if entry.shared_with_prev.len() > 4 {
            files_col = files_col.child(text(format!("+{} more", entry.shared_with_prev.len() - 4)).font(k.ty.small).color(k.c.text_faint).nowrap());
        }
        body = body.child(files_col);
    }
    row().key(format!("needs-land-queue-item:{}", entry.rank)).w_full().px(8.0).py(6.0).gap(8.0).items_start()
        .radius(k.radius.md).fill(k.c.bg_base).role("button")
        .label(format!("Rank {}: {}, {}", entry.rank, entry.title, meta_line))
        .help(format!("Open {}", entry.title)).focusable(true)
        .on_press(move |s: &mut UiState| s.open_thread(&tid))
        .child(rank_badge).child(body)
}

/// A queue section's label row ("Needs you", "In progress", "Done"): the label in `ink`, then
/// whatever the caller adds at the trailing edge (its count).
fn section_label(k: &Kit, label: &str, ink: rune::Color) -> El {
    row().w_full().px(4.0).gap(6.0).center_y().child(text(label.to_owned()).font(k.ty.text_xsmall_medium).color(ink)).child(spacer())
}

/// Fixed height of an In progress queue card (Hybrid A + B2: 8 pt top + 40 pt two-line body +
/// 16 pt bottom zone holding the pinned 3 pt inset pill bar at 0.0 pt CLS).
const IN_PROGRESS_CARD_H: f32 = 64.0;
const PROGRESS_BAR_H: f32 = 3.0;
const PROGRESS_BAR_BOTTOM: f32 = 7.0;
/// Exact text rail: `CARD_PAD (14)` + `dot slot (20)` + `gap (10)` = 44 pt.
const PROGRESS_BAR_LEFT: f32 = theme::CARD_PAD + 30.0;

/// One compact row as a lifted card: a 20 pt state slot, the title with its steps or age in Tech
/// at the trailing edge of its line, and one line of what it is doing (`sub`, with its own ink
/// when it is a cause such as a stall). The title names the
/// thread; its tooltip holds the id. Pressing it opens the thread. No press scale: rows are
/// pressed many times a day, and the press fill is the feedback. Single Focal Strand: neither
/// In progress nor Done rows carry a moving dot scope; In progress rows hold a fixed 64 pt height
/// and pin a static 3 pt inset pill bar on the text rail only when `TodoWrite` steps are known.
fn line_sub_el(k: &Kit, ctx: CardCtx<'_>, id_key: &str, t: &ThreadMeta, sub: String, sub_ink: Option<rune::Color>, autopilot_slug: Option<&str>) -> Option<El> {
    let sub = if sub.trim() == t.display_state().label() { String::new() } else { sub };
    let sub_core = if let Some(at) = t.state.retry().map(|r| r.at) {
        Some(row().key(format!("needs-line:{id_key}:sub")).gap(4.0).center_y().child(text("Retries at").font(k.ty.text_xsmall).color(k.c.text_muted)).child(theme::tech(k, loom_core::clock::format_clock(at)).nowrap()))
    } else {
        (!sub.is_empty()).then(|| trunc::end(text(sub.clone()).key(format!("needs-line:{id_key}:sub")).font(k.ty.text_xsmall).color(sub_ink.unwrap_or(k.c.text_muted)), sub))
    };
    let sub_with_tag = if ctx.all_mode {
        let tag = line_project_tag(k, ctx.project, id_key);
        Some(match sub_core {
            Some(s_el) => row().gap(5.0).center_y().min_w(0.0).child(tag).child(theme::tech(k, "·").a11y_hidden()).child(s_el.grow(1.0).shrink().min_w(0.0)),
            None => tag,
        })
    } else {
        sub_core
    };
    let pause_btn = autopilot_slug.map(|slug| {
        let (sl, th, title, prev) = (slug.to_owned(), t.id.clone(), t.title.clone(), t.autopilot);
        Button::new("Turn off")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .help("Turn off Auto-pilot for this thread (Undo puts it back)")
            .on_press(move |s: &mut UiState| {
                s.queue.follow_all(&sl, &th);
                s.send(Command::SetThreadAutopilot { slug: sl.clone(), tid: th.clone(), autopilot: Some(false) });
                s.toast_undo(format!("Turned off Auto-pilot for {title}"), Command::SetThreadAutopilot { slug: sl.clone(), tid: th.clone(), autopilot: prev });
            })
            .build(k)
            .press_scale(theme::motion::PRESS_SCALE)
            .label(format!("Turn off Auto-pilot for {}", t.title))
            .key(format!("needs-line:{id_key}:pause-autopilot"))
            .group_opacity(0.0, 1.0)
    });
    match (sub_with_tag, pause_btn) {
        (Some(s_el), Some(p_btn)) => Some(row().w_full().gap(6.0).center_y().child(s_el.grow(1.0).shrink().min_w(0.0)).child(p_btn)),
        (None, Some(p_btn)) => Some(row().w_full().gap(6.0).center_y().child(spacer()).child(p_btn)),
        (Some(s_el), None) => Some(s_el),
        (None, None) => None,
    }
}

fn line_progress_bar(k: &Kit, id_key: &str, g: &loom_core::steps::Glance, fill: rune::Color) -> El {
    let ratio = (g.done as f32 / g.total as f32).clamp(0.0, 1.0);
    let track = k.c.text_base.alpha(0.10);
    rune::canvas_with(move |size, _| {
        let mut shape = rune::Shape::with_capacity(2);
        if size[0] <= 0.0 || size[1] <= 0.0 { return shape; }
        let r = size[1] / 2.0;
        shape = shape.rounded_rect([0.0, 0.0, size[0], size[1]], r, track);
        let fill_w = (size[0] * ratio).clamp(0.0, size[0]);
        if fill_w > 0.0 { shape = shape.rounded_rect([0.0, 0.0, fill_w, size[1]], r.min(fill_w / 2.0), fill); }
        shape
    })
    .key(format!("needs-line:{id_key}:progress"))
    .h(PROGRESS_BAR_H)
    .pin(Some(PROGRESS_BAR_LEFT), None, Some(theme::CARD_PAD), Some(PROGRESS_BAR_BOTTOM))
    .inert()
    .a11y_hidden()
}

fn line(k: &Kit, ctx: CardCtx<'_>, t: &ThreadMeta, (sub, sub_ink): (String, Option<rune::Color>), now: i64, current: bool, (glance, ap_active): (Option<&loom_core::steps::Glance>, bool)) -> El {
    let (sl, tid, id_key, suffix) = (ctx.slug().to_owned(), t.id.clone(), ctx.id_key(&t.id), ctx.a11y_suffix());
    let autopilot_slug = ap_active.then_some(ctx.slug());
    let in_prog = rank(t) == Rank::InProgress || autopilot_slug.is_some();
    let ink = if in_prog { k.c.text_base } else { k.c.text_muted };
    let dot_ink = if autopilot_slug.is_some() && t.autopilot_state.stage.is_active() { theme::state_color(k, DisplayState::Working) } else { theme::state_pill(k, t).1 };
    let slot = row().size(20.0, 20.0).center().child(theme::dot(dot_ink)).a11y_hidden();
    let title = trunc::thread_title(text(t.title.clone()).key(format!("needs-line:{id_key}:title")).font(k.ty.ui_medium).color(ink), trunc::Mode::End(1), &t.title, &tid);
    let sub_el = line_sub_el(k, ctx, &id_key, t, sub, sub_ink, autopilot_slug);
    let trail = match glance {
        Some(g) => theme::tech(k, g.count()).key(format!("needs-line:{id_key}:steps")).nowrap(),
        None => theme::tech(k, theme::age(now, t.updated)).key(format!("needs-line:{id_key}:age")).nowrap(),
    };
    let head = row().w_full().gap(8.0).center_y().child(title.grow(1.0).shrink().min_w(0.0)).child(trail);
    let content = row().w_full().gap(10.0).center_y().child(slot).child(col().grow(1.0).shrink().min_w(0.0).gap(if in_prog { 1.0 } else { 2.0 }).child(head).children(sub_el));
    let mut base_row = col()
        .w_full()
        .px(theme::CARD_PAD)
        .radius(k.radius.lg)
        .hover_group()
        .role("button")
        .label(format!("{}, {}{suffix}", t.title, t.display_state().label()))
        .focusable(true)
        .focus_selected(current)
        .child(content);
    base_row = if in_prog { base_row.h(IN_PROGRESS_CARD_H).pt(6.0).pb(18.0) } else { base_row.py(9.0) };
    if in_prog && let Some(g) = glance.filter(|g| g.total > 0) {
        base_row = base_row.child(line_progress_bar(k, &id_key, g, dot_ink));
    }
    let r = k.interactive(base_row);
    let r = if current { selected(k, r, true) } else { k.elevate(r.fill(k.c.layer_01), &k.elevation.raised) };
    r.on_press(move |s: &mut UiState, tx: &mut Tx| open_thread_in(s, &sl, &tid, tx)).press_on_return().key(format!("needs-line:{id_key}"))
}

/// The row you are on: calm selected tint (no static dotted strand bar).
fn selected(k: &Kit, r: El, current: bool) -> El {
    if current { r.fill(theme::selected_fill(k)) } else { r }
}

/// The Coordinator's own row at the top of the queue: selected while the conversation is in the
/// centre, and the way back to it while a thread is open.
fn coordinator_line(s: &UiState, k: &Kit, p: &Project) -> El {
    let current = s.screen != Screen::Review && s.open_thread.is_none();
    // Not the status sentence: it is said once, above the coordinator's composer.
    let c = s.effective(p).coordinator;
    let model = loom_engine::model_display(&c.provider, &c.model);
    let sub = format!("Project conversation · {model}");
    let ink = if current { k.c.text_accent } else { k.c.text_muted };
    let mut head = row().w_full().gap(8.0).center_y().child(rune::icon(&theme::HUB, 12.0).color(ink).a11y_hidden()).child(text("Coordinator").font(k.ty.ui_medium).color(k.c.text_base)).child(spacer());
    // "Viewing" or "New", else nothing: the toolbar path is the way back, and this row is the
    // conversation's place in the list.
    head = head.children(if current {
        Some(theme::faint(k, "Viewing").key("needs-coordinator-here"))
    } else if s.coordinator_unread() {
        // The coordinator wrote since you last looked: the same unread dot as the thread's path.
        Some(row().key("needs-coordinator-unread").gap(5.0).center_y().child(rune::el().size(7.0, 7.0).radius(3.5).fill(k.c.bg_accent).a11y_hidden()).child(text("New").font(k.ty.text_xsmall_medium).color(k.c.text_base)))
    } else {
        None
    });
    let sub_el = trunc::end(text(sub.clone()).key("needs-coordinator:sub").font(k.ty.text_xsmall).color(k.c.text_muted), sub).pl(20.0);
    let r = k.interactive(col().w_full().px(theme::CARD_PAD).py(8.0).gap(2.0).radius(k.radius.lg).role("button").label(if current { "Coordinator, open" } else if s.coordinator_unread() { "Back to the coordinator, new reply" } else { "Back to the coordinator" }).focusable(true).focus_selected(current).child(head).child(sub_el));
    let r = if current { selected(k, r, true) } else { k.elevate(r.fill(k.c.layer_01), &k.elevation.raised) };
    r.on_press(|s: &mut UiState, tx: &mut Tx| {
        tx.instant();
        s.cancel_comment();
        s.screen = Screen::Main;
        s.open_thread = None;
    })
    .press_on_return()
    .key("needs-coordinator")
}

fn card_primary_key(s: &UiState, tid: &str) -> String {
    if s.view().and_then(|v| v.stalls.get(tid)).and_then(|st| st.nudge()).is_some() { format!("needs-stall:{tid}:nudge") } else { format!("needs-open:{tid}") }
}

/// Jump keyboard focus directly to Needs-you card `tid` without opening the thread.
pub fn focus_card(s: &mut UiState, tx: &mut Tx, tid: &str) {
    tx.instant();
    if s.queue.narrow.get() { s.queue.overlay = true; } else if !s.inspector.is_open() { s.rail.opened(&mut s.inspector); }
    if let Some(held) = s.queue.hold.as_mut() && !held.iter().any(|x| x == tid) { held.push(tid.to_owned()); }
    let key = card_primary_key(s, tid);
    let scroll_key = queue_row_key_for_focus(s, &key);
    tx.focus_when_shown(key, true);
    tx.scroll_into_view(scroll_key);
}

#[cfg(test)]
mod tests {
    use super::{all_clear_summary, arrivals_and_departures, plain_error};

    #[test]
    fn all_clear_summary_reports_live_counts_or_all_quiet() {
        assert_eq!(all_clear_summary(1, 2, 4), "1 ready · 2 working");
        assert_eq!(all_clear_summary(2, 0, 5), "2 ready");
        assert_eq!(all_clear_summary(0, 3, 1), "3 working");
        assert_eq!(all_clear_summary(0, 0, 3), "3 done");
        assert_eq!(all_clear_summary(0, 0, 0), "All quiet");
    }

    #[test]
    fn arriving_and_leaving_cards_are_announced_by_name_or_count() {
        let c = |ids: &[(&str, &str)]| ids.iter().map(|(i, t)| (i.to_string(), t.to_string())).collect::<Vec<_>>();
        let (a, b, d) = (("t-0001", "Fix tests"), ("t-0002", "Add button"), ("t-0003", "Nightly evals"));
        assert!(arrivals_and_departures(&c(&[a, b]), &c(&[a, b])).is_empty(), "nothing changed, nothing said");
        assert_eq!(arrivals_and_departures(&c(&[a]), &c(&[a, b])), ["Needs you: Add button"]);
        assert_eq!(arrivals_and_departures(&c(&[a, b]), &c(&[a])), ["Add button no longer needs you"]);
        assert_eq!(arrivals_and_departures(&c(&[]), &c(&[a, b, d])), ["3 new items need you"]);
        assert_eq!(arrivals_and_departures(&c(&[a, b]), &c(&[d])), ["Needs you: Nightly evals", "2 items no longer need you"]);
    }

    #[test]
    fn an_api_error_names_the_thread_s_backend() {
        let (said, raw) = plain_error("API Error: 429 {\"type\":\"error\"}", "anthropic/claude-opus-5-5");
        assert_eq!(said, "anthropic hit a rate limit (error 429). Resume to try again.");
        assert!(raw.is_some());
        assert_eq!(plain_error("API Error: 529 {}", "opus").0, "The model was overloaded (error 529). Resume to try again.");
        assert_eq!(plain_error("Stopped by you", "google/gemini-4-argon"), ("Stopped by you".to_owned(), None));
        // pi's own wording, without claude's `API Error:` prefix.
        assert_eq!(plain_error("429 rate_limit_error: slow down", "anthropic/claude-opus-5-5").0, "anthropic hit a rate limit (error 429). Resume to try again.");
        assert_eq!(plain_error("Provider returned status 503 (Service Unavailable)", "google/gemini-4-argon").0, "google returned error 503. Resume to try again.");
        assert_eq!(plain_error("Read 4290 bytes", "opus"), ("Read 4290 bytes".to_owned(), None), "part of a longer number is not a status");
    }

    #[test]
    fn a_number_in_stderr_is_not_called_a_rate_limit() {
        // A process that exited with a compiler line, a port, a byte count or an issue number in its
        // last stderr line keeps its own words: none of them is a 429 or a 529.
        for reason in [
            "process exited (code 1) before the turn finished: src/main.rs:429:12: mismatched types",
            "process exited (code 1) before the turn finished: port 529 already in use",
            "process exited (code 1) before the turn finished: wrote 529 bytes before EOF",
            "process exited (code 0) before the turn finished: Warning: see issue #429",
            "process exited (code 0) before the turn finished: Warning: No project session found with id 'c68381cb-904e-499f-aa94-73b429ba0532'; creating a new session with that id.",
        ] {
            assert_eq!(plain_error(reason, "anthropic/claude-opus-5-5"), (reason.to_owned(), None), "{reason}");
        }
        // The SDK's own shape still reads as the status it is.
        assert_eq!(plain_error("529 status code (no body)", "anthropic/claude-opus-5-5").0, "anthropic was overloaded (error 529). Resume to try again.");
        assert_eq!(plain_error("Gateway returned 503 Service Unavailable", "google/gemini-4-argon").0, "google returned error 503. Resume to try again.");
    }

    #[test]
    fn land_gate_disables_land_while_thread_is_working_or_safeguards_unsettled() {
        let mut s = crate::bridge::initial_state(crate::bridge::Boot { home: None, providers: None, hub: false });
        (crate::scenes::SCENES.iter().find(|(n, _)| *n == "board-ready").unwrap().1)(&mut s);
        let p = s.project().unwrap().clone();

        // t-0001: Ready with all safeguards verified -> Land enabled.
        let t1 = s.thread("t-0001").unwrap().clone();
        let f1 = crate::view::board::facts(&s, &t1);
        let (can, landing, _) = super::land_gate(&s, &p, &t1, &f1);
        assert!(can && !landing, "ready thread with verified safeguards can land");

        // While the queue holds the card under the pointer, asking the thread to fix/rebase moves
        // its state to Working/Queued or sets pending_prompt -> Land must disable immediately.
        let mut working = t1.clone();
        working.state = loom_core::model::ThreadState::Working;
        let (can, _, help) = super::land_gate(&s, &p, &working, &f1);
        assert!(!can && help.contains("working"), "working thread must disable Land: {help}");

        let mut queued = t1.clone();
        queued.state = loom_core::model::ThreadState::Queued { why: String::new() };
        let (can, _, _) = super::land_gate(&s, &p, &queued, &f1);
        assert!(!can, "queued thread must disable Land");

        let mut pending = t1.clone();
        pending.pending_prompt = true;
        let (can, _, _) = super::land_gate(&s, &p, &pending, &f1);
        assert!(!can, "thread with pending_prompt must disable Land");

        // t-0007: Unsettled safeguards -> hard gate D1 disables Land.
        let t7 = s.thread("t-0007").unwrap().clone();
        let f7 = crate::view::board::facts(&s, &t7);
        let (can, _, _) = super::land_gate(&s, &p, &t7, &f7);
        assert!(!can, "unsettled safeguards must disable Land");
    }
}
