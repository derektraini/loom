//! Shared readiness, safeguard-tick, land-order, and inline-fix helpers used by the right rail's
//! `Ready to land` section (`view/queue.rs`), thread strip (`view/thread.rs`), safeguards UI
//! (`view/checks.rs`), Review (`view/review.rs`), and command palette (`view/palette.rs`).
//!
//! The centre-pane Coordinator board was retired in favor of Option A (t-0129): messages sit
//! directly above the composer (Jakob's Law), while the right rail hosts unfolded `In progress`
//! rows and the dedicated `Ready to land` section with progressive-disclosure details.

use crate::state::{Screen, UiState};
use crate::theme;
use crate::trunc;
use loom_core::checks::{Check, CheckPatch};
use loom_core::hub::{Command, SendMode, Target};
use loom_core::model::ThreadMeta;
use loom_core::readiness::{self, Fact, Hold, Slot, Tone};
use loom_core::words;
use rune::{El, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};
use std::collections::HashMap;

/// Ready to land cards shown in the right rail before "+N more".
pub const READY_SHOWN: usize = 3;

/// Shared readiness UI state: the one expanded Ready to land details drawer, pagination toggle,
/// and optimistic safeguard ticks not yet confirmed by the hub (never persisted).
#[derive(Clone, Debug, Default)]
pub struct BoardState {
    /// The one Ready to land thread whose progressive-disclosure Details drawer is open (`This project`).
    pub open: Option<String>,
    /// The one Ready to land `(slug, tid)` whose Details drawer is open in `All` mode.
    pub open_all: Option<(String, String)>,
    /// "+N more" was pressed: every Ready to land card shows.
    pub all: bool,
    /// Progressive disclosure for shared file paths inside the Land Queue card.
    pub land_queue_files_open: bool,
    /// Safeguard confirms/ticks not yet saved by the hub, keyed by `(slug, check_write_key)`:
    /// shown at once and cleared when the hub confirms or reports a write error.
    pub ticks: HashMap<(String, String), bool>,
}

impl BoardState {
    /// Another project came into view: its open details drawer and pagination do not apply.
    pub fn left_project(&mut self) {
        self.open = None;
        self.all = false;
        self.land_queue_files_open = false;
    }
}

/// A thread's safeguards as shown in project `slug`, overlaying any optimistic ticks not yet saved.
pub fn checks_shown_in(s: &UiState, slug: &str, tid: &str) -> Vec<Check> {
    s.checks_in(slug, tid)
        .iter()
        .map(|c| {
            let mut c = c.clone();
            let wk = loom_core::hub::check_write_key(tid, c.id);
            if let Some(done) = s.board.ticks.get(&(slug.to_owned(), wk)) {
                c.set_done(*done);
            }
            c
        })
        .collect()
}

/// A thread's safeguards as shown, overlaying any optimistic ticks not yet saved by the hub.
pub fn checks_shown(s: &UiState, tid: &str) -> Vec<Check> {
    let Some(slug) = s.current.as_deref() else { return Vec::new() };
    checks_shown_in(s, slug, tid)
}

/// Tick (or untick) a safeguard in project `slug` without changing `UiState::current`.
pub fn tick_in(s: &mut UiState, slug: &str, tid: &str, id: u64, done: bool) {
    let key = loom_core::hub::check_write_key(tid, id);
    let tk = (slug.to_owned(), key.clone());
    s.board.ticks.insert(tk.clone(), done);
    s.send(Command::UpdateCheck { slug: slug.to_owned(), tid: tid.to_owned(), id, patch: CheckPatch { done: Some(done), ..CheckPatch::default() } });
    if s.writes.error(&key).is_some() {
        s.board.ticks.remove(&tk);
    }
}

/// Tick (or untick) a safeguard: shows optimistically at once while the hub saves it. A save
/// failure reverts it and surfaces the error beside the row.
pub fn tick(s: &mut UiState, tid: &str, id: u64, done: bool) {
    let Some(slug) = s.current.clone() else { return };
    tick_in(s, &slug, tid, id, done);
}

fn comments_in<'a>(s: &'a UiState, slug: &str, tid: &str) -> &'a [loom_core::comments::DiffComment] {
    s.views.get(slug).and_then(|v| v.comments.get(tid)).map_or(&[], Vec::as_slice)
}

