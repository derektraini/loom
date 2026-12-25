//! The Plan tab: the project's living plan, drawn on the Shared Vertical Rail (`SHEET_PAD` 16 pt
//! / `CARD_PAD` 14 pt). Supports inline editable + Coordinator-refreshable Goal (with accept/discard
//! preview), two-line interactive To-do rows (real checkbox with Undo, linked thread dot + full
//! title on line 2, zero-CLS hover Discuss/Start/Open actions), quick-add, and collapsible Loose
//! threads recall (To do / Discuss / Won't do -> Decisions).

use crate::prose::{Body, Wrap};
use crate::state::{ProjectView, UiState};
use crate::theme;
use crate::trunc;
use loom_core::hub::Command;
use loom_core::plan::{Block, Mark, PlanOp, Section, Step};
use rune::{El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, TextArea, TextInput};
use std::borrow::Cow;
use std::rc::Rc;

/// Estimated row height in points for virtualizing the Plan tab (`plan`).
const PLAN_ROW_ESTIMATE: f32 = 56.0;

#[derive(Clone, Copy, Hash)]
enum CardSlice {
    Single,
    First,
    Middle,
    Last,
}

#[derive(Clone, Copy, Hash)]
enum FoldState {
    Open,
    Closed,
}

/// Lightweight descriptor for one row in the virtualized Plan tab (`plan`).
#[derive(Hash)]
enum PlanRow {
    EmptyLooseHead { fold: FoldState },
    EmptyLooseBody,
    SectionHead { sec_idx: usize, fold: FoldState },
    GoalCard { sec_idx: usize },
    LooseEmpty,
    LooseItem { sec_idx: usize, block_idx: usize, step_idx: usize, loose_idx: usize, mark: Option<Mark>, slice: CardSlice },
    Prose { sec_idx: usize, block_idx: usize },
    StepItem { sec_idx: usize, block_idx: usize, step_idx: usize, global_n: usize, mark: Option<Mark>, slice: CardSlice },
    QuickAdd { sec_idx: usize, block_idx: usize, slice: CardSlice },
    EmptyTodoCard { sec_idx: usize },
}

impl PlanRow {
    fn key(&self) -> Cow<'static, str> {
        match *self {
            PlanRow::EmptyLooseHead { .. } => Cow::Borrowed("plan-section:loose"),
            PlanRow::EmptyLooseBody | PlanRow::LooseEmpty => Cow::Borrowed("plan-loose:empty-row"),
            PlanRow::SectionHead { sec_idx, .. } => Cow::Owned(heading_key(sec_idx)),
            PlanRow::GoalCard { .. } => Cow::Borrowed("plan-goal-row"),
            PlanRow::LooseItem { loose_idx, .. } => {
                if loose_idx == 0 {
                    Cow::Borrowed("plan-loose:list")
                } else {
                    Cow::Owned(format!("plan-loose-row:{loose_idx}"))
                }
            }
            PlanRow::Prose { sec_idx, block_idx } => Cow::Owned(format!("plan-prose-row:{sec_idx}:{block_idx}")),
            PlanRow::StepItem { sec_idx, block_idx, step_idx, global_n, .. } => {
                if step_idx == 0 {
                    Cow::Owned(format!("plan-steps:{sec_idx}:{block_idx}"))
                } else {
                    Cow::Owned(format!("plan-step-row:{global_n}"))
                }
            }
            PlanRow::QuickAdd { sec_idx, block_idx, slice } => {
                if matches!(slice, CardSlice::Single) {
                    Cow::Owned(format!("plan-steps:{sec_idx}:{block_idx}"))
                } else {
                    Cow::Owned(format!("plan-quick-add-wrap:{sec_idx}:{block_idx}"))
                }
            }
            PlanRow::EmptyTodoCard { sec_idx } => Cow::Owned(format!("plan-steps:{sec_idx}:empty")),
        }
    }
}

fn card_slice_at(idx: usize, total: usize) -> CardSlice {
    match (idx == 0, idx + 1 >= total) {
        (true, true) => CardSlice::Single,
        (true, false) => CardSlice::First,
        (false, true) => CardSlice::Last,
        (false, false) => CardSlice::Middle,
    }
}

fn card_slice(k: &Kit, slice: CardSlice, inner: El) -> El {
    let r = k.radius.lg;
    let (corners, hairline) = match slice {
        CardSlice::Single => ([r, r, r, r], false),
        CardSlice::First => ([r, r, 0.0, 0.0], false),
        CardSlice::Middle => ([0.0, 0.0, 0.0, 0.0], true),
        CardSlice::Last => ([0.0, 0.0, r, r], true),
    };
    let mut c = col().w_full().fill(k.c.layer_01).corners(corners);
    if hairline {
        c = c.child(rune::hairline(k.c.border_weak));
    }
    c.child(inner)
}

/// The words above the plan: "3 of 5 done", or none for a plan with no steps.
pub fn progress_words(v: &ProjectView) -> Option<String> {
    let (done, total) = v.plan_doc.progress();
    (total > 0).then(|| format!("{done} of {total} done"))
}

/// The queue footer's way to the plan: "Plan 2/7", or "Plan".
pub fn footer_label(v: &ProjectView) -> String {
    match v.plan_doc.progress() {
        (_, 0) => "Plan".to_owned(),
        (d, n) => format!("Plan {d}/{n}"),
    }
}

/// What a finished thread got done, in plain words: the plan's step for it, else the first
/// sentence of its last report (links as words, no Markdown, no commit hashes). A thread it
/// mentions reads as its title.
pub fn outcome(v: &ProjectView, t: &loom_core::model::ThreadMeta) -> Option<String> {
    v.plan_outcomes
        .get(&t.id)
        .cloned()
        .or_else(|| loom_core::plan::first_sentence(&t.last_report.replace('\n', " ")))
        .map(|o| super::mention::with_titles(&v.threads, &o))
}