fn all_threads_in<'a>(s: &'a UiState, slug: &str) -> &'a [ThreadMeta] {
    s.views.get(slug).map_or(&[], |v| v.threads.as_slice())
}

/// What holds a thread's land in project `slug`.
pub fn holds_in(s: &UiState, slug: &str, t: &ThreadMeta) -> Vec<Hold> {
    readiness::holds(t, all_threads_in(s, slug))
}

/// What holds a thread's land (another thread lands first or must answer first).
pub fn holds(s: &UiState, t: &ThreadMeta) -> Vec<Hold> {
    let Some(slug) = s.current.as_deref() else { return Vec::new() };
    holds_in(s, slug, t)
}

/// Where a thread sits in Ready to land inside project `slug`.
pub fn slot_in(s: &UiState, slug: &str, t: &ThreadMeta) -> Slot {
    readiness::slot(t, &holds_in(s, slug, t))
}

/// Where a thread sits in Ready to land: the queue, sidebar, and Review agree.
pub fn slot(s: &UiState, t: &ThreadMeta) -> Slot {
    let Some(slug) = s.current.as_deref() else { return Slot::None };
    slot_in(s, slug, t)
}

/// A thread's readiness facts in project `slug`.
pub fn facts_in(s: &UiState, slug: &str, t: &ThreadMeta) -> Vec<Fact> {
    let checks = checks_shown_in(s, slug, &t.id);
    let open_comments = comments_in(s, slug, &t.id).iter().filter(|c| c.is_open()).count();
    let all = all_threads_in(s, slug);
    let (holds, unblocks) = (readiness::holds(t, all), readiness::unblocks(t, all));
    readiness::facts(readiness::Inputs::of(t, &checks, open_comments).with_links(&holds, &unblocks))
}

/// A thread's readiness facts, from what the app holds, with its holds first and what it unblocks.
pub fn facts(s: &UiState, t: &ThreadMeta) -> Vec<Fact> {
    let Some(slug) = s.current.as_deref() else { return Vec::new() };
    facts_in(s, slug, t)
}

/// Remove a thread's link on `on` in project `slug` without switching projects.
pub fn remove_link_in(s: &mut UiState, slug: &str, tid: &str, on: &str) {
    let Some(link) = s.thread_in(slug, tid).and_then(|t| t.after.iter().find(|l| l.on == on).cloned()) else { return };
    if let Some(t) = s.views.get_mut(slug).and_then(|v| v.threads.iter_mut().find(|t| t.id == tid)) {
        t.after.retain(|l| l.on != on);
    }
    if s.current.as_deref() == Some(slug) && s.queue.ready_hold.is_some() {
        s.queue.ready_hold = Some(ready_ids(s));
    }
    s.send(Command::RemoveLink { slug: slug.to_owned(), tid: tid.to_owned(), on: on.to_owned() });
    s.toast_undo("Link removed", Command::RestoreLink { slug: slug.to_owned(), tid: tid.to_owned(), link });
}

/// Remove a thread's link on `on`: updates at once, the hub saves it, and the toast's Undo puts
/// the exact link back.
pub fn remove_link(s: &mut UiState, tid: &str, on: &str) {
    let Some(slug) = s.current.clone() else { return };
    remove_link_in(s, &slug, tid, on);
}

/// Stop waiting on the first peer a waiting thread names: moves to Ready to land at once (even
/// while the pointer is in the queue, since this is your own press), the hub saves it, and the
/// toast's Undo puts the exact wait back.
pub fn stop_waiting(s: &mut UiState, tid: &str) {
    let Some(on) = s.thread(tid).and_then(|t| holds(s, t).into_iter().find_map(|h| if let Hold::Waiting { on, .. } = h { Some(on) } else { None })) else { return };
    stop_waiting_on(s, tid, &on);
}

/// Stop waiting on one peer in project `slug` without switching projects.
pub fn stop_waiting_on_in(s: &mut UiState, slug: &str, tid: &str, on: &str) {
    let Some(wait) = s.thread_in(slug, tid).and_then(|t| t.waits.iter().find(|w| w.on == on).cloned()) else { return };
    let title = s.thread_in(slug, on).map_or_else(|| wait.title.clone(), |p| p.title.clone());
    if let Some(t) = s.views.get_mut(slug).and_then(|v| v.threads.iter_mut().find(|t| t.id == tid)) {
        t.waits.retain(|w| w.on != on);
    }
    let still_waiting = s.thread_in(slug, tid).is_some_and(|t| slot_in(s, slug, t) == Slot::InProgressWaiting);
    if !still_waiting && s.current.as_deref() == Some(slug) {
        if let Some(hold) = s.queue.ready_hold.as_mut().filter(|h| !h.iter().any(|x| x == tid)) {
            hold.push(tid.to_owned());
        }
        if let Some(progress_hold) = s.queue.progress_hold.as_mut() {
            progress_hold.retain(|x| x != tid);
        }
    }
    s.send(Command::StopWaiting { slug: slug.to_owned(), tid: tid.to_owned(), on: on.to_owned() });
    s.toast_undo(format!("Stopped waiting on {title}"), Command::RestoreWait { slug: slug.to_owned(), tid: tid.to_owned(), wait });
}

/// Stop waiting on one peer (from the queue's In progress row, Ready details, or Review banner).
pub fn stop_waiting_on(s: &mut UiState, tid: &str, on: &str) {
    let Some(slug) = s.current.clone() else { return };
    stop_waiting_on_in(s, &slug, tid, on);
}

/// The facts as one line: those that block first in warning ink, the rest muted, both cut cleanly
/// through `trunc::end` (Truthful Cut Rule) so long blocking lists never clip mid-glyph in the
/// right rail.
pub fn facts_line(k: &Kit, facts: &[Fact], key: String) -> El {
    let (block, rest): (Vec<Fact>, Vec<Fact>) = facts.iter().cloned().partition(|f| f.tone == Tone::Blocks);
    let (block, rest) = (readiness::line(&block), readiness::line(&rest));
    let full = readiness::line(facts);
    let mut r = row().key(key).w_full().min_w(0.0).center_y().role("text").label(full.clone());
    if !block.is_empty() {
        let block_el = trunc::end(text(block.clone()).font(k.ty.caption()).color(k.c.warning.icon), full.clone()).shrink().min_w(0.0).a11y_hidden();
        r = r.child(block_el);
        if !rest.is_empty() {
            r = r.child(text(" · ").font(k.ty.caption()).color(k.c.text_faint).nowrap().a11y_hidden());
        }
    }
    if !rest.is_empty() {
        r = r.child(trunc::end(text(rest.clone()).font(k.ty.caption()).color(k.c.text_muted), rest).shrink().min_w(0.0).a11y_hidden());
    }
    r
}

/// The threads in Ready to land (held ones too), in land order: each prerequisite before the
/// threads held on it, otherwise by id (stable: changes only when a link does).
pub fn ready_ids(s: &UiState) -> Vec<String> {
    let Some(v) = s.view() else { return Vec::new() };
    let project_ap = s.project().is_some_and(|p| s.effective(p).autopilot);
    let rows: Vec<&ThreadMeta> = v
        .threads
        .iter()
        .filter(|t| {
            !super::model_deck::autopilot_needs_human(project_ap, t)
                && !super::model_deck::autopilot_hub_active(project_ap, t)
                && matches!(readiness::slot(t, &readiness::holds(t, &v.threads)), Slot::Ready | Slot::Held)
        })
        .collect();
    if v.land_queue.is_visible() {
        let rank_of: HashMap<&str, usize> = v.land_queue.order.iter().map(|e| (e.tid.as_str(), e.rank)).collect();
        return readiness::land_order_with(&rows, |tid| rank_of.get(tid).copied().unwrap_or(usize::MAX));
    }
    readiness::land_order(&rows)
}

/// Open Review for a thread (from the queue, thread strip, palette, or Shift+Cmd+D).
/// Switches projects first if needed and sets `open_thread` to the reviewed thread so Esc / Cmd+[
/// step back to that thread.
pub fn open_review(s: &mut UiState, slug: &str, tid: &str) {
    if s.current.as_deref() != Some(slug) {
        s.select_project(slug);
    }
    s.open_thread(tid);
    s.review = None;
    s.screen = Screen::Review;
    s.record_surface_open("review");
    s.send(Command::LoadReview { slug: slug.to_owned(), tid: tid.to_owned() });
}