/// Optimistically apply a deterministic plan mutation locally (<100 ms UI feedback) while the Hub
/// persists and bumps `PlanMeta.revision`.
fn apply_optimistic_plan(s: &mut UiState, slug: &str, updated: String) {
    let now = s.now();
    if let Some(v) = s.views.get_mut(slug) {
        v.plan_doc = loom_core::plan::PlanDocument::parse(&updated);
        v.plan_outcomes = v.plan_doc.outcomes();
        v.plan = updated;
        v.plan_meta.updated_at = now;
        v.plan_meta.revision += 1;
    }
}

/// Pre-fill the Coordinator composer without auto-sending (Poka-yoke).
fn handoff_to_coordinator(s: &mut UiState, tx: &mut Tx, prompt: String) {
    s.overview_open = false;
    s.open_thread = None;
    s.plan_goal_mode = crate::state::PlanGoalMode::Viewing;
    s.draft = TextEdit::new(prompt);
    tx.focus("composer-input", false);
    s.toast("Pre-filled Coordinator composer (not sent)");
}

fn next_plan_op_id(s: &mut UiState) -> u64 {
    s.plan_op_seq = s.plan_op_seq.saturating_add(1);
    s.plan_op_seq
}

fn record_plan_undo(s: &mut UiState, msg: impl Into<String>, slug: &str, prev: String, op_id: u64) {
    s.plan_undo = Some(crate::state::PlanUndo { label: msg.into(), slug: slug.to_owned(), prev, op_id, confirmed_revision: None });
}

fn save_goal_edit(s: &mut UiState, slug: &str) {
    let next_goal = s.plan_goal_draft.text.trim().to_owned();
    if next_goal.is_empty() {
        return;
    }
    let prev = s.views.get(slug).map(|v| v.plan.clone()).unwrap_or_default();
    if let Some(updated) = loom_core::plan::set_goal(&prev, &next_goal) {
        let op_id = next_plan_op_id(s);
        apply_optimistic_plan(s, slug, updated);
        s.send(Command::Plan { slug: slug.to_owned(), op_id, op: PlanOp::EditGoal(next_goal) });
        record_plan_undo(s, "Goal updated", slug, prev, op_id);
    }
    s.plan_goal_mode = crate::state::PlanGoalMode::Viewing;
}

fn submit_quick_add(s: &mut UiState, slug: &str) {
    let clean = s.plan_quick_add.text.trim().to_owned();
    if clean.is_empty() {
        return;
    }
    let prev = s.views.get(slug).map(|v| v.plan.clone()).unwrap_or_default();
    if let Some(updated) = loom_core::plan::add_step(&prev, &clean) {
        apply_optimistic_plan(s, slug, updated);
        s.send(Command::Plan { slug: slug.to_owned(), op_id: 0, op: PlanOp::AddStep(clean) });
    }
    s.plan_quick_add = TextEdit::default();
}

fn plan_empty_state(k: &Kit) -> El {
    let ask = Button::new("Ask for a plan")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .on_press(|s: &mut UiState, tx: &mut Tx| {
            s.overview_open = false;
            s.open_thread = None;
            s.draft = TextEdit::new("Make a plan for this project: what done looks like, the steps, and any loose ideas we should track.");
            tx.focus("composer-input", false);
        });
    col()
        .key("plan-empty")
        .w_full()
        .grow(1.0)
        .center()
        .padding(24.0)
        .gap(8.0)
        .child(crate::dither::loom_illustration(96.0, 60.0, k.c.text_faint))
        .child(text("The coordinator keeps its plan here.").font(k.ty.ui).color(k.c.text_muted))
        .child(ask.build(k).press_scale(theme::motion::PRESS_SCALE).key("plan-ask"))
}