/// A finding with its one fix: a warning icon, the wrapped words, and the action control(s).
fn finding(k: &Kit, key: String, words: String, ink: rune::Color, fix: Option<El>) -> El {
    let mut c = col()
        .key(key)
        .w_full()
        .gap(6.0)
        .child(
            row()
                .w_full()
                .gap(6.0)
                .items_start()
                .child(row().pt(1.0).child(rune::icon(&theme::WARN, 14.0).color(ink)).a11y_hidden())
                .child(text(words).font(k.ty.small).color(k.c.text_base).wrap().grow(1.0).shrink().min_w(0.0)),
        );
    if let Some(fix) = fix {
        c = c.child(row().w_full().pl(20.0).gap(6.0).flex_wrap().center_y().child(fix));
    }
    c
}

fn ask_button(k: &Kit, label: &str, a11y_label: String, key: String, press: impl Fn(&mut UiState) + 'static) -> El {
    Button::new(label.to_owned())
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Regular)
        .on_press(press)
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .label(a11y_label)
        .key(key)
}

fn ask_thread(s: &mut UiState, slug: &str, tid: &str, text: String, done: &str) {
    s.send(Command::Send { slug: slug.to_owned(), target: Target::Thread(tid.to_owned()), text, mode: SendMode::Now });
    let title = s.thread_in(slug, tid).map_or_else(|| tid.to_owned(), |t| t.title.clone());
    s.toast(format!("Asked {title} {done}"));
}

fn details_checks(s: &UiState, k: &Kit, slug: &str, t: &ThreadMeta, checks: &[Check], unsettled: &[Check], selected: bool) -> El {
    let tid = &t.id;
    let head_sha = t.git.head.as_deref();
    let count = super::checks::count_text(checks, head_sha);
    let head = if checks.is_empty() { "Safeguards".to_owned() } else { format!("Safeguards · {count}") };
    let mut head_row = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(text(head).key(format!("board-ready-details:{tid}:checks-head")).font(k.ty.text_xsmall_medium).color(k.c.text_muted))
        .child(spacer());
    if !unsettled.is_empty() {
        let (sl, th) = (slug.to_owned(), tid.clone());
        let msg = super::checks::ask_verify_message(unsettled, head_sha);
        head_row = head_row.child(
            ask_button(k, "Ask to verify", format!("Ask {} to verify safeguards", t.title), format!("board-ready:{tid}:ask-verify"), move |s: &mut UiState| {
                ask_thread(s, &sl, &th, msg.clone(), "to verify the safeguards");
            })
            .help(format!("Send the {} to this thread to verify with fresh evidence", words::plural(unsettled.len(), "unsettled safeguard"))),
        );
    }
    let mut box_el = col().w_full().gap(8.0).child(head_row);
    if checks.is_empty() {
        box_el = box_el.child(theme::faint(k, "No safeguards yet. Add them on Review.").key(format!("board-ready-details:{tid}:no-checks")));
    }
    for c in checks {
        box_el = box_el.child(super::checks::board_row_in(s, k, slug, tid, c, head_sha, selected));
        if let Some(why) = s.writes.error(&loom_core::hub::check_write_key(tid, c.id)) {
            let said = format!("Not saved: {why}");
            box_el = box_el.child(row().w_full().pl(24.0).child(text(said).key(format!("board-check:{tid}:{}:error", c.id)).font(k.ty.text_xsmall).color(k.c.danger.icon).wrap()));
        }
    }
    box_el
}

fn details_hold_row(s: &UiState, k: &Kit, slug: &str, t: &ThreadMeta, h: &Hold, in_stack: bool) -> Option<El> {
    let tid = &t.id;
    let on = h.on()?.to_owned();
    let p_title = s.thread_in(slug, &on).map_or_else(|| h.words(), |p| p.title.clone());
    let said = match h {
        Hold::Waiting { title, .. } => format!("Asked {title} a question. Lands after it answers."),
        Hold::After { title, .. } => {
            let stacked = t.after.iter().any(|l| l.on == on && l.source == loom_core::model::LinkSource::Base);
            if in_stack && stacked {
                format!("Branch starts from {title}'s branch.")
            } else if stacked {
                format!("Land {title} first. Its branch starts from {title}'s branch.")
            } else {
                format!("Land {title} first. This thread builds on it.")
            }
        }
        Hold::AfterGone { title, .. } => format!("{title} closed without landing, and this branch starts from it. Ask the thread to rebase, or remove the link."),
        Hold::Loop { .. } => "The land-order links make a loop. Remove one of them.".to_owned(),
    };
    let open_p = s.thread_in(slug, &on).is_some().then(|| {
        let (sl_o, o) = (slug.to_owned(), on.clone());
        Button::new(format!("Open {p_title}"))
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Regular)
            .on_press(move |s: &mut UiState, tx: &mut Tx| {
                tx.instant();
                if s.current.as_deref() != Some(sl_o.as_str()) {
                    s.select_project(&sl_o);
                }
                s.open_thread(&o);
            })
            .build(k)
            .press_scale(theme::motion::PRESS_SCALE)
            .label(format!("Open prerequisite {p_title} for {}", t.title))
            .key(format!("board-ready:{tid}:open-after"))
    });
    let (sl_rm, th, o) = (slug.to_owned(), tid.clone(), on);
    let remove = if matches!(h, Hold::Waiting { .. }) {
        ask_button(k, "Stop waiting", format!("Stop waiting on {p_title} for {}", t.title), format!("board-ready:{tid}:stop-waiting"), move |s: &mut UiState| stop_waiting_on_in(s, &sl_rm, &th, &o))
    } else {
        ask_button(k, "Remove link", format!("Remove link on {p_title} for {}", t.title), format!("board-ready:{tid}:remove-link"), move |s: &mut UiState| remove_link_in(s, &sl_rm, &th, &o))
    };
    Some(finding(k, format!("board-ready:{tid}:after"), said, k.c.warning.icon, Some(row().w_full().gap(6.0).flex_wrap().center_y().children(open_p).child(remove))))
}

fn details_comments_row(s: &UiState, k: &Kit, slug: &str, t: &ThreadMeta) -> El {
    let tid = &t.id;
    let all = comments_in(s, slug, tid);
    let unsent = loom_core::comments::unsent(all).len();
    let (sl, th) = (slug.to_owned(), tid.clone());
    let send = Button::new(if unsent > 0 { format!("Send comments ({unsent})") } else { "Send comments".to_owned() })
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Regular)
        .disabled(unsent == 0)
        .help(if unsent > 0 { "Post the open comments to this thread as one message of review feedback" } else { "Every open comment was sent already" })
        .on_press(move |s: &mut UiState| s.send(Command::Comment { slug: sl.clone(), tid: th.clone(), op: loom_core::comments::CommentOp::Send }))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .label(format!("Send comments to {}", t.title))
        .key(format!("board-ready:{tid}:send-comments"));
    let said = loom_core::comments::count_text(all);
    row()
        .key(format!("board-ready:{tid}:comments"))
        .w_full()
        .min_h(28.0)
        .gap(8.0)
        .center_y()
        .child(trunc::end(text(said.clone()).font(k.ty.small).color(k.c.text_base), said).grow(1.0).shrink().min_w(0.0))
        .child(spacer())
        .child(send)
}