fn plan_undo_bar(s: &UiState, k: &Kit, slug: &str, pad: f32) -> Option<El> {
    let u = s.plan_undo.as_ref().filter(|u| u.slug == slug)?;
    let confirmed_rev = u.confirmed_revision?;
    let (sl_u, prev_u, msg) = (u.slug.clone(), u.prev.clone(), u.label.clone());
    let undo_btn = Button::new("Undo")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .on_press(move |s: &mut UiState| {
            apply_optimistic_plan(s, &sl_u, prev_u.clone());
            s.send(Command::Plan { slug: sl_u.clone(), op_id: 0, op: PlanOp::Restore { markdown: prev_u.clone(), expected_revision: confirmed_rev } });
            s.plan_undo = None;
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .label(format!("Undo: {msg}"))
        .key("plan-undo");
    let dismiss_btn = theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Dismiss")
        .row()
        .on_press(|s: &mut UiState| s.plan_undo = None)
        .build()
        .key("plan-undo-dismiss");
    Some(
        col().w_full().px(pad).pb(12.0).pt(6.0).child(
            row()
                .key("plan-undo-bar")
                .w_full()
                .px(theme::CARD_PAD)
                .py(8.0)
                .gap(8.0)
                .center_y()
                .radius(k.radius.md)
                .fill(k.c.layer_01)
                .border(1.0, k.c.border_strong)
                .child(text(msg).font(k.ty.ui).color(k.c.text_base).grow(1.0).shrink().min_w(0.0))
                .child(undo_btn)
                .child(dismiss_btn),
        ),
    )
}

fn collect_plan_rows(s: &UiState, v: &ProjectView, slug: &str, plan_marks: (&[Option<Mark>], bool)) -> Vec<PlanRow> {
    let has_loose_section = v.plan_doc.sections.iter().any(Section::is_loose_threads);
    let mut inserted_empty_loose = false;
    let mut rows: Vec<PlanRow> = Vec::with_capacity(v.plan_doc.sections.len() * 4);
    let mut step_n = 0;
    for i in 0..v.plan_doc.sections.len() {
        let sec = &v.plan_doc.sections[i];
        if !has_loose_section && !inserted_empty_loose && (sec.is_done() || sec.is_decisions()) {
            push_empty_loose_rows(s, slug, &mut rows);
            inserted_empty_loose = true;
        }
        push_section_rows(s, v, slug, i, plan_marks, &mut step_n, &mut rows);
    }
    if !has_loose_section && !inserted_empty_loose {
        push_empty_loose_rows(s, slug, &mut rows);
    }
    rows
}

pub fn tab(s: &UiState, k: &Kit, v: &ProjectView) -> El {
    let pad = super::overview::SHEET_PAD;
    let slug = s.current.clone().unwrap_or_default();
    if v.plan.trim().is_empty() {
        return plan_empty_state(k);
    }
    let baseline = s.plan_baseline.as_ref().filter(|(b, _)| *b == slug).and_then(|(_, seen)| seen.as_ref());
    let marks = loom_core::plan::marks(&v.plan_doc, baseline);
    let goal_changed = loom_core::plan::goal_changed(&v.plan_doc, baseline);
    let changes = marks.iter().filter(|m| m.is_some()).count() + usize::from(goal_changed);
    let mut top = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(text(progress_words(v).unwrap_or_else(|| "Plan".to_owned())).key("plan-progress").font(k.ty.ui_medium).color(k.c.text_base))
        .child(spacer());
    if let Some(line) = loom_core::plan::freshness(v.plan_meta, s.now(), changes) {
        top = top.child(trunc::end(theme::faint(k, line.clone()), line).key("plan-freshness").shrink());
    }
    let head = col().key("plan-head").w_full().px(pad).pb(12.0).gap(6.0).child(top);
    let rows = collect_plan_rows(s, v, &slug, (&marks, goal_changed));
    let row_count = rows.len();
    let rows_rc = Rc::new(rows);
    let (rows_k, rows_b) = (Rc::clone(&rows_rc), Rc::clone(&rows_rc));
    let (dark, slug_b) = (k.dark, slug.clone());
    let kit_cell: std::cell::OnceCell<Kit> = std::cell::OnceCell::new();
    let links_cell: std::cell::OnceCell<crate::prose::Links> = std::cell::OnceCell::new();
    let body = col()
        .key("plan")
        .w_full()
        .px(pad)
        .pb(20.0)
        .gap(0.0)
        .role("list")
        .growth(rune::GrowthSpec::default())
        .virtual_rows(
            row_count,
            PLAN_ROW_ESTIMATE,
            move |_s: &UiState, i: usize| rows_k[i].key(),
            move |s: &UiState, i: usize| {
                let k = kit_cell.get_or_init(|| theme::kit(dark));
                build_plan_row(s, k, &slug_b, &rows_b[i], i == 0, &links_cell)
            },
        )
        .virtual_rows_version((&slug, v.plan_meta.revision, &*rows_rc));
    let mut root = col()
        .key("plan-tab")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(head)
        .child(k.scroll_bar(col().key("plan-scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).child(body)));
    if let Some(bar) = plan_undo_bar(s, k, &slug, pad) {
        root = root.child(bar);
    }
    root
}

fn heading_key(i: usize) -> String {
    format!("plan-section:{i}")
}

/// Run every frame. A visit to the Plan tab reads what the user saw last once, as it begins, so
/// its marks stay until they leave; then it remembers what is on screen now (and again whenever
/// the plan changes while it shows). True when what the tab draws changed.
pub fn tick(s: &mut UiState) -> bool {
    let showing = showing(s);
    let Some(slug) = s.current.clone().filter(|_| showing) else {
        s.plan_baseline = None;
        s.plan_goal_mode = crate::state::PlanGoalMode::Viewing;
        s.plan_undo = None;
        return false;
    };
    let mut changed = false;
    if s.plan_baseline.as_ref().map(|(b, _)| b) != Some(&slug) {
        let seen = s.plan_seen.get(&slug).map(|keys| keys.iter().cloned().collect());
        s.plan_baseline = Some((slug.clone(), seen));
        changed = true;
    }
    if let Some(keys) = s.views.get(&slug).map(|v| v.plan_doc.seen_keys()).filter(|k| !k.is_empty())
        && s.plan_seen.get(&slug) != Some(&keys)
    {
        s.plan_seen.insert(slug, keys);
    }
    // "Updated 12 minutes ago" keeps time while the tab shows.
    let minute = s.now() / 60;
    if s.plan_minute != minute {
        s.plan_minute = minute;
        changed = true;
    }
    changed
}

/// Whether the Plan tab is on screen (the bridge wakes once a minute for its age line then).
pub fn showing(s: &UiState) -> bool {
    s.overview_open && s.tab == crate::state::OverviewTab::Plan
}

fn section_open(s: &UiState, slug: &str, heading: &str, default_folded: bool) -> bool {
    default_folded == s.plan_toggled.contains(&(slug.to_owned(), heading.to_owned()))
}

fn section_count_label(sec: &Section) -> Option<String> {
    if sec.is_goal() { return None; }
    if sec.is_loose_threads() { return Some(loom_core::words::number(sec.count().unwrap_or(0))); }
    let (planned, later) = sec.steps().fold((0usize, 0usize), |(p, l), st| if st.counts_in_progress() { (p + 1, l) } else { (p, l + 1) });
    if planned + later > 0 {
        return Some(if later > 0 { format!("{} · {} later", loom_core::words::number(planned), loom_core::words::number(later)) } else { loom_core::words::number(planned) });
    }
    sec.count().map(loom_core::words::number)
}

fn section_header_row(
    k: &Kit,
    slug: &str,
    head_key: String,
    h: &str,
    open: bool,
    count: Option<String>,
    trailing: Option<El>,
) -> El {
    let (sl, hd) = (slug.to_owned(), h.to_owned());
    let chevron = rune::icon(if open { &theme::CHEVRON_DOWN } else { &theme::CHEVRON }, 14.0).color(k.c.text_faint).a11y_hidden();
    let mut toggle = row()
        .key(head_key)
        .min_h(24.0)
        .gap(6.0)
        .center_y()
        .radius(k.radius.md)
        .role("button")
        .label(h.to_owned())
        .description(if open { "Expanded" } else { "Collapsed" })
        .help(format!("{} {h}", if open { "Fold" } else { "Show" }))
        .focusable(true)
        .child(chevron)
        .child(trunc::end(text(h.to_owned()).font(k.ty.ui_medium).color(k.c.text_base), h.to_owned()).shrink());
    if let Some(badge) = count {
        toggle = toggle.child(theme::tech(k, badge));
    }
    let toggle = k.interactive(toggle).on_press(move |s: &mut UiState| {
        let key = (sl.clone(), hd.clone());
        if !s.plan_toggled.remove(&key) {
            s.plan_toggled.insert(key);
        }
    });
    let mut r = row().w_full().min_h(24.0).gap(8.0).center_y().child(toggle).child(spacer());
    if let Some(extra) = trailing {
        r = r.child(extra);
    }
    r
}

fn push_empty_loose_rows(s: &UiState, slug: &str, rows: &mut Vec<PlanRow>) {
    let open = section_open(s, slug, "Loose threads", false);
    let fold = if open { FoldState::Open } else { FoldState::Closed };
    rows.push(PlanRow::EmptyLooseHead { fold });
    if open {
        rows.push(PlanRow::EmptyLooseBody);
    }
}

fn empty_loose_card(k: &Kit) -> El {
    col()
        .key("plan-loose:empty-row")
        .w_full()
        .pt(8.0)
        .child(
            theme::card(k)
                .key("plan-loose:empty")
                .px(theme::CARD_PAD)
                .py(12.0)
                .child(text("No open loose threads. Press Scan chat to recall ideas you mentioned earlier.").font(k.ty.ui).color(k.c.text_faint).wrap()),
        )
}

fn scan_loose_button(k: &Kit, slug: &str, scanning: bool) -> El {
    let sl = slug.to_owned();
    Button::new(if scanning { "Scanning…" } else { "Scan chat" })
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .disabled(scanning)
        .on_press(move |s: &mut UiState| s.send(Command::Plan { slug: sl.clone(), op_id: 0, op: PlanOp::ScanLooseThreads }))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .help("Scan recent Coordinator conversation for unacted-on ideas")
        .key("plan-scan-loose")
}

fn push_loose_section_rows(sec: &Section, sec_idx: usize, marks: &[Option<Mark>], step_n: &mut usize, rows: &mut Vec<PlanRow>) {
    let mut coords: Vec<(usize, usize)> = Vec::new();
    for (block_idx, block) in sec.blocks.iter().enumerate() {
        if let Block::Checklist(steps) = block {
            for step_idx in 0..steps.len() {
                coords.push((block_idx, step_idx));
            }
        }
    }
    if coords.is_empty() {
        rows.push(PlanRow::LooseEmpty);
        return;
    }
    let total = coords.len();
    for (loose_idx, (block_idx, step_idx)) in coords.into_iter().enumerate() {
        let mark = marks.get(*step_n).copied().flatten();
        *step_n += 1;
        rows.push(PlanRow::LooseItem { sec_idx, block_idx, step_idx, loose_idx, mark, slice: card_slice_at(loose_idx, total) });
    }
}

fn push_section_rows(s: &UiState, v: &ProjectView, slug: &str, sec_idx: usize, plan_marks: (&[Option<Mark>], bool), step_n: &mut usize, rows: &mut Vec<PlanRow>) {
    let (marks, goal_changed) = plan_marks;
    let Some(sec) = v.plan_doc.sections.get(sec_idx) else { return };
    let n_steps = sec.steps().count();
    let news = marks.get(*step_n..*step_n + n_steps).is_some_and(|m| m.iter().any(Option::is_some)) || (sec.is_goal() && goal_changed);
    let open = match &sec.heading {
        None => true,
        Some(_) if sec.is_goal() && (s.plan_goal_mode == crate::state::PlanGoalMode::Editing || v.plan_goal_proposal.is_some()) => true,
        Some(h) => section_open(s, slug, h, sec.folds_by_default() && !news),
    };
    if sec.heading.is_some() {
        rows.push(PlanRow::SectionHead { sec_idx, fold: if open { FoldState::Open } else { FoldState::Closed } });
    }
    if !open {
        *step_n += n_steps;
        return;
    }
    if sec.is_goal() {
        *step_n += n_steps;
        rows.push(PlanRow::GoalCard { sec_idx });
        return;
    }
    if sec.is_loose_threads() {
        push_loose_section_rows(sec, sec_idx, marks, step_n, rows);
        return;
    }
    let mut rendered_todo_card = false;
    for (block_idx, block) in sec.blocks.iter().enumerate() {
        match block {
            Block::Prose(_) => rows.push(PlanRow::Prose { sec_idx, block_idx }),
            Block::Checklist(steps) => {
                let has_quick_add = sec.is_todo() && !rendered_todo_card;
                let total = steps.len() + usize::from(has_quick_add);
                for j in 0..steps.len() {
                    let mark = marks.get(*step_n).copied().flatten();
                    *step_n += 1;
                    rows.push(PlanRow::StepItem { sec_idx, block_idx, step_idx: j, global_n: *step_n - 1, mark, slice: card_slice_at(j, total) });
                }
                if has_quick_add {
                    rows.push(PlanRow::QuickAdd { sec_idx, block_idx, slice: card_slice_at(steps.len(), total) });
                    rendered_todo_card = true;
                }
            }
        }
    }
    if sec.is_todo() && !rendered_todo_card {
        rows.push(PlanRow::EmptyTodoCard { sec_idx });
    }
}

fn section_head_el(s: &UiState, k: &Kit, slug: &str, sec_idx: usize, fold: FoldState, is_first: bool) -> El {
    let Some(v) = s.view() else { return col() };
    let Some(sec) = v.plan_doc.sections.get(sec_idx) else { return col() };
    let Some(h) = &sec.heading else { return col() };
    let open = matches!(fold, FoldState::Open);
    let trailing = if sec.is_goal() && s.plan_goal_mode != crate::state::PlanGoalMode::Editing {
        let goal_current = v.plan_doc.goal_text().unwrap_or_default();
        let (sl_edit, sl_ref) = (slug.to_owned(), slug.to_owned());
        let edit_btn = Button::new("Edit")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .on_press(move |s: &mut UiState, tx: &mut Tx| {
                s.plan_goal_draft = TextEdit::new(goal_current.clone());
                s.plan_goal_mode = crate::state::PlanGoalMode::Editing;
                s.plan_toggled.remove(&(sl_edit.clone(), "Goal".to_owned()));
                tx.focus("plan-goal-input", false);
            })
            .build(k)
            .press_scale(theme::motion::PRESS_SCALE)
            .help("Edit the project goal directly")
            .key("plan-goal-edit");
        let refresh_btn = Button::new(if v.plan_ops.goal_refreshing { "Refreshing…" } else { "Refresh" })
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .disabled(v.plan_ops.goal_refreshing)
            .on_press(move |s: &mut UiState| s.send(Command::Plan { slug: sl_ref.clone(), op_id: 0, op: PlanOp::RefreshGoal }))
            .build(k)
            .press_scale(theme::motion::PRESS_SCALE)
            .help("Ask Coordinator to propose an updated Goal for review")
            .key("plan-goal-refresh");
        Some(row().gap(4.0).center_y().child(edit_btn).child(refresh_btn))
    } else if sec.is_loose_threads() {
        Some(scan_loose_button(k, slug, v.plan_ops.scanning))
    } else {
        None
    };
    let count = section_count_label(sec);
    col()
        .key(heading_key(sec_idx))
        .w_full()
        .pt(if is_first { 0.0 } else { 16.0 })
        .child(section_header_row(k, slug, format!("plan-section:{sec_idx}:head"), h, open, count, trailing))
}

fn checklist_step_at(v: &ProjectView, sec_idx: usize, block_idx: usize, step_idx: usize) -> Option<&Step> {
    v.plan_doc.sections.get(sec_idx)?.blocks.get(block_idx).and_then(|b| match b {
        Block::Checklist(steps) => steps.get(step_idx),
        Block::Prose(_) => None,
    })
}

fn build_prose_row(s: &UiState, k: &Kit, v: &ProjectView, slug: &str, coords: (usize, usize, f32), links_cell: &std::cell::OnceCell<crate::prose::Links>) -> El {
    let (sec_idx, block_idx, pad_top) = coords;
    let Some(sec) = v.plan_doc.sections.get(sec_idx) else { return col() };
    let Some(Block::Prose(p)) = sec.blocks.get(block_idx) else { return col() };
    let links = links_cell.get_or_init(|| crate::prose::Links::project(s, slug));
    let target = super::openui::ActionTarget::ReadOnly;
    let inner = if sec.is_decisions() {
        theme::card(k)
            .key(format!("plan-prose:{sec_idx}:{block_idx}"))
            .px(theme::CARD_PAD)
            .py(10.0)
            .child(crate::prose::markdown(k, p, &format!("plan-prose:{sec_idx}:{block_idx}:md"), Wrap::Anywhere, Body::Settled, links, &target))
    } else {
        crate::prose::markdown(k, p, &format!("plan-prose:{sec_idx}:{block_idx}"), Wrap::Anywhere, Body::Settled, links, &target)
    };
    col().key(format!("plan-prose-row:{sec_idx}:{block_idx}")).w_full().pt(pad_top).child(inner)
}

fn build_plan_row(s: &UiState, k: &Kit, slug: &str, row_spec: &PlanRow, is_first: bool, links_cell: &std::cell::OnceCell<crate::prose::Links>) -> El {
    let Some(v) = s.view() else { return col() };
    let pad_top = if is_first { 0.0 } else { 8.0 };
    match *row_spec {
        PlanRow::EmptyLooseHead { fold } => {
            let scan_btn = scan_loose_button(k, slug, v.plan_ops.scanning);
            col()
                .key("plan-section:loose")
                .w_full()
                .pt(if is_first { 0.0 } else { 16.0 })
                .child(section_header_row(k, slug, "plan-section:loose:head".into(), "Loose threads", matches!(fold, FoldState::Open), Some("0".into()), Some(scan_btn)))
        }
        PlanRow::EmptyLooseBody | PlanRow::LooseEmpty => empty_loose_card(k),
        PlanRow::SectionHead { sec_idx, fold } => section_head_el(s, k, slug, sec_idx, fold, is_first),
        PlanRow::GoalCard { sec_idx } => match v.plan_doc.sections.get(sec_idx) {
            Some(sec) => col().key("plan-goal-row").w_full().pt(pad_top).child(goal_card(s, k, v, slug, sec_idx, sec)),
            None => col(),
        },
        PlanRow::LooseItem { sec_idx, block_idx, step_idx, loose_idx, mark, slice } => {
            let Some(st) = checklist_step_at(v, sec_idx, block_idx, step_idx) else { return col() };
            let el = card_slice(k, slice, loose_row(k, v, slug, st, mark, loose_idx));
            if loose_idx == 0 { col().key("plan-loose:list").w_full().pt(pad_top).child(el) } else { el.key(format!("plan-loose-row:{loose_idx}")) }
        }
        PlanRow::Prose { sec_idx, block_idx } => build_prose_row(s, k, v, slug, (sec_idx, block_idx, pad_top), links_cell),
        PlanRow::StepItem { sec_idx, block_idx, step_idx, global_n, mark, slice } => {
            let Some(st) = checklist_step_at(v, sec_idx, block_idx, step_idx) else { return col() };
            let el = card_slice(k, slice, step_row(k, v, slug, st, mark, global_n));
            if step_idx == 0 { col().key(format!("plan-steps:{sec_idx}:{block_idx}")).w_full().pt(pad_top).child(el) } else { el.key(format!("plan-step-row:{global_n}")) }
        }
        PlanRow::QuickAdd { sec_idx, block_idx, slice } => {
            let el = card_slice(k, slice, quick_add_row(s, k, slug));
            if matches!(slice, CardSlice::Single) { col().key(format!("plan-steps:{sec_idx}:{block_idx}")).w_full().pt(pad_top).child(el) } else { el.key(format!("plan-quick-add-wrap:{sec_idx}:{block_idx}")) }
        }
        PlanRow::EmptyTodoCard { sec_idx } => col().key(format!("plan-steps:{sec_idx}:empty")).w_full().pt(pad_top).child(
            theme::card(k)
                .role("list")
                .child(col().w_full().px(theme::CARD_PAD).py(12.0).child(text("All caught up. Add a task below or promote one from Loose threads.").font(k.ty.ui).color(k.c.text_faint).wrap()))
                .child(rune::hairline(k.c.border_weak))
                .child(quick_add_row(s, k, slug)),
        ),
    }
}

fn goal_card(s: &UiState, k: &Kit, v: &ProjectView, slug: &str, i: usize, sec: &Section) -> El {
    let mut card = theme::card(k).key("plan-goal-card").px(theme::CARD_PAD).py(12.0).gap(10.0);

    if s.plan_goal_mode == crate::state::PlanGoalMode::Editing {
        let sl_submit = slug.to_owned();
        let sl_save = slug.to_owned();
        let can_save = !s.plan_goal_draft.text.trim().is_empty();
        let editor = TextArea::new(&s.plan_goal_draft)
            .label("Project goal")
            .placeholder("What does done look like for this project?")
            .width(None)
            .auto_grow(2, 6)
            .on_edit(|s: &mut UiState| &mut s.plan_goal_draft)
            .on_key(move |s: &mut UiState, ev: &KeyEvent, _: &mut Tx| {
                if matches!(ev.key, Key::Escape) {
                    s.plan_goal_mode = crate::state::PlanGoalMode::Viewing;
                    return true;
                }
                if matches!(ev.key, Key::Enter) && (ev.mods.cmd || ev.mods.ctrl) {
                    save_goal_edit(s, &sl_submit);
                    return true;
                }
                false
            })
            .build(k)
            .key("plan-goal-input");
        let cancel = Button::new("Cancel")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .on_press(|s: &mut UiState| s.plan_goal_mode = crate::state::PlanGoalMode::Viewing)
            .build(k)
            .press_scale(theme::motion::PRESS_SCALE)
            .key("plan-goal-cancel");
        let save = Button::new("Save goal")
            .variant(ButtonVariant::Contrast)
            .control_size(ControlSize::Small)
            .disabled(!can_save)
            .on_press(move |s: &mut UiState| save_goal_edit(s, &sl_save))
            .build(k)
            .press_scale(theme::motion::PRESS_SCALE)
            .key("plan-goal-save");
        card = card.child(editor).child(row().w_full().gap(6.0).flex_wrap().center_y().child(theme::faint(k, "⌘↵ saves · Esc cancels")).child(spacer()).child(cancel).child(save));
    } else {
        let links = crate::prose::Links::project(s, slug);
        let target = super::openui::ActionTarget::ReadOnly;
        let mut had_prose = false;
        for (b, block) in sec.blocks.iter().enumerate() {
            if let Block::Prose(p) = block {
                had_prose = true;
                card = card.child(crate::prose::markdown(k, p, &format!("plan-prose:{i}:{b}"), Wrap::Anywhere, Body::Settled, &links, &target));
            }
        }
        if !had_prose {
            card = card.child(text("No goal written yet. Press Edit to set one.").font(k.ty.ui).color(k.c.text_faint));
        }
    }

    // Inline Refresh preview banner (never overwrites silently; hidden while manually editing so
    // at most one filled Contrast button is visible in the Goal region).
    if s.plan_goal_mode != crate::state::PlanGoalMode::Editing
        && let Some(proposal) = &v.plan_goal_proposal
    {
        card = card.child(goal_proposal_banner(k, slug, proposal));
    }

    card
}

fn goal_proposal_banner(k: &Kit, slug: &str, proposal: &str) -> El {
    let sl_discard = slug.to_owned();
    let sl_accept = slug.to_owned();
    let prop_accept = proposal.to_owned();
    let discard = Button::new("Discard")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .on_press(move |s: &mut UiState| {
            if let Some(v) = s.views.get_mut(&sl_discard) {
                v.plan_goal_proposal = None;
            }
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("plan-goal-discard");
    let accept = Button::new("Accept update")
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Small)
        .on_press(move |s: &mut UiState| {
            let prev = s.views.get(&sl_accept).map(|v| v.plan.clone()).unwrap_or_default();
            if let Some(updated) = loom_core::plan::set_goal(&prev, &prop_accept) {
                let op_id = next_plan_op_id(s);
                apply_optimistic_plan(s, &sl_accept, updated);
                s.send(Command::Plan { slug: sl_accept.clone(), op_id, op: PlanOp::EditGoal(prop_accept.clone()) });
                record_plan_undo(s, "Goal refreshed", &sl_accept, prev, op_id);
            }
            if let Some(v) = s.views.get_mut(&sl_accept) {
                v.plan_goal_proposal = None;
            }
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("plan-goal-accept");
    col()
        .key("plan-goal-proposal")
        .w_full()
        .padding(10.0)
        .gap(8.0)
        .radius(k.radius.md)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_strong)
        .child(text("Coordinator proposed refresh · review before replacing").font(k.ty.text_xsmall_medium).color(k.c.text_muted))
        .child(text(proposal.to_owned()).key("plan-goal-proposal-text").font(k.ty.ui).color(k.c.text_base).wrap())
        .child(row().w_full().gap(6.0).flex_wrap().center_y().child(spacer()).child(discard).child(accept))
}

fn quick_add_row(s: &UiState, k: &Kit, slug: &str) -> El {
    let sl = slug.to_owned();
    let input = TextInput::new(&s.plan_quick_add)
        .label("Add a to-do item")
        .placeholder("Add a to-do item and press Return…")
        .width(None)
        .on_edit(|s: &mut UiState| &mut s.plan_quick_add)
        .on_submit(move |s: &mut UiState, _: &mut Tx| submit_quick_add(s, &sl))
        .build(k)
        .grow(1.0)
        .shrink()
        .key("plan-quick-add");
    row().key("plan-quick-add-row").w_full().px(theme::CARD_PAD).py(8.0).gap(10.0).center_y().child(text("+").font(k.ty.ui_medium).color(k.c.text_faint).a11y_hidden()).child(input)
}

fn checkbox_button(k: &Kit, key: String, done: bool, step_text: &str, slug: &str, step_id: &str) -> El {
    let sl = slug.to_owned();
    let sid = step_id.to_owned();
    let mut box_el = row()
        .size(15.0, 15.0)
        .radius(4.0)
        .center()
        .border(1.5, if done { k.c.text_muted } else { k.c.border_strong });
    if done {
        box_el = box_el.fill(k.c.layer_02).child(rune::icon(&theme::CHECK, 10.0).color(k.c.text_base).a11y_hidden());
    }
    let btn = row()
        .key(key)
        .size(18.0, 20.0)
        .center()
        .radius(k.radius.sm)
        .role("checkbox")
        .label(if done { format!("Reopen {step_text}") } else { format!("Mark done: {step_text}") })
        .description(if done { "Checked" } else { "Unchecked" })
        .help(if done { "Reopen this step back to To do" } else { "Mark done / no longer needed (Undo available)" })
        .focusable(true)
        .child(box_el);
    k.interactive(btn).on_press(move |s: &mut UiState| {
        let prev = s.views.get(&sl).map(|v| v.plan.clone()).unwrap_or_default();
        if let Some(updated) = loom_core::plan::toggle_step(&prev, &sid) {
            let op_id = next_plan_op_id(s);
            apply_optimistic_plan(s, &sl, updated);
            s.send(Command::Plan { slug: sl.clone(), op_id, op: PlanOp::ToggleStep(sid.clone()) });
            let msg = if done { "Moved back to To do" } else { "Marked done" };
            record_plan_undo(s, msg, &sl, prev, op_id);
        }
    })
}

fn step_thread_line(k: &Kit, st: &Step, linked_thread: Option<&loom_core::model::ThreadMeta>, n: usize) -> Option<El> {
    if let Some(t) = linked_thread {
        let (label, ink) = theme::state_pill(k, t);
        let tid = t.id.clone();
        let d = t.display_state();
        let speaks = matches!(
            d,
            loom_core::model::DisplayState::Working | loom_core::model::DisplayState::WaitingOnYou | loom_core::model::DisplayState::Failed | loom_core::model::DisplayState::ReadyForReview
        );
        let help = super::mention::link_help(&t.title, d, &t.id);
        let mut chip = row()
            .key(format!("plan-step:{n}:thread"))
            .min_h(18.0)
            .gap(6.0)
            .center_y()
            .min_w(0.0)
            .shrink()
            .role("button")
            .label(format!("Open {}, {}", t.title, label))
            .help(help.clone())
            .focusable(true)
            .child(theme::dot(theme::state_color(k, d)))
            .child(trunc::cut_with_help(text(t.title.clone()).key(format!("plan-step:{n}:title")).font(k.ty.text_xsmall).color(k.c.text_muted), trunc::Mode::End(1), help).shrink().min_w(0.0));
        if speaks {
            chip = chip.child(text(label).key(format!("plan-step:{n}:state")).font(k.ty.text_xsmall_medium).color(ink).nowrap());
        }
        Some(k.interactive(chip.radius(k.radius.sm)).on_press(move |s: &mut UiState| {
            s.overview_open = false;
            s.open_thread(&tid);
        }))
    } else if !st.done && st.thread.is_some() {
        Some(text("Linked thread unavailable").font(k.ty.text_xsmall).color(k.c.text_faint))
    } else if !st.done {
        Some(text("Not started").font(k.ty.text_xsmall).color(k.c.text_faint))
    } else {
        None
    }
}

fn step_hover_actions(k: &Kit, slug: &str, st: &Step, words: &str, linked_thread: Option<&loom_core::model::ThreadMeta>, n: usize) -> El {
    let discuss_text = words.to_owned();
    let discuss = Button::new("Discuss")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .on_press(move |s: &mut UiState, tx: &mut Tx| {
            let prompt = format!("Let's talk through this plan item before acting:\n\"{discuss_text}\"\n\nWhat's the cleanest approach, and should we start a thread for it?");
            handoff_to_coordinator(s, tx, prompt);
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .label(format!("Discuss: {words}"))
        .help("Discuss with Coordinator (pre-fills composer, never auto-sends)")
        .key(format!("plan-step:{n}:discuss"));
    let second: Option<El> = if let Some(t) = linked_thread {
        let tid = t.id.clone();
        Some(
            Button::new("Open")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut UiState| {
                    s.overview_open = false;
                    s.open_thread(&tid);
                })
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .label(format!("Open thread: {}", t.title))
                .help(format!("Open linked thread {}", t.title))
                .key(format!("plan-step:{n}:open")),
        )
    } else if st.thread.is_none() {
        let (sl, sid) = (slug.to_owned(), st.id.clone());
        Some(
            Button::new("Start")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut UiState| s.send(Command::Plan { slug: sl.clone(), op_id: 0, op: PlanOp::StartStep(sid.clone()) }))
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .label(format!("Start: {words}"))
                .help("Start working on this task in a new thread")
                .key(format!("plan-step:{n}:start")),
        )
    } else {
        None
    };
    row().key(format!("plan-step:{n}:actions")).gap(4.0).center_y().group_opacity(0.0, 1.0).child(discuss).children(second)
}

fn step_row(k: &Kit, v: &ProjectView, slug: &str, st: &Step, mark: Option<Mark>, n: usize) -> El {
    let words = super::mention::with_titles(&v.threads, st.shown_text());
    let check = checkbox_button(k, format!("plan-step:{n}:check"), st.done, &words, slug, &st.id);
    let mut line1 = row()
        .w_full()
        .gap(8.0)
        .items_start()
        .child(text(words.clone()).key(format!("plan-step:{n}:text")).font(k.ty.ui).color(if st.done { k.c.text_muted } else { k.c.text_base }).wrap().grow(1.0).shrink().min_w(0.0));
    if let Some(m) = mark {
        line1 = line1.child(row().key(format!("plan-step:{n}:mark")).h(18.0).px(6.0).center_y().radius(4.0).border(1.0, k.c.border_strong).child(text(m.words()).font(k.ty.text_xsmall_medium).color(k.c.text_base).nowrap()));
    }
    if let Some(l) = &st.label {
        line1 = line1.child(row().h(20.0).center_y().child(theme::faint(k, l.clone()).key(format!("plan-step:{n}:label")).nowrap()));
    }
    let linked_thread = st.thread.as_ref().and_then(|tid| v.threads.iter().find(|t| &t.id == tid));
    let middle = col().grow(1.0).shrink().min_w(0.0).gap(4.0).child(line1).children(step_thread_line(k, st, linked_thread, n));
    let actions = (!st.done).then(|| step_hover_actions(k, slug, st, &words, linked_thread, n));
    row()
        .key(format!("plan-step:{n}"))
        .w_full()
        .px(theme::CARD_PAD)
        .py(10.0)
        .gap(10.0)
        .items_start()
        .hover_group()
        .role("listitem")
        .description(if st.done { "Done" } else { "To do" })
        .child(check)
        .child(middle)
        .children(actions)
}

fn loose_row_actions(k: &Kit, slug: &str, st: &Step, title: &str, idx: usize) -> El {
    let (sl_prom, sid_prom) = (slug.to_owned(), st.id.clone());
    let promote = Button::new("To do")
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Small)
        .on_press(move |s: &mut UiState| {
            let prev = s.views.get(&sl_prom).map(|v| v.plan.clone()).unwrap_or_default();
            if let Some(updated) = loom_core::plan::promote_loose_thread(&prev, &sid_prom) {
                let op_id = next_plan_op_id(s);
                apply_optimistic_plan(s, &sl_prom, updated);
                s.send(Command::Plan { slug: sl_prom.clone(), op_id, op: PlanOp::PromoteLooseThread(sid_prom.clone()) });
                record_plan_undo(s, "Promoted to To do", &sl_prom, prev, op_id);
            }
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .label(format!("Promote to To do: {title}"))
        .help("Move this loose thread into To do")
        .key(format!("plan-loose:{idx}:promote"));
    let (discuss_title, discuss_prov) = (title.to_owned(), st.provenance.clone());
    let discuss = Button::new("Discuss")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .on_press(move |s: &mut UiState, tx: &mut Tx| {
            let context = discuss_prov.as_ref().map(|p| format!(" ({p})")).unwrap_or_default();
            let prompt = format!("I want to revisit this loose thread we mentioned earlier:\n\"{discuss_title}\"{context}\n\nShould we promote this to To do, scope it, or decide against it?");
            handoff_to_coordinator(s, tx, prompt);
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .label(format!("Discuss loose thread: {title}"))
        .help("Discuss with Coordinator (pre-fills composer, never auto-sends)")
        .key(format!("plan-loose:{idx}:discuss"));
    let (sl_dis, sid_dis) = (slug.to_owned(), st.id.clone());
    let dismiss = Button::new("Won't do")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .on_press(move |s: &mut UiState| {
            let prev = s.views.get(&sl_dis).map(|v| v.plan.clone()).unwrap_or_default();
            if let Some(updated) = loom_core::plan::resolve_loose_thread(&prev, &sid_dis, None) {
                let op_id = next_plan_op_id(s);
                apply_optimistic_plan(s, &sl_dis, updated);
                s.send(Command::Plan { slug: sl_dis.clone(), op_id, op: PlanOp::ResolveLooseThread { step_id: sid_dis.clone(), reason: None } });
                record_plan_undo(s, "Closed as Won't do (saved to Decisions)", &sl_dis, prev, op_id);
            }
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .label(format!("Won't do: {title}"))
        .help("Close as Won't do and record in Decisions")
        .key(format!("plan-loose:{idx}:dismiss"));
    row().key(format!("plan-loose:{idx}:actions")).gap(4.0).center_y().group_opacity(0.0, 1.0).child(promote).child(discuss).child(dismiss)
}

fn loose_row(k: &Kit, v: &ProjectView, slug: &str, st: &Step, mark: Option<Mark>, idx: usize) -> El {
    let title = super::mention::with_titles(&v.threads, st.shown_text());
    let glyph = row().size(16.0, 20.0).center().a11y_hidden().child(rune::el().size(6.0, 6.0).radius(3.0).border(1.25, k.c.text_faint));
    let mut line1 = row().w_full().gap(8.0).items_start().child(text(title.clone()).key(format!("plan-loose:{idx}:text")).font(k.ty.ui).color(k.c.text_base).wrap().grow(1.0).shrink().min_w(0.0));
    if let Some(m) = mark {
        line1 = line1.child(row().key(format!("plan-loose:{idx}:mark")).h(18.0).px(6.0).center_y().radius(4.0).border(1.0, k.c.border_strong).child(text(m.words()).font(k.ty.text_xsmall_medium).color(k.c.text_base).nowrap()));
    }
    let mut middle = col().grow(1.0).shrink().min_w(0.0).gap(3.0).child(line1);
    if let Some(prov) = &st.provenance {
        middle = middle.child(text(prov.clone()).key(format!("plan-loose:{idx}:prov")).font(k.ty.text_xsmall).color(k.c.text_muted).wrap());
    }
    row()
        .key(format!("plan-loose:{idx}"))
        .w_full()
        .px(theme::CARD_PAD)
        .py(10.0)
        .gap(10.0)
        .items_start()
        .hover_group()
        .role("listitem")
        .description("Loose thread")
        .child(glyph)
        .child(middle)
        .child(loose_row_actions(k, slug, st, &title, idx))
}