fn details_fact_row(s: &UiState, k: &Kit, slug: &str, t: &ThreadMeta, f: &Fact) -> Option<El> {
    let tid = &t.id;
    let warn = k.c.warning.icon;
    let (sl, th) = (slug.to_owned(), tid.clone());
    match f.kind {
        readiness::Kind::Conflict => {
            let base = t.base().map(str::to_owned).unwrap_or_else(|| "main".into());
            let th_h = tid.clone();
            let fix = ask_button(k, "Ask thread to rebase", format!("Ask {} to rebase", t.title), format!("board-ready:{tid}:rebase"), move |s: &mut UiState| {
                s.send(Command::AskRebase { slug: sl.clone(), tid: th.clone() });
                let title = s.thread_in(&sl, &th).map_or_else(|| th.clone(), |t| t.title.clone());
                s.toast(format!("Asked {title} to rebase"));
            })
            .on_hover_change(move |s: &mut UiState, inside: bool, _: &mut Tx| s.set_tangle_hover(&th_h, inside));
            Some(finding(k, format!("board-ready:{tid}:conflict"), format!("Merging into {base} hit conflicts. Loom left {base} unchanged."), warn, Some(fix)))
        }
        readiness::Kind::Uncommitted => {
            let fix = ask_button(k, "Ask thread to fix", format!("Ask {} to commit uncommitted changes", t.title), format!("board-ready:{tid}:fix-uncommitted"), move |s: &mut UiState| {
                ask_thread(s, &sl, &th, "Your worktree has uncommitted changes. Commit the work that belongs on this branch, remove what does not, and report.".to_owned(), "to commit its changes");
            });
            Some(finding(k, format!("board-ready:{tid}:uncommitted"), "Uncommitted changes in the worktree".to_owned(), warn, Some(fix)))
        }
        readiness::Kind::SkippedTests => {
            let n = t.silenced_tests.len();
            let first = t.silenced_tests.first().cloned().unwrap_or_default();
            let more = if n > 1 { format!(" and {} more", words::number(n - 1)) } else { String::new() };
            let said = format!("{} skipped · {first}{more}", words::plural_with(n, "existing test", "existing tests"));
            let list = t.silenced_tests.join(", ");
            let fix = ask_button(k, "Ask thread to fix", format!("Ask {} to fix skipped tests", t.title), format!("board-ready:{tid}:fix-skipped"), move |s: &mut UiState| {
                ask_thread(s, &sl, &th, format!("You skipped existing tests or marked them as expected to fail: {list}. Make them run and pass again, or say why each one must stay skipped, then report."), "to fix the skipped tests");
            });
            Some(finding(k, format!("board-ready:{tid}:skipped"), said, warn, Some(fix)))
        }
        readiness::Kind::Comments => Some(details_comments_row(s, k, slug, t)),
        readiness::Kind::Commits
        | readiness::Kind::Pr
        | readiness::Kind::Review
        | readiness::Kind::Safeguards
        | readiness::Kind::After
        | readiness::Kind::Unblocks
        | readiness::Kind::Waiting => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LandCta { Active, Demoted }

#[derive(Clone, Copy, PartialEq, Eq)]
enum PushKind { Normal, Rewrite }

fn land_preview_actions(k: &Kit, slug: &str, t: &ThreadMeta, op: &loom_core::remote::RemoteOpRecord, push: PushKind, cta: LandCta) -> El {
    let tid = &t.id;
    let is_rewrite = push == PushKind::Rewrite;
    let (sl_a, id_a) = (slug.to_owned(), op.id.clone());
    let (sl_d, id_d) = (slug.to_owned(), op.id.clone());
    let mut act = row().w_full().gap(6.0).flex_wrap().center_y().child(spacer());
    if op.suggested {
        act = act.child(Button::new("Not now").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).help("Dismiss this Land suggestion and clear the sidebar indicator").on_press(move |s: &mut UiState| s.press_respond_remote(&sl_d, &id_d, false)).build(k).press_scale(theme::motion::PRESS_SCALE).label(format!("Not now for {}", t.title)).key(format!("board-ready:{tid}:not-now")));
    }
    let can = op.can_approve();
    let land_variant = if can && is_rewrite {
        ButtonVariant::Danger
    } else if can && cta == LandCta::Active {
        ButtonVariant::Contrast
    } else {
        ButtonVariant::Outline
    };
    let land_label = if is_rewrite { "Force push & Land" } else { "Land" };
    act.child(Button::new(land_label).variant(land_variant).control_size(ControlSize::Regular).disabled(!can).help(if can { "Sign, push pinned HEAD to origin, merge PR pinned to HEAD, and update local base" } else { "Blocked until all safeguards and PR checks pass" }).on_press(move |s: &mut UiState| s.press_respond_remote(&sl_a, &id_a, true)).build(k).press_scale(theme::motion::PRESS_SCALE).label(format!("Confirm Land for {}", t.title)).key(format!("board-ready:{tid}:confirm-land")))
}

fn land_preview_op(k: &Kit, slug: &str, t: &ThreadMeta, op: &loom_core::remote::RemoteOpRecord, mut lp: El, cta: LandCta) -> El {
    let tid = &t.id;
    let push = if op.relation == Some(loom_core::remote::PushRelation::Rewrite) { PushKind::Rewrite } else { PushKind::Normal };
    let will_push = matches!(op.relation, Some(loom_core::remote::PushRelation::New | loom_core::remote::PushRelation::FastForward));
    if let Some(reason) = &op.reason {
        lp = lp.child(text(format!("Coordinator: {reason}")).key(format!("board-ready:{tid}:land-reason")).font(k.ty.caption()).color(k.c.text_faint).wrap().w_full().min_w(0.0));
    }
    if push == PushKind::Rewrite {
        lp = lp.child(
            row()
                .w_full()
                .gap(6.0)
                .items_start()
                .child(theme::pill(k, "Force push", k.c.danger.icon))
                .child(text(format!("Rewrites branch on origin with lease ({} replaced).", words::plural(op.dropped_total, "commit"))).font(k.ty.caption()).color(k.c.danger.icon).wrap().grow(1.0).shrink().min_w(0.0)),
        );
    } else if will_push {
        lp = lp.child(text(format!("Push: {} to origin before merging", words::plural(op.added_total.max(1), "commit"))).font(k.ty.caption()).color(k.c.text_faint).wrap().w_full().min_w(0.0));
    }
    if op.unsigned_commits > 0 {
        lp = lp.child(text(format!("Sign: {} · your signer may ask at Land", words::plural(op.unsigned_commits, "unsigned commit"))).font(k.ty.caption()).color(k.c.text_faint).wrap().w_full().min_w(0.0));
    }
    if let Some(why) = &op.blocker {
        lp = lp.child(text(why.clone()).key(format!("board-ready:{tid}:land-blocker")).font(k.ty.caption()).color(k.c.warning.icon).wrap().w_full().min_w(0.0));
    }
    if op.status == loom_core::remote::RemoteOpStatus::Open {
        lp = lp.child(land_preview_actions(k, slug, t, op, push, cta));
    }
    lp
}

fn details_land_preview(s: &UiState, k: &Kit, slug: &str, t: &ThreadMeta, unsettled_empty: bool, cta: LandCta) -> El {
    let tid = &t.id;
    let latest_op = s.views.get(slug).and_then(|v| {
        v.remote_ops.iter().rev().find(|o| {
            o.thread.as_deref() == Some(tid.as_str())
                && o.op == loom_core::remote::RemoteOpKind::Land
                && matches!(o.status, loom_core::remote::RemoteOpStatus::Open | loom_core::remote::RemoteOpStatus::Running | loom_core::remote::RemoteOpStatus::Stale)
        })
    });
    let mut lp = col().key(format!("board-ready-land-preview:{tid}")).w_full().pt(6.0).gap(6.0).child(rune::el().w_full().h(1.0).fill(k.c.border_weak).a11y_hidden());
    let head_short = t.git.head.as_deref().map(|h| &h[..h.len().min(7)]).unwrap_or("—");
    let (sl_p, th_p) = (slug.to_owned(), tid.clone());
    let lp_title = row().gap(6.0).center_y().child(text("Land preview").font(k.ty.text_xsmall_medium).color(k.c.text_muted).nowrap()).child(theme::tech(k, format!("@{head_short}")).nowrap());
    let lp_trail = row().gap(6.0).center_y().child(theme::pill(k, "Irreversible", k.c.warning.icon)).child(Button::new("Refresh").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).help("Refresh remote pins and PR mergeability").on_press(move |s: &mut UiState| s.press_preview_land(&sl_p, &th_p)).build(k).press_scale(theme::motion::PRESS_SCALE).label(format!("Refresh Land preview for {}", t.title)).key(format!("board-ready:{tid}:refresh-preview")));
    lp = lp.child(row().w_full().gap(6.0).flex_wrap().justify_between().center_y().child(lp_title).child(lp_trail));
    if let Some(op) = latest_op {
        lp = land_preview_op(k, slug, t, op, lp, cta);
    }
    if let Some(pr) = t.pr.as_ref().filter(|p| p.state == loom_core::pr::PrState::Draft) {
        let can_ready = t.state.kind() == loom_core::model::StateKind::ReadyForReview && unsettled_empty;
        lp = lp.child(draft_mark_ready_row(k, slug, tid, pr.number, can_ready, cta));
    }
    lp
}

/// Progressive-disclosure readiness details drawer for a `Ready to land` card in the right rail:
/// read-only safeguard rows with evidence (inline `Confirm` on `Needs you` rows, `Ask to verify`
/// when unsettled), land-order hold controls (`Open`, `Remove link` / `Stop waiting`), and each
/// finding with its inline fix (`Ask thread to rebase`, `Ask thread to fix`, `Send comments (N)`).
pub(super) fn details(s: &UiState, k: &Kit, slug: &str, t: &ThreadMeta, facts: &[Fact], selected: bool) -> El {
    let tid = &t.id;
    let checks = checks_shown_in(s, slug, tid);
    let unsettled: Vec<Check> = loom_core::checks::unsettled(&checks, t.git.head.as_deref()).into_iter().cloned().collect();
    let mut well = col()
        .key(format!("board-ready-details:{tid}"))
        .w_full()
        .padding(10.0)
        .gap(8.0)
        .radius(k.radius.md)
        .fill(k.c.layer_02.alpha(0.55))
        .border(1.0, k.c.border_weak)
        .role("group")
        .label(format!("Readiness of {}", t.title))
        .child(details_checks(s, k, slug, t, &checks, &unsettled, selected));
    let v_proj = s.views.get(slug);
    let in_stack = v_proj.and_then(|v| readiness::stack_info(t, &v.threads));
    if let (Some(v), Some(pos)) = (v_proj, in_stack.as_ref()) {
        let verdict = readiness::stack_verdict(pos, &v.threads, &|id| checks_shown_in(s, slug, id));
        if let Some(said) = verdict.blocker {
            let v_ink = match verdict.tone {
                readiness::Tone::Blocks | readiness::Tone::Warn => k.c.warning.icon,
                readiness::Tone::Plain => k.c.text_muted,
            };
            well = well.child(finding(k, format!("board-ready:{tid}:stack-verdict"), said, v_ink, None));
        }
    }
    for h in holds_in(s, slug, t) {
        if let Some(row_el) = details_hold_row(s, k, slug, t, &h, in_stack.is_some()) {
            well = well.child(row_el);
        }
    }
    for f in facts {
        if let Some(row_el) = details_fact_row(s, k, slug, t, f) {
            well = well.child(row_el);
        }
    }
    if s.projects.iter().find(|p| p.slug == slug).is_some_and(|p| s.effective(p).pull_requests) {
        let cta = if selected || s.screen == Screen::Review { LandCta::Demoted } else { LandCta::Active };
        well = well.child(details_land_preview(s, k, slug, t, unsettled.is_empty(), cta));
    }
    col().w_full().pt(4.0).child(theme::motion::appear(well, theme::motion::POPOVER))
}

fn draft_mark_ready_row(k: &Kit, slug: &str, tid: &str, pr_number: u64, can_ready: bool, cta: LandCta) -> El {
    let (sl_r, th_r) = (slug.to_owned(), tid.to_owned());
    let mark_btn = Button::new("Mark ready")
        .variant(if can_ready && cta == LandCta::Active { ButtonVariant::Contrast } else { ButtonVariant::Outline })
        .control_size(ControlSize::Regular)
        .disabled(!can_ready)
        .help(if can_ready {
            format!("Mark draft PR #{pr_number} ready for review on GitHub")
        } else {
            "Draft PR stays draft until the thread reports done and all safeguards pass".to_owned()
        })
        .on_press(move |s: &mut UiState| s.press_mark_pr_ready(&sl_r, &th_r))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .label(format!("Mark PR #{pr_number} ready"))
        .key(format!("board-ready:{tid}:mark-ready"));
    row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(theme::faint(k, format!("PR #{pr_number} is a draft")).grow(1.0).shrink())
        .child(mark_btn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom_core::model::{StateKind, ThreadState};

    fn meta(id: &str, state: StateKind) -> ThreadMeta {
        let mut t: ThreadMeta = serde_json::from_value(serde_json::json!({"id": id, "title": id, "state": "idle", "provider": "pi", "native_session_id": "", "model": "", "effort": "", "kind": "", "cwd": "", "origin": "coordinator", "created": 0, "updated": 0})).unwrap();
        t.state = state.into();
        t
    }

    #[test]
    fn a_thread_waiting_on_an_answer_uses_in_progress_waiting_slot_not_ready() {
        let mut peer = meta("t-0002", StateKind::Working);
        peer.title = "Search bar".into();
        let mut a = meta("t-0001", StateKind::ReadyForReview);
        a.git.ahead = 1;
        a.waits.push(loom_core::model::PeerWait { on: "t-0002".into(), title: "Search bar".into(), since: 50, on_turns: 0 });
        let all = vec![a.clone(), peer.clone()];
        let hs = readiness::holds(&a, &all);
        assert_eq!(readiness::slot(&a, &hs), Slot::InProgressWaiting);
        assert_eq!(readiness::waiting_words(&hs).as_deref(), Some("Waiting on Search bar"));

        let mut stopped = all.clone();
        stopped[1].state = ThreadState::from(StateKind::Stopped);
        let hs2 = readiness::holds(&stopped[0], &stopped);
        assert_eq!(readiness::slot(&stopped[0], &hs2), Slot::InProgressWaiting);
        assert_eq!(readiness::waiting_words(&hs2).as_deref(), Some("Waiting on Search bar · it stopped"));
    }
}
