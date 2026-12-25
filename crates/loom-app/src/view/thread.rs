//! One thread, opened in the centre under the coordinator, on the page both views share
//! (DESIGN.md, The One Page Rule): its strip (state, steps, branch, PR, Review and ⋯), its
//! notices, the transcript with tool pills and permission cards, and its own composer (which
//! bypasses the coordinator) with Stop. The path to the thread is in the toolbar
//! (`view::toolbar_path`), and its checkpoints open in a sheet from ⋯.

use crate::prose::{Body, Wrap};
use crate::state::{ProjectView, UiState};
use crate::theme;
use crate::trunc;
use loom_core::autopilot::{AutopilotResume, AutopilotStage, clamp_max_loops, is_effective_enabled};
use loom_core::hub::{Command, DecisionOp, PermChoice, SendMode, Target};
use loom_core::checkpoint::CheckpointKind;
use loom_core::model::*;
use rune::{Align, Cx, El, ScrollSpec, Side, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButtonVariant, Kit, Menu, MenuItem};
use super::activity_rail::{Anchor, Mark};
use std::borrow::Cow;
use std::rc::Rc;

#[derive(Clone, Copy, Hash)]
enum OwnedRailLabel {
    Phase(loom_core::activity::Phase),
    Step(usize),
}

#[derive(Clone, Copy, Hash)]
struct OwnedRailFact {
    join: super::activity_rail::Join,
    head: bool,
    label: Option<OwnedRailLabel>,
    fresh: bool,
}

#[derive(Hash)]
enum ThreadRow {
    Loading,
    TurnRule { n: u64 },
    ToolRun { shown_start: usize, shown_len: usize, first_n: u64, rail: Option<OwnedRailFact> },
    Item { item_idx: usize, n: u64, rail: Option<OwnedRailFact>, io_gap: bool },
    CitePopover,
    Stream { next: u64, above: bool },
}

impl ThreadRow {
    fn key(&self) -> Cow<'static, str> {
        match *self {
            ThreadRow::Loading => Cow::Borrowed("thread-loading"),
            ThreadRow::TurnRule { n } => Cow::Owned(format!("turn:{n}")),
            ThreadRow::ToolRun { first_n, rail, .. } => {
                if rail.is_some() {
                    Cow::Owned(format!("rail:{first_n}"))
                } else {
                    Cow::Owned(format!("run:{first_n}"))
                }
            }
            ThreadRow::Item { n, rail, .. } => {
                if rail.is_some() {
                    Cow::Owned(format!("rail:{n}"))
                } else {
                    Cow::Owned(format!("item:{n}"))
                }
            }
            ThreadRow::CitePopover => Cow::Borrowed("cite-popover"),
            ThreadRow::Stream { next, .. } => Cow::Owned(format!("rail:{next}")),
        }
    }
}

fn collect_thread_rows(s: &UiState, v: &ProjectView, tid: &str, working: bool) -> (Vec<ThreadRow>, Vec<usize>) {
    let loaded = v.transcripts.contains_key(tid);
    let items = v.transcripts.get(tid).map(Vec::as_slice).unwrap_or(&[]);
    let shown_indices: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, i)| !matches!(i.delivery(), Some(Delivery::Queued | Delivery::Removed)))
        .map(|(idx, _)| idx)
        .collect();
    let shown_items: Vec<&TranscriptItem> = shown_indices.iter().map(|&idx| &items[idx]).collect();
    let run_ranges = crate::tool_runs::runs(&shown_items);
    let runs: Vec<&[&TranscriptItem]> = run_ranges.iter().map(|r| &shown_items[r.clone()]).collect();
    let stream = v.streams.get(tid).map(String::as_str).unwrap_or("");
    let streaming = !v.stream_paces.get(tid).map_or(stream, |p| p.visible(stream)).trim().is_empty();
    let rails = rail_facts(&runs, if streaming { Body::Streaming } else { Body::Settled }, working);
    let fresh_from = runs.len().saturating_sub(3);
    let cite_anchor_n: Option<u64> = s
        .cite
        .as_ref()
        .filter(|d| matches!(&d.target, Target::Thread(t_id) if t_id == tid))
        .and_then(|d| d.anchor_key.strip_prefix("item:"))
        .and_then(|num| num.parse().ok());
    let mut rows: Vec<ThreadRow> = Vec::with_capacity(runs.len() + 4);
    if !loaded {
        rows.push(ThreadRow::Loading);
    }
    let mut turns = 0;
    for (i, (range, run)) in run_ranges.iter().zip(runs.iter().copied()).enumerate() {
        if matches!(run[0].body, Item::User { .. } | Item::Local { .. }) {
            if turns > 0 {
                rows.push(ThreadRow::TurnRule { n: run[0].n });
            }
            turns += 1;
        }
        let first_item_idx = shown_indices[range.start];
        let rail = rails[i].as_ref().map(|f| OwnedRailFact {
            join: f.join,
            head: f.head,
            label: f.label.map(|l| match l {
                loom_core::activity::Label::Phase(ph) => OwnedRailLabel::Phase(ph),
                loom_core::activity::Label::Step(_) => OwnedRailLabel::Step(first_item_idx),
            }),
            fresh: i >= fresh_from,
        });
        if run[0].tool_call().is_some() {
            rows.push(ThreadRow::ToolRun { shown_start: range.start, shown_len: range.len(), first_n: run[0].n, rail });
            continue;
        }
        rows.push(ThreadRow::Item { item_idx: first_item_idx, n: run[0].n, rail, io_gap: false });
        if matches!(run[0].body, Item::Assistant { .. }) && cite_anchor_n == Some(run[0].n) {
            rows.push(ThreadRow::CitePopover);
        }
    }
    if streaming {
        let next = items.iter().map(|i| i.n).max().map_or(1, |n| n + 1);
        let above = runs.last().is_some_and(|r| !matches!(r[0].body, Item::User { .. } | Item::Local { .. }));
        rows.push(ThreadRow::Stream { next, above });
    }
    mark_thread_io_gaps(items, &mut rows);
    (rows, shown_indices)
}

fn mark_thread_io_gaps(items: &[TranscriptItem], rows: &mut [ThreadRow]) {
    for i in 0..rows.len() {
        let is_user = matches!(rows[i], ThreadRow::Item { item_idx, .. } if matches!(items[item_idx].body, Item::User { .. } | Item::Local { .. }));
        let next_is_output = rows.get(i + 1).is_some_and(|next| !matches!(next, ThreadRow::TurnRule { .. }));
        if is_user && next_is_output && let ThreadRow::Item { io_gap, .. } = &mut rows[i] {
            *io_gap = true;
        }
    }
}

fn owned_rail_slot(items: &[TranscriptItem], r: theme::Rhythm, n: u64, mark: Mark, anchor: Anchor, f: OwnedRailFact, reduced: bool) -> super::activity_rail::Slot<'_> {
    super::activity_rail::Slot {
        key: n.to_string(),
        mark,
        anchor,
        join: f.join,
        head: f.head,
        label: f.label.map(|l| match l {
            OwnedRailLabel::Phase(ph) => loom_core::activity::Label::Phase(ph),
            OwnedRailLabel::Step(idx) => loom_core::activity::Label::Step(items[idx].tool_call().map_or("", |c| c.step.as_str())),
        }),
        max_w: r.column,
        rhythm: r,
        motion: match (f.fresh, reduced) {
            (false, _) => super::activity_rail::RailMotion::Static,
            (true, true) => super::activity_rail::RailMotion::FreshReduced,
            (true, false) => super::activity_rail::RailMotion::FreshAnimate,
        },
    }
}

struct ThreadRowCtx<'a> {
    slug: &'a str,
    tid: &'a str,
    cwd: &'a str,
    p_status: ProjectStatus,
    rhythm: theme::Rhythm,
    density: loom_core::model::Density,
    bubble_inner_w: f32,
    open_card: Option<u64>,
    shown: &'a [usize],
    links_cell: &'a std::cell::OnceCell<crate::prose::Links>,
    roots_cell: &'a std::cell::OnceCell<(Vec<trunc::Root>, String)>,
}

fn render_thread_item(s: &UiState, k: &Kit, t: &ThreadMeta, v: &ProjectView, rc: &ThreadRowCtx<'_>, it: &TranscriptItem, io_gap: bool) -> El {
    let r = rc.rhythm;
    let links = rc.links_cell.get_or_init(|| crate::prose::Links::thread(s, rc.slug, rc.cwd));
    let target = super::openui::ActionTarget::thread(rc.slug, rc.tid, rc.p_status);
    match &it.body {
        Item::Permission(q) if q.tool == "AskUserQuestion" => question(s, k, r, rc.slug, rc.tid, format!("item:{}", it.n), q).max_w(r.column),
        Item::Permission(q) => permission(s, k, r, rc.slug, rc.tid, format!("item:{}", it.n), q, super::write_error(s, k, &format!("perm:{}", q.id))).max_w(r.column),
        Item::Report(rep) if !rep.options.is_empty() => {
            let live = rc.open_card == Some(it.n);
            let editable = !super::review::merged(t);
            item(s, k, r, rc.slug, rc.tid, it, "", live, editable, io_gap, rc.bubble_inner_w, links, &target).max_w(r.column)
        }
        Item::Handoff { .. } => handoff(s, k, r, rc.tid, it, links).max_w(r.column),
        Item::User { .. } | Item::Assistant { .. } | Item::System { .. } | Item::Tool(_) | Item::Report(_) | Item::Local { .. } | Item::Unknown(_) => {
            let live = rc.open_card == Some(it.n);
            let editable = !super::review::merged(t);
            let report = it.report();
            let guard_live: Vec<(u64, bool)> = match report {
                Some(r) if !r.safeguards.is_empty() => {
                    let cur = s.checks(rc.tid);
                    r.safeguards.iter().filter(|r| r.added).map(|r| (r.id, cur.iter().any(|c| c.id == r.id))).collect()
                }
                _ => Vec::new(),
            };
            let (said, delivery) = (it.text(), it.delivery());
            let steer = if let Item::User { steer, .. } = it.body { steer } else { None };
            let local = matches!(it.body, Item::Local { .. });
            let bubble_open = !s.expanded_user_bubbles.is_empty() && s.expanded_user_bubbles.contains(&super::conversation::thread_bubble_key(rc.slug, rc.tid, it.n));
            let bw = matches!(it.body, Item::User { .. } | Item::Local { .. }).then_some(rc.bubble_inner_w.round() as u32);
            let genui_rev = s.genui_cards.entry_rev(&crate::genui::entry_key_for(&target.scope_key(), &format!("item:{}", it.n)));
            rune::memo(
                format!("item:{}", it.n),
                ((said, delivery, steer, local, bubble_open, bw, io_gap, report.map(|r| (r.status, &r.detail, &r.safeguards, r.picked)), &guard_live, editable), (k.dark, rc.density, live, rc.tid, links, &target, v.threads.len(), genui_rev)),
                || item(s, k, r, rc.slug, rc.tid, it, "", live, editable, io_gap, rc.bubble_inner_w, links, &target).max_w(r.column),
            )
        }
    }
}

fn render_thread_row(s: &UiState, k: &Kit, rc: &ThreadRowCtx<'_>, row_spec: &ThreadRow, reduced: bool) -> El {
    let (Some(t), Some(v), Some(p)) = (s.thread(rc.tid), s.view(), s.project()) else { return col() };
    let r = rc.rhythm;
    let items = v.transcripts.get(rc.tid).map(Vec::as_slice).unwrap_or(&[]);
    let working = t.state.kind() == StateKind::Working;
    match *row_spec {
        ThreadRow::Loading => row()
            .key("thread-loading")
            .w_full()
            .max_w(r.column)
            .gap(8.0)
            .center_y()
            .role("status")
            .label("Loading the transcript")
            .children((!crate::scope::centre_has_live_strand(s)).then(|| crate::dither::live(s, k.c.text_muted, k.c.text_accent)))
            .child(theme::muted(k, "Loading the transcript…")),
        ThreadRow::TurnRule { n } => theme::turn_rule_for(k, r, format!("turn:{n}")),
        ThreadRow::ToolRun { shown_start, shown_len, first_n, rail } => {
            let run: Vec<&TranscriptItem> = rc.shown[shown_start..shown_start + shown_len].iter().map(|&idx| &items[idx]).collect();
            let (roots, home) = rc.roots_cell.get_or_init(|| (trunc::thread_roots(Some(p), rc.cwd), trunc::home(s.harness.fixture)));
            let links = rc.links_cell.get_or_init(|| crate::prose::Links::thread(s, rc.slug, rc.cwd));
            let has = |st: ToolStatus| run.iter().any(|c| c.tool_call().is_some_and(|c| c.status == st));
            let mark = if has(ToolStatus::Error) { Mark::Failed } else if has(ToolStatus::Interrupted) { Mark::Waiting } else { Mark::Quiet };
            let inner = tool_run(s, k, r, rc.slug, rc.tid, &run, roots, home, links);
            let el = match rail {
                Some(f) => super::activity_rail::wrap(k, owned_rail_slot(items, r, first_n, mark, Anchor::Run, f, reduced), inner),
                None => inner,
            };
            el.fold_glide(rune::Spring::new(theme::motion::CARD, 0.0))
        }
        ThreadRow::Item { item_idx, n, rail, io_gap } => {
            let it = &items[item_idx];
            let inner = render_thread_item(s, k, t, v, rc, it, io_gap);
            let (mark, anchor) = rail_mark(it);
            match rail {
                Some(f) => super::activity_rail::wrap(k, owned_rail_slot(items, r, n, mark, anchor, f, reduced), inner),
                None => inner,
            }
        }
        ThreadRow::CitePopover => crate::prose::cite_popover(s, k).map_or_else(col, |el| el.max_w(r.column)),
        ThreadRow::Stream { next, above } => {
            let links = rc.links_cell.get_or_init(|| crate::prose::Links::thread(s, rc.slug, rc.cwd));
            let target = super::openui::ActionTarget::thread(rc.slug, rc.tid, rc.p_status);
            let stream = v.streams.get(rc.tid).map(String::as_str).unwrap_or("");
            let stream = v.stream_paces.get(rc.tid).map_or(stream, |p| p.visible(stream));
            let el = col().key("thread-stream").w_full().max_w(r.column).child(crate::prose::markdown(k, stream, "thread-stream", Wrap::Anywhere, Body::Streaming, links, &target));
            let slot = super::activity_rail::Slot {
                key: next.to_string(),
                mark: Mark::Quiet,
                anchor: Anchor::Prose,
                join: if above { super::activity_rail::Join::End } else { super::activity_rail::Join::Single },
                head: working,
                label: None,
                max_w: r.column,
                rhythm: r,
                motion: if reduced { super::activity_rail::RailMotion::FreshReduced } else { super::activity_rail::RailMotion::FreshAnimate },
            };
            super::activity_rail::wrap(k, slot, el)
        }
    }
}

fn thread_composer_input(s: &UiState, k: &Kit, p: &Project, t: &ThreadMeta, mode: SendMode) -> El {
    let paused = p.status != ProjectStatus::Active;
    let working = t.state.kind() == StateKind::Working;
    let a11y = super::slash::combobox(s, crate::compose::Target::Thread).or_else(|| super::mention::combobox(s, crate::compose::Target::Thread));
    let ap_live = is_effective_enabled(s.effective(p).autopilot, t.autopilot) && !t.autopilot_state.paused_by_user;
    let placeholder = if paused {
        "Paused: resume the project to send"
    } else if working {
        "Queue a follow-up (Enter) · ⇧⌘↩ to steer…"
    } else if ap_live {
        "Send a message (pauses Auto-pilot)…"
    } else {
        "Send a message…"
    };
    let draft = super::viewer::covered_draft(s, &s.thread_draft);
    crate::listbox::plain_composer_area(k, &draft, "Message to thread", placeholder, paused, 1, 8, super::mention::draft_spans(s, k, &s.thread_draft), a11y.as_ref(), |f| {
        f.on_edit(|s: &mut UiState| &mut s.thread_draft)
            .pill_style(super::mention::chip_style(s, k))
            .pill_copy_text(super::mention::chip_copy)
            .on_input_paste(|s: &mut UiState, content: &rune::ClipboardContent, _: &mut Tx| crate::compose::take_paste(s, crate::compose::Target::Thread, content))
            .on_submit(move |s: &mut UiState, _: &mut Tx| s.submit_thread(mode))
            .on_input_change(|s: &mut UiState, _: &mut Tx| {
                super::slash::edited(s, crate::compose::Target::Thread);
                super::mention::edited(s, crate::compose::Target::Thread);
                s.note_composer_edit(crate::compose::Target::Thread);
            })
            .on_input_key(|s: &mut UiState, ev: &rune::KeyEvent, tx: &mut Tx| {
                super::slash::key(s, crate::compose::Target::Thread, ev, tx)
                    || super::mention::key(s, crate::compose::Target::Thread, ev, tx)
                    || match crate::compose::send_mode(ev, crate::compose::Target::Thread) {
                        Some(mode) => { s.submit_thread(mode); true }
                        None if crate::compose::is_stash_key(ev) && !crate::layers::has_blocking_modal(s) => { s.toggle_draft_stash(crate::compose::Target::Thread); true }
                        None => false,
                    }
            })
    })
    .key("thread-composer-input")
}

fn thread_better_mode(s: &UiState, notes_for: &Target) -> bool {
    s.notes(notes_for).is_empty()
        && s.thread_draft_images.is_empty()
        && crate::state::parse_better_input(&crate::compose::with_pastes(&s.thread_draft.text, &s.thread_draft_pastes)).is_some()
}

#[expect(clippy::too_many_arguments, reason = "thread composer receives density rhythm and layout bounds")]
fn thread_composer(s: &UiState, cx: &Cx<UiState>, k: &Kit, r: theme::Rhythm, p: &Project, v: &ProjectView, t: &ThreadMeta, centre_w: f32, layer: &mut Vec<El>) -> El {
    let tid = t.id.as_str();
    let working = t.state.kind() == StateKind::Working;
    let paused = p.status != ProjectStatus::Active;
    let notes_for = Target::Thread(tid.to_owned());
    let better_mode = thread_better_mode(s, &notes_for);
    let (ctl, owner) = if better_mode {
        (crate::compose::improve_send(crate::compose::blocked(paused)), super::conversation::SendOwner::Btw)
    } else {
        (crate::compose::thread_send(working, crate::compose::blocked(paused)), super::conversation::SendOwner::Thread)
    };
    let mode = ctl.mode;
    let can_send = (better_mode || !s.thread_draft.text.trim().is_empty() || !s.thread_draft_images.is_empty() || !s.thread_draft_pastes.is_empty() || !s.notes(&notes_for).is_empty()) && ctl.blocked.is_none();
    let send = super::conversation::send_button(k, r, &ctl, can_send, owner, "thread-composer-send", move |s: &mut UiState| s.submit_thread(mode));
    let send = if can_send || better_mode { send } else { send.border(1.0, k.c.text_accent.alpha(0.5)) };
    let improve_btn = super::improve::improve_button(s, k, crate::compose::Target::Thread, paused);
    let steer = working.then(|| {
        let tip = ctl.blocked.clone().unwrap_or_else(|| "Steer the running turn (Cmd+Shift+Enter)".to_owned());
        Button::new("Steer").variant(ButtonVariant::Outline).control_size(r.composer_btn_size).disabled(!can_send).help(tip).on_press(move |s: &mut UiState| s.submit_thread(loom_core::hub::SendMode::Steer)).build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-composer-steer")
    });
    let stall_has_stop = v.stalls.get(tid).is_some_and(|st| st.nudge() == Some(loom_core::stall::Nudge::StopTurn));
    let stop = (working && !stall_has_stop).then(|| {
        let (sl, th) = (p.slug.clone(), tid.to_owned());
        theme::icon_button(k, &theme::STOP, "Stop this thread's turn").variant(IconButtonVariant::Neutral).control_size(r.composer_btn_size).on_press(move |s: &mut UiState| s.send(Command::StopThread { slug: sl.clone(), tid: th.clone() })).build().key("thread-stop")
    });
    let ro = read_only_composer(s, k, t).is_some();
    let stash_btn = crate::compose::stash_restore_button(s, k, crate::compose::Target::Thread);
    let composer_w = (centre_w - 2.0 * r.gutter).clamp(240.0, r.column);
    let trailing_w = 64.0 + r.composer_btn_h + if stop.is_some() { r.composer_btn_h + 4.0 } else { 0.0 } + if steer.is_some() { 70.0 } else { 0.0 } + if stash_btn.is_some() { 92.0 } else { 0.0 };
    let deck_controls = if ro { Vec::new() } else { super::model_deck::thread_controls(s, cx, k, p, t, (composer_w - trailing_w).max(160.0), layer) };
    let actions = row().key("thread-composer-actions").w_full().pl(if deck_controls.is_empty() { theme::CARD_PAD } else { theme::CARD_PAD - theme::TRIGGER_PAD_X }).pr(theme::CARD_PAD).pt(4.0).pb(8.0).gap(4.0).center_y()
        .children(deck_controls).child(spacer()).children(stash_btn).child(improve_btn).children(stop).children(steer).child(send);
    let mut composer = col().key("thread-composer").w_full().fill(k.c.layer_01).border(1.0, if better_mode { k.c.border_strong } else if paused { k.c.border_base } else { k.c.text_accent.alpha(0.55) }).radius(r.card_radius).clip_rounded(r.card_radius).pt(r.composer_pt)
        .on_layout(|s: &mut UiState, r: [f32; 4]| s.thread_composer_w = r[2])
        .on_drop_files(move |s: &mut UiState, files: &[std::path::PathBuf], _: &mut Tx| { if !paused { crate::compose::take_files(s, crate::compose::Target::Thread, files); } })
        .children(super::viewer::composer_tiles(s, k, crate::compose::Target::Thread))
        .children(crate::compose::paste_chips(s, k, crate::compose::Target::Thread))
        .child(thread_composer_input(s, k, p, t, mode))
        .child(actions)
        .child(rune::col().w_full().px(1.0).pb(1.0).child(crate::scope::thread_bar(s, k, t, crate::scope::COMPOSER_H, k.radius.lg - 1.0).key("thread-composer-scope").label(t.display_state().label())));
    if better_mode { composer = composer.border_dash(4.0, 3.0); }
    read_only_composer(s, k, t).unwrap_or(composer)
}

fn thread_composer_header(k: &Kit, v: &ProjectView, t: &ThreadMeta, better_mode: bool) -> Option<El> {
    if t.read_only() {
        return None;
    }
    let pill = if better_mode {
        theme::target_pill(k, &theme::IMPROVE, "Improve prompt", k.c.text_base, theme::log_well(k)).border(1.0, k.c.border_strong).border_dash(3.0, 2.0).key("thread-composer-target")
    } else {
        theme::target_pill(k, &theme::THREAD, "Thread", k.c.text_accent, k.c.text_accent.alpha(0.13)).label(format!("To thread {}", t.title)).key("thread-composer-target")
    };
    let mut h = row().key("thread-composer-header").w_full().h(20.0).gap(8.0).center_y().child(pill);
    if better_mode {
        let hint = "Read-only · runs in parallel · lands in composer before sending";
        return Some(h.child(trunc::end(text(hint).key("thread-improve-hint").font(k.ty.text_xsmall).color(k.c.text_faint), hint).grow(1.0).shrink().min_w(0.0)));
    }
    if t.state.kind() == StateKind::Working {
        let dot_x = -(super::activity_rail::INSET + super::activity_rail::DOT / 2.0);
        let rail_dot = row().key("rail:live:deco").pin(Some(dot_x), Some(0.0), None, Some(0.0)).w(super::activity_rail::DOT).center_y().a11y_hidden().child(theme::dot(k.c.text_accent).key("thread-working-dot"));
        h = h.child(rail_dot).child(live_line(k, v, &t.id).grow(1.0).shrink().min_w(0.0));
    }
    Some(h)
}

pub fn view(s: &UiState, cx: &Cx<UiState>, k: &Kit, tid: &str, centre_w: f32, centre_h: f32, layer: &mut Vec<El>) -> El {
    let (Some(t), Some(v), Some(p)) = (s.thread(tid), s.view(), s.project()) else { return col() };
    let slug = p.slug.clone();
    let density = s.density();
    let r = theme::rhythm(density);
    let working = t.state.kind() == StateKind::Working;
    let strip = strip(s, k, r, v, &slug, t, centre_w, centre_h, layer);
    let notices = notices(s, k, v, &slug, t, layer);
    let items = v.transcripts.get(tid).map(Vec::as_slice).unwrap_or(&[]);
    let open_card = if t.state.kind() == StateKind::WaitingOnYou { open_decision(items).map(|i| i.n) } else { None };
    let reduced = s.reduced_motion.get();
    let (rows, shown_indices) = collect_thread_rows(s, v, tid, working);
    let row_count = rows.len();
    let rows_rc = Rc::new(rows);
    let (rows_k, rows_b, shown_rc) = (Rc::clone(&rows_rc), Rc::clone(&rows_rc), Rc::new(shown_indices));
    let (dark, slug_b, tid_b, cwd_b, p_status) = (k.dark, slug.clone(), tid.to_owned(), t.cwd.clone(), p.status);
    let kit_cell: std::cell::OnceCell<Kit> = std::cell::OnceCell::new();
    let links_cell: std::cell::OnceCell<crate::prose::Links> = std::cell::OnceCell::new();
    let roots_cell: std::cell::OnceCell<(Vec<trunc::Root>, String)> = std::cell::OnceCell::new();
    let list = col()
        .key("thread-list")
        .w_full()
        .gap(r.entry_gap)
        .py(r.list_pad)
        .growth(rune::GrowthSpec::default())
        .virtual_rows(
            row_count,
            super::HISTORY_ROW_ESTIMATE,
            move |_s: &UiState, i: usize| rows_k[i].key(),
            move |s: &UiState, i: usize| {
                let k = kit_cell.get_or_init(|| theme::kit_for(dark, density));
                let rc = ThreadRowCtx { slug: &slug_b, tid: &tid_b, cwd: &cwd_b, p_status, rhythm: r, density, bubble_inner_w: super::conversation::user_bubble_inner_w(r, centre_w), open_card, shown: &shown_rc, links_cell: &links_cell, roots_cell: &roots_cell };
                render_thread_row(s, k, &rc, &rows_b[i], reduced)
            },
        )
        .virtual_rows_version((&slug, tid, density, super::conversation::user_bubble_inner_w(r, centre_w).round() as u32, &*rows_rc));
    let composer = thread_composer(s, cx, k, r, p, v, t, centre_w, layer);
    checkpoints_sheet(s, k, v, t, working, layer);
    prompt_snapshot_sheet(s, k, v, t, layer);
    let scroll = col().key("thread-scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::stick_bottom()).scroll_edge_fade(theme::SCROLL_FADE).on_at_bottom_if(|s: &mut UiState, at| std::mem::replace(&mut s.follow.thread, at) != at).child(theme::lane_for(r, list));
    let latest = (!s.follow.thread).then(|| super::conversation::latest_pill(k, "thread-latest", "thread-scroll", |s| s.follow.thread = true));
    let notes_for = Target::Thread(tid.to_owned());
    let better_mode = !t.read_only() && thread_better_mode(s, &notes_for);
    let improve_slip = (!t.read_only())
        .then(|| s.improve_slip(crate::compose::Target::Thread))
        .flatten()
        .map(|slip| theme::motion::appear(super::improve::depth_slip(s, k, crate::compose::Target::Thread, slip), theme::motion::CARD));
    let dock = col()
        .children(queue(k, &slug, tid, items, &v.threads, working))
        .children(perm_review_banner(s, k, v, tid))
        .children(super::write_error(s, k, "thread-stop"))
        .children(improve_slip)
        .children(crate::prose::note_chips(s, k, &notes_for, "thread-notes"))
        .children(thread_composer_header(k, v, t, better_mode))
        .child(k.elevate(composer, &k.elevation.raised));
    let notices_cap = ((centre_h - theme::STRIP) * 0.40).clamp(140.0, 360.0);
    let notices_slot = notices.map(|n| k.scroll_bar(col().key("thread-notices-scroll").w_full().max_h(notices_cap).min_h(0.0).shrink().scroll(ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).child(theme::banner_slot_for(r, n))));
    col().key("thread").w_full().h_full().min_h(0.0).child(strip).children(notices_slot).child(k.scroll_bar(scroll).children(latest)).child(theme::dock_for(r, dock))
}

/// Menu key for the Floating Thread Details popover (`UiState::open_menu`).
pub fn details_menu_key(tid: &str) -> String { format!("thread-details:{tid}") }

/// Menu key for the Floating Thread Steps popover (`UiState::open_menu`).
pub fn steps_menu_key(tid: &str) -> String { format!("thread-steps:{tid}") }

const STRIP_POPOVER_TRIGGERS: &[&str] = &["thread-steps", "thread-details", "thread-safeguards", "thread-autopilot", "thread-stack", "thread-order"];

fn with_strip_popover_dismiss(panel: El, anchor: &'static str, align: Align, origin: (f32, f32)) -> El {
    panel.on_escape(move |s: &mut UiState, tx: &mut Tx| { s.open_menu = None; tx.focus(anchor, true); })
        .on_any_press(move |_s: &mut UiState, _btn, p, tx| {
            if p.x < 0.0 || p.y < 0.0 || p.x > p.w || p.y > p.h {
                tx.elements_at(p.window_x, p.window_y, move |s: &mut UiState, stack, _| {
                    if !stack.iter().any(|picked| picked.key().is_some_and(|k| STRIP_POPOVER_TRIGGERS.contains(&k))) { s.open_menu = None; }
                });
            }
        })
        .focus_return(anchor).anchored_fit(anchor, Side::Bottom, align, 6.0).anchored_in("main-pane").origin(origin.0, origin.1)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UrgentTone { Danger, Warning }

enum UrgentKind {
    Safeguards { settled: usize, total: usize },
    Autopilot { short: String, full: String, help: &'static str },
    Pr { full: String, short: String, url: String, help: String, danger: bool },
    Stack { index: usize, total: usize, blocker: String },
    Hold { words: String, help: String },
}

struct UrgentItem { kind: UrgentKind, tone: UrgentTone, summary: String }

fn urgent_pr_item(t: &ThreadMeta, head: Option<&str>) -> Option<UrgentItem> {
    let pr = t.pr.as_ref().filter(|p| p.state == loom_core::pr::PrState::Open)?;
    let stale = pr.head.as_deref().is_some_and(|ph| head.is_some_and(|lh| lh != ph));
    let failing = !pr.failing_checks.is_empty();
    let conflict = pr.mergeable == Some(loom_core::pr::Mergeable::Conflicting) || matches!(loom_core::readiness::Conflict::of(t), loom_core::readiness::Conflict::GitHub(_));
    if !(failing || conflict || stale) { return None; }
    let full = if conflict && !failing && !stale { format!("PR #{} · conflicts", pr.number) } else { super::review::pr_pill_label(pr, head, false) };
    let danger = failing || conflict;
    Some(UrgentItem {
        summary: full.clone(),
        tone: if danger { UrgentTone::Danger } else { UrgentTone::Warning },
        kind: UrgentKind::Pr { short: format!("PR #{}", pr.number), help: format!("{full} · Open on GitHub ({})", pr.url), full, url: pr.url.clone(), danger },
    })
}

fn urgent_order_item(s: &UiState, v: &ProjectView, t: &ThreadMeta) -> Option<UrgentItem> {
    if let Some(pos) = loom_core::readiness::stack_info(t, &v.threads) {
        let blocker = loom_core::readiness::stack_verdict(&pos, &v.threads, &|id| super::board::checks_shown(s, id)).blocker?;
        return Some(UrgentItem { summary: blocker.clone(), tone: UrgentTone::Warning, kind: UrgentKind::Stack { index: pos.index, total: pos.total, blocker } });
    }
    let h = loom_core::readiness::holds(t, &v.threads).into_iter().next()?;
    let words = h.words();
    let help = match &h {
        loom_core::readiness::Hold::Waiting { .. } => format!("{words}. Merge waits for its answer. Press to view details."),
        loom_core::readiness::Hold::After { .. } | loom_core::readiness::Hold::AfterGone { .. } | loom_core::readiness::Hold::Loop { .. } => format!("{words}. Merge waits until it lands. Press to view details."),
    };
    Some(UrgentItem { summary: words.clone(), tone: UrgentTone::Warning, kind: UrgentKind::Hold { words, help } })
}

fn collect_urgents(s: &UiState, v: &ProjectView, t: &ThreadMeta, ap_spec: Option<&AutopilotChipSpec>) -> Vec<UrgentItem> {
    let mut out = Vec::new();
    let head = t.git.head.as_deref();
    let sg_list = super::board::checks_shown(s, &t.id);
    let settled = sg_list.iter().filter(|c| c.settled(head)).count();
    if !sg_list.is_empty() && settled < sg_list.len() {
        out.push(UrgentItem { kind: UrgentKind::Safeguards { settled, total: sg_list.len() }, tone: UrgentTone::Warning, summary: format!("{} unsettled", loom_core::words::plural(sg_list.len() - settled, "safeguard")) });
    }
    if let Some(ap) = ap_spec && super::model_deck::autopilot_needs_human(ap.project_on, t) {
        out.push(UrgentItem { kind: UrgentKind::Autopilot { short: ap.short_label.clone(), full: ap.full_label.clone(), help: ap.help }, tone: UrgentTone::Warning, summary: ap.full_label.clone() });
    }
    out.extend(urgent_pr_item(t, head));
    out.extend(urgent_order_item(s, v, t));
    out
}

fn urgent_escalator_chip(k: &Kit, dkey: String, u: &UrgentItem, compact: bool) -> El {
    let alpha = if k.dark { 0.14 } else { 0.10 };
    match &u.kind {
        UrgentKind::Safeguards { settled, total } => {
            let ink = k.c.warning.icon;
            let chip = row().key("thread-safeguards").h(24.0).px(7.0).gap(5.0).center_y().radius(k.radius.md).fill(ink.alpha(alpha))
                .role("button").label(format!("Safeguards, {settled} of {total} verified")).help("Unsettled safeguards. Press to inspect or confirm in Details.").focusable(true)
                .child(rune::icon(&theme::SHIELD, 13.0).color(ink).a11y_hidden())
                .child(theme::tech(k, format!("{settled}/{total}")).color(ink).key("thread-safeguards-count").nowrap())
                .child(rune::icon(&theme::CHEVRON_DOWN, 11.0).color(ink.alpha(0.75)).a11y_hidden());
            k.interactive(chip).press_scale(theme::motion::PRESS_SCALE).on_press(move |s: &mut UiState| { s.disclosures.thread_details_checks = crate::state::Disclosure::Open; s.open_menu = Some(dkey.clone()); })
        }
        UrgentKind::Autopilot { short, full, help } => {
            let ink = k.c.warning.icon;
            let chip = row().key("thread-autopilot").h(24.0).px(7.0).gap(5.0).center_y().radius(k.radius.md).fill(ink.alpha(alpha)).shrink().min_w(0.0)
                .role("button").label(format!("Thread {full}")).help(format!("{full}. {help}")).focusable(true)
                .child(rune::el().size(7.0, 7.0).radius(3.5).fill(ink).a11y_hidden())
                .child(trunc::end(text(short.clone()).font(k.ty.text_xsmall_medium).color(ink).nowrap(), full.clone()).shrink().min_w(0.0));
            k.interactive(chip).press_scale(theme::motion::PRESS_SCALE).on_press(move |s: &mut UiState| { s.open_menu = Some(dkey.clone()); })
        }
        UrgentKind::Pr { full, short, url, help, danger } => {
            let (ink, shown, open_url) = (if *danger { k.c.danger.icon } else { k.c.warning.icon }, if compact { short.clone() } else { full.clone() }, url.clone());
            let chip = row().key("thread-pr").h(24.0).px(7.0).gap(5.0).center_y().radius(k.radius.md).fill(ink.alpha(alpha)).shrink().min_w(0.0)
                .role("button").label(format!("{full}, open on GitHub")).help(help.clone()).focusable(true)
                .child(trunc::end(text(shown).font(k.ty.text_xsmall_medium).color(ink).nowrap(), full.clone()).shrink().min_w(0.0))
                .child(rune::icon(&theme::REVEAL, 11.0).color(ink.alpha(0.85)).a11y_hidden());
            k.interactive(chip).press_scale(theme::motion::PRESS_SCALE).on_press(move |s: &mut UiState, tx: &mut Tx| {
                if tx.open_url(&open_url).is_err() { tx.copy(open_url.clone()); s.toast(format!("Could not open the browser. Copied {open_url}.")); }
            })
        }
        UrgentKind::Stack { index, total, blocker } => {
            let ink = k.c.warning.icon;
            let words = row().gap(4.0).center_y().child(text("Stack").font(k.ty.text_xsmall_medium).color(ink).nowrap()).child(theme::tech(k, format!("{index}/{total}")).color(ink).key("thread-stack-pos").nowrap());
            let chip = theme::inked_badge(k, Some(&theme::CHAIN), words, ink).key("thread-stack").role("button").label(format!("Stack {index}/{total}")).help(blocker.clone()).focusable(true);
            k.interactive(chip).press_scale(theme::motion::PRESS_SCALE).on_press(move |s: &mut UiState| { s.open_menu = Some(dkey.clone()); })
        }
        UrgentKind::Hold { words, help } => {
            let ink = k.c.warning.icon;
            let label = trunc::end(text(words.clone()).font(k.ty.text_xsmall).color(ink).key("thread-order-words").nowrap(), words.clone()).shrink().min_w(0.0);
            let chip = theme::inked_badge(k, Some(&theme::CHAIN), label, ink).key("thread-order").shrink().max_w(200.0).role("button").label(words.clone()).help(help.clone()).focusable(true);
            k.interactive(chip).press_scale(theme::motion::PRESS_SCALE).on_press(move |s: &mut UiState| { s.open_menu = Some(dkey.clone()); })
        }
    }
}

fn escalator_chip(s: &UiState, k: &Kit, t: &ThreadMeta, urgent: Option<&UrgentItem>, active_steps: Option<&loom_core::steps::Glance>, compact: bool) -> Option<El> {
    let dkey = details_menu_key(&t.id);
    if let Some(u) = urgent { return Some(urgent_escalator_chip(k, dkey, u, compact)); }
    let g = active_steps?;
    let skey = steps_menu_key(&t.id);
    let steps_open = s.open_menu.as_deref() == Some(skey.as_str());
    let mut inner = row().key("thread-steps").h(24.0).px(if compact { 6.0 } else { 8.0 }).gap(if compact { 4.0 } else { 6.0 }).center_y().radius(k.radius.md).shrink().min_w(0.0)
        .role("button").label(format!("Steps, {} done", g.count())).help(format!("Steps, {} done. Press to view task list.", g.count())).has_popup(rune::HasPopup::Dialog).expanded(steps_open).focusable(true);
    if steps_open { inner = inner.fill(theme::selected_fill(k)); }
    inner = if compact { inner.child(theme::tech(k, format!("{}/{}", g.done, g.total)).key("thread-steps-count").nowrap()) } else { inner.child(text("Steps").font(k.ty.text_xsmall_medium).color(k.c.text_muted).nowrap()).child(theme::tech(k, g.count()).key("thread-steps-count").nowrap()) };
    Some(k.interactive(inner.child(rune::icon(&theme::CHEVRON_DOWN, 12.0).color(k.c.text_faint).a11y_hidden())).press_scale(theme::motion::PRESS_SCALE).on_press(move |s: &mut UiState| {
        s.open_menu = if s.open_menu.as_deref() == Some(skey.as_str()) { None } else { Some(skey.clone()) };
    }))
}

fn details_trigger(k: &Kit, t: &ThreadMeta, open: bool, extra: &[UrgentItem]) -> El {
    let key = details_menu_key(&t.id);
    let summaries: Vec<&str> = extra.iter().map(|u| u.summary.as_str()).collect();
    let (spoken, help) = if extra.is_empty() {
        ("Thread details".to_owned(), "Thread details · ⌃⌘I".to_owned())
    } else {
        (format!("Thread details, {} more need attention: {}", extra.len(), summaries.join(", ")), format!("Thread details · ⌃⌘I · {}", summaries.join(" · ")))
    };
    let mut btn = row().key("thread-details").h(24.0).px(8.0).gap(5.0).center_y().radius(k.radius.md).fill(if open { theme::selected_fill(k) } else { k.c.layer_01 }).border(1.0, k.c.border_base)
        .role("button").label(spoken).help(help).has_popup(rune::HasPopup::Dialog).expanded(open).focusable(true);
    if !extra.is_empty() {
        let dot_ink = if extra.iter().any(|u| u.tone == UrgentTone::Danger) { k.c.danger.icon } else { k.c.warning.icon };
        btn = btn.child(rune::el().size(7.0, 7.0).radius(3.5).fill(dot_ink).key("thread-details-dot").a11y_hidden())
            .child(text("Details").font(k.ty.text_xsmall_medium).color(k.c.text_base).nowrap())
            .child(theme::tech(k, format!("+{}", extra.len())).color(dot_ink).key("thread-details-badge").nowrap());
    } else {
        btn = btn.child(text("Details").font(k.ty.text_xsmall_medium).color(k.c.text_base).nowrap());
    }
    k.interactive(btn).press_scale(theme::motion::PRESS_SCALE).on_press(move |s: &mut UiState| {
        s.open_menu = if s.open_menu.as_deref() == Some(key.as_str()) { None } else { Some(key.clone()) };
    })
}

/// Quiet Core 40 pt Thread Strip (DESIGN.md, Navigation > Thread strip): fixed max-4-slot layout.
/// Leading: `[State pill]` + at most 1 live Escalator chip; Trailing: `[Details (⌃⌘I)]` + `[Review]` + `[⋯]`.
#[expect(clippy::too_many_arguments, reason = "thread strip receives density rhythm and layout bounds")]
fn strip(s: &UiState, k: &Kit, r: theme::Rhythm, v: &ProjectView, slug: &str, t: &ThreadMeta, centre_w: f32, centre_h: f32, layer: &mut Vec<El>) -> El {
    let compact = (centre_w - 2.0 * r.gutter).clamp(240.0, r.column) < 500.0;
    let two_step = s.project().is_some_and(|p| { let e = s.effective(p); e.pull_requests && e.pr_landing_mode == PrLandingMode::SignAndPushPr });
    let pr_head_stale = t.pr.as_ref().is_some_and(|pr| pr.state == loom_core::pr::PrState::Open && pr.head.as_deref().is_some_and(|ph| t.git.head.as_deref().is_some_and(|lh| lh != ph)));
    let (words, ink) = if two_step && t.display_state() == DisplayState::ReadyForReview && !pr_head_stale && let Some(pr) = t.pr.as_ref().filter(|p| p.state == loom_core::pr::PrState::Open) {
        if pr.is_ready_to_merge() { ("PR ready", k.c.success.icon) } else { ("PR open", super::review::pr_ink_for(k, pr, false)) }
    } else { theme::state_pill(k, t) };
    let has_review = matches!(t.state, ThreadState::ReadyForReview { .. }) || (t.git.ahead > 0 && !super::review::merged(t));
    let running = v.activity.iter().find(|a| a.tid == t.id).map(|a| a.turn_started);
    let steps_glance = t.steps.as_ref().and_then(|l| l.glance(running));
    let ap_spec = autopilot_spec(s, k, t);
    let active_working = matches!(t.display_state(), DisplayState::Working | DisplayState::Merging);
    let mut urgents = collect_urgents(s, v, t, ap_spec.as_ref());
    let active_steps = active_working.then_some(steps_glance.as_ref()).flatten();
    let defer_safeguards = active_steps.is_some() && urgents.first().is_some_and(|u| matches!(u.kind, UrgentKind::Safeguards { .. }));
    if defer_safeguards && urgents.len() > 1 { let sg = urgents.remove(0); urgents.push(sg); }
    let (slot2_urgent, details_extra) = if defer_safeguards && urgents.len() == 1 { (None, urgents.as_slice()) } else { (urgents.first(), urgents.get(1..).unwrap_or(&[])) };
    let steps_mounted = slot2_urgent.is_none() && active_steps.is_some();
    let details_open = s.open_menu.as_deref() == Some(details_menu_key(&t.id).as_str());
    let steps_open = steps_mounted && s.open_menu.as_deref() == Some(steps_menu_key(&t.id).as_str());
    let gap = if compact { 6.0 } else { 8.0 };

    let state_pill = row().key("thread-state").h(20.0).px(8.0).center_y().radius(10.0).fill(ink.alpha(0.13)).shrink().min_w(0.0)
        .child(trunc::end(text(words).font(k.ty.text_xsmall_medium).color(ink).nowrap(), words.to_owned()).shrink().min_w(0.0));
    let lead = row().key("thread-strip-lead").grow(1.0).shrink().min_w(0.0).gap(gap).center_y().clip_rounded(0.0)
        .child(state_pill).children(escalator_chip(s, k, t, slot2_urgent, active_steps, compact));
    let menu = thread_menu(s, k, slug, v, t, has_review, layer);
    let mut trail = row().gap(gap).center_y().child(details_trigger(k, t, details_open, details_extra));
    if has_review {
        let (sl, th) = (slug.to_owned(), t.id.clone());
        trail = trail.child(Button::new("Review").variant(ButtonVariant::Contrast).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| super::board::open_review(s, &sl, &th)).build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-review"));
    }
    trail = trail.child(menu);
    if steps_open && let Some(pop) = steps_popover(k, v, t, centre_h) { layer.push(pop); }
    if details_open { layer.push(details_popover(s, k, v, slug, t, centre_h, steps_mounted)); }

    let stale_done = running.is_some_and(|ts| t.steps.as_ref().is_some_and(|l| l.written_at < ts && { let (d, n) = l.progress(); n > 0 && d == n }));
    let strip_progress = (active_working && !stale_done).then(|| steps_glance.as_ref().filter(|g| g.total > 0).map(|g| g.done as f32 / g.total as f32)).flatten();
    let mut strip_el = col().key("thread-header").w_full().h(theme::STRIP).clip_rounded(0.0);
    if active_working { strip_el = strip_el.child(crate::scope::focus_edge_progress(ink, k.dark, strip_progress).key("thread-header-mist")); }
    strip_el.child(theme::page(row().key("thread-strip").h(24.0).gap(gap).center_y().child(lead).child(trail)).py(8.0))
}

fn details_section(k: &Kit, title: &str, rows: El) -> El { col().w_full().gap(5.0).child(text(title).font(k.ty.text_xsmall_medium).color(k.c.text_faint)).child(rows) }
fn details_row_fill(k: &Kit) -> rune::Color { if k.dark { k.c.layer_01 } else { k.c.page } }

fn details_branch_row(k: &Kit, t: &ThreadMeta) -> El {
    let ink = theme::value_inks(k).path;
    let branch = t.branch().map(str::to_owned).filter(|_| t.repo().is_some());
    let place = match (&t.repo(), &branch) { (Some(_), Some(b)) => b.clone(), (Some(_), None) => "no worktree".to_owned(), _ => "research".to_owned() };
    let r = row().key("thread-branch").w_full().min_h(28.0).px(8.0).py(5.0).gap(7.0).center_y().radius(k.radius.md).fill(details_row_fill(k))
        .child(rune::icon(&theme::BRANCH, 13.0).color(ink).a11y_hidden())
        .child(trunc::middle(theme::tech(k, place.clone()).color(ink).key("thread-meta-place"), place.clone()).grow(1.0).shrink().min_w(0.0));
    let Some(branch) = branch else { return r.child(theme::faint(k, "Workspace").nowrap()).label(place) };
    k.interactive(r.child(theme::faint(k, "Copy").nowrap()).role("button").label(format!("Copy branch {branch}")).help("Copy the branch name").focusable(true))
        .on_press(move |s: &mut UiState, tx: &mut Tx| { tx.copy(branch.clone()); s.toast("Copied the branch name"); })
}

fn details_back_research_row(s: &UiState, k: &Kit, v: &ProjectView, t: &ThreadMeta) -> Option<El> {
    let parent_id = t.spawned_from.as_deref().or_else(|| s.decision_parents.get(&t.id).map(String::as_str))?.to_owned();
    let parent_title = v.threads.iter().find(|x| x.id == parent_id).map_or_else(|| "research".to_owned(), |x| x.title.clone());
    let (pid, title_shown) = (parent_id.clone(), format!("Back to: {parent_title}"));
    let r = row().key("thread-back-research").w_full().min_h(28.0).px(8.0).py(5.0).gap(7.0).center_y().radius(k.radius.md).fill(details_row_fill(k))
        .role("button").label(format!("Back to research: {parent_title}")).help(trunc::thread_help(&format!("Return to {parent_title}"), &parent_id)).focusable(true)
        .child(rune::icon(&theme::BACK_ARROW, 13.0).color(k.c.text_muted).a11y_hidden())
        .child(trunc::end(text(title_shown.clone()).font(k.ty.text_xsmall).color(k.c.text_base), title_shown).grow(1.0).shrink().min_w(0.0))
        .child(theme::faint(k, "Open").nowrap());
    Some(k.interactive(r).on_press(move |s: &mut UiState, tx: &mut Tx| { tx.instant(); s.open_menu = None; s.open_thread(&pid); }))
}

fn details_stack_or_order(s: &UiState, k: &Kit, v: &ProjectView, t: &ThreadMeta) -> Option<El> {
    if let Some(pos) = loom_core::readiness::stack_info(t, &v.threads) {
        let verdict = loom_core::readiness::stack_verdict(&pos, &v.threads, &|id| super::board::checks_shown(s, id));
        let head = row().w_full().gap(6.0).center_y().child(rune::icon(&theme::CHAIN, 13.0).color(k.c.text_muted).a11y_hidden())
            .child(text("PR stack").font(k.ty.text_xsmall_medium).color(k.c.text_base)).child(theme::tech(k, format!("{}/{}", pos.index, pos.total)).color(k.c.text_muted))
            .child(spacer()).child(theme::faint(k, format!("{} of {} ready", verdict.ready_count, verdict.total)).nowrap());
        let mut rows = col().key("thread-stack-list").w_full().gap(2.0).role("list");
        for (i, id) in pos.chain_ids.iter().enumerate() {
            if let Some(layer_t) = v.threads.iter().find(|x| x.id == *id) { rows = rows.child(stack_layer_row(k, layer_t, i, pos.total, layer_t.id == t.id)); }
        }
        let mut card = col().w_full().padding(8.0).gap(5.0).radius(k.radius.md).fill(details_row_fill(k)).child(head).child(rows);
        if let Some(said) = verdict.blocker {
            let ink = match verdict.tone { loom_core::readiness::Tone::Blocks | loom_core::readiness::Tone::Warn => k.c.warning.icon, loom_core::readiness::Tone::Plain => k.c.text_muted };
            card = card.child(text(said).key("thread-stack-verdict").font(k.ty.caption()).color(ink).wrap().w_full());
        }
        return Some(card);
    }
    let (words, ink, open, help) = match loom_core::readiness::holds(t, &v.threads).into_iter().next() {
        Some(h) => {
            let on = h.on().map(str::to_owned);
            let help = match &h {
                loom_core::readiness::Hold::Waiting { .. } => format!("{}. Merge waits for its answer. Press to open it.", h.words()),
                loom_core::readiness::Hold::After { .. } | loom_core::readiness::Hold::AfterGone { .. } | loom_core::readiness::Hold::Loop { .. } => format!("{}. Merge waits until it lands. Press to open it.", h.words()),
            };
            (h.words(), k.c.warning.icon, on, help)
        }
        None => {
            let un = loom_core::readiness::unblocks(t, &v.threads);
            let words = match un.as_slice() { [] => return None, [one] => format!("Before {one}"), many => format!("Before {}", loom_core::words::plural(many.len(), "thread")) };
            let first = v.threads.iter().find(|d| d.title == un[0]).map(|d| d.id.clone());
            (words.clone(), k.c.text_muted, first, format!("{words}: it lands after this thread. Press to open it."))
        }
    };
    let r = row().key("thread-order").w_full().min_h(28.0).px(8.0).py(5.0).gap(7.0).center_y().radius(k.radius.md).fill(details_row_fill(k))
        .child(rune::icon(&theme::CHAIN, 13.0).color(ink).a11y_hidden())
        .child(trunc::end(text(words.clone()).font(k.ty.text_xsmall).color(ink).key("thread-order-words"), words.clone()).grow(1.0).shrink().min_w(0.0));
    let Some(tid) = open.filter(|id| v.threads.iter().any(|x| &x.id == id)) else { return Some(r.label(words)) };
    Some(k.interactive(r.child(theme::faint(k, "Open").nowrap()).role("button").label(words).help(trunc::thread_help(&help, &tid)).focusable(true)).on_press(move |s: &mut UiState, tx: &mut Tx| { tx.instant(); s.open_menu = None; s.open_thread(&tid); }))
}

fn stack_layer_row(k: &Kit, layer_t: &ThreadMeta, idx: usize, total: usize, is_cur: bool) -> El {
    let dot_ink = theme::state_color(k, layer_t.display_state());
    let mut r = row().key(format!("thread-stack-layer:{}", layer_t.id)).w_full().min_h(26.0).px(6.0).py(3.0).gap(7.0).center_y().radius(k.radius.sm).role("listitem")
        .child(theme::tech(k, format!("{}/{total}", idx + 1)).color(k.c.text_faint).nowrap())
        .child(rune::el().size(7.0, 7.0).radius(3.5).fill(dot_ink).a11y_hidden())
        .child(trunc::thread_title(text(layer_t.title.clone()).font(if is_cur { k.ty.text_xsmall_medium } else { k.ty.text_xsmall }).color(k.c.text_base), trunc::Mode::End(1), &layer_t.title, &layer_t.id).grow(1.0).shrink().min_w(0.0));
    if let Some(pr) = &layer_t.pr { r = r.child(theme::tech(k, format!("#{}", pr.number)).color(k.c.text_muted).nowrap()); }
    if is_cur { return r.fill(theme::selected_fill(k)).child(theme::faint(k, "Viewing").nowrap()); }
    let target_id = layer_t.id.clone();
    k.interactive(r.role("button").label(format!("Open layer {}/{total}: {}", idx + 1, layer_t.title)).focusable(true))
        .on_press(move |s: &mut UiState, tx: &mut Tx| { tx.instant(); s.open_menu = None; s.open_thread(&target_id); })
}

fn details_pr_row(k: &Kit, t: &ThreadMeta) -> Option<El> {
    let pr = t.pr.as_ref()?;
    let url = pr.url.clone();
    let open_btn = Button::new("GitHub").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).help(format!("Open PR #{} on GitHub ({url})", pr.number))
        .on_press(move |s: &mut UiState, tx: &mut Tx| { s.open_menu = None; if tx.open_url(&url).is_err() { tx.copy(url.clone()); s.toast(format!("Could not open the browser. Copied {url}.")); } })
        .build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-details-pr-open");
    Some(row().key("thread-details-pr").w_full().px(8.0).py(6.0).gap(8.0).center_y().radius(k.radius.md).fill(details_row_fill(k))
        .child(super::review::pr_pill_for(k, pr, t.git.head.as_deref(), false).shrink().min_w(0.0)).child(spacer()).child(open_btn))
}

const DETAILS_SCROLL_GUTTER: f32 = 16.0;

fn details_safeguards_block(s: &UiState, k: &Kit, slug: &str, t: &ThreadMeta) -> Option<El> {
    let list = super::board::checks_shown(s, &t.id);
    if list.is_empty() { return None; }
    let (tid, head) = (t.id.as_str(), t.git.head.as_deref());
    let (total, settled) = (list.len(), list.iter().filter(|c| c.settled(head)).count());
    let ink = if settled == total { k.c.success.icon } else { k.c.warning.icon };
    let open = s.disclosures.thread_details_checks.is_open();
    let toggle = Button::new(if open { "Hide" } else { "Inspect" }).variant(ButtonVariant::Outline).control_size(ControlSize::Regular).expanded(open)
        .help(if open { "Collapse safeguards list" } else { "Expand safeguards inline" }).on_press(|s: &mut UiState, tx: &mut Tx| {
            s.disclosures.thread_details_checks.toggle();
            if s.disclosures.thread_details_checks.is_open() { tx.scroll_into_view_in("thread-details-scroll", "thread-details-safeguards"); }
        })
        .build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-details-safeguards-toggle");
    let head_row = row().w_full().gap(7.0).center_y().child(rune::icon(&theme::SHIELD, 13.0).color(ink).a11y_hidden())
        .child(text("Safeguards").font(k.ty.text_xsmall_medium).color(k.c.text_base).nowrap()).child(theme::tech(k, format!("{settled}/{total}")).color(ink).key("thread-details-safeguards-count").nowrap())
        .child(spacer()).child(toggle);
    let mut block = col().key("thread-details-safeguards").w_full().padding(8.0).gap(6.0).radius(k.radius.md).fill(details_row_fill(k)).child(head_row);
    if open {
        let editable = !super::review::merged(t);
        let unsettled: Vec<loom_core::checks::Check> = loom_core::checks::unsettled(&list, head).into_iter().cloned().collect();
        let mut sub = row().w_full().gap(6.0).center_y().child(theme::faint(k, super::checks::count_text(&list, head)).nowrap().key("thread-safeguards-popover-count")).child(spacer());
        if editable && !unsettled.is_empty() {
            let (sl, th, msg) = (slug.to_owned(), tid.to_owned(), super::checks::ask_verify_message(&unsettled, head));
            sub = sub.child(Button::new("Ask to verify").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).help("Send the unsettled safeguards to this thread to verify with fresh evidence")
                .on_press(move |s: &mut UiState| { s.open_menu = None; s.send(Command::Send { slug: sl.clone(), target: Target::Thread(th.clone()), text: msg.clone(), mode: SendMode::Now }); })
                .build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-safeguards-ask-verify"));
        }
        let mut items = col().key("thread-safeguards-list").w_full().gap(2.0).role("list").label("Safeguards");
        for c in &list {
            items = items.child(super::checks::popover_row(s, k, tid, c, head, editable));
            if let Some(why) = s.writes.error(&loom_core::hub::check_write_key(tid, c.id)) {
                items = items.child(row().w_full().pl(38.0).child(text(format!("Not saved: {why}")).key(format!("strip-check:{}:error", c.id)).font(k.ty.text_xsmall).color(k.c.danger.icon).wrap()));
            }
        }
        block = block.child(sub).child(items);
        if editable { block = block.child(super::checks::add_row(s, k, tid, "thread-safeguards-input", "thread-safeguards-add")); }
    }
    Some(block)
}

fn steps_list_el(k: &Kit, list: &loom_core::steps::TaskList, g: &loom_core::steps::Glance) -> El {
    let mut items = col().key("thread-steps-list").w_full().py(2.0).gap(4.0).role("list");
    for st in &list.steps {
        let (icon, ink, words_ink) = match st.status {
            loom_core::steps::StepStatus::Completed => (&theme::STEP_DONE, k.c.text_muted, k.c.text_muted),
            loom_core::steps::StepStatus::InProgress if g.step.is_some() => (&theme::STEP_ACTIVE, k.c.text_accent, k.c.text_base),
            loom_core::steps::StepStatus::Pending | loom_core::steps::StepStatus::InProgress => (&theme::STEP_PENDING, k.c.text_faint, k.c.text_base),
        };
        let desc = match st.status { loom_core::steps::StepStatus::Completed => "Done", loom_core::steps::StepStatus::InProgress => "In progress", loom_core::steps::StepStatus::Pending => "To do" };
        items = items.child(row().key(format!("thread-step:{}", st.id)).w_full().gap(8.0).items_start().role("listitem").description(desc)
            .child(rune::el().size(16.0, 18.0).center().child(rune::icon(icon, 14.0).color(ink).a11y_hidden()))
            .child(text(st.content.clone()).font(k.ty.text_xsmall).color(words_ink).wrap().grow(1.0).shrink().min_w(0.0)));
    }
    items
}

fn details_steps_block(s: &UiState, k: &Kit, v: &ProjectView, t: &ThreadMeta) -> Option<El> {
    let list = t.steps.as_ref()?;
    let g = list.glance(v.activity.iter().find(|a| a.tid == t.id).map(|a| a.turn_started))?;
    let open = s.disclosures.thread_details_steps.is_open();
    let toggle = Button::new(if open { "Hide" } else { "Show list" }).variant(ButtonVariant::Outline).control_size(ControlSize::Regular).expanded(open)
        .help(if open { "Collapse steps list" } else { "Expand steps list inline" }).on_press(|s: &mut UiState, tx: &mut Tx| {
            s.disclosures.thread_details_steps.toggle();
            if s.disclosures.thread_details_steps.is_open() { tx.scroll_into_view_in("thread-details-scroll", "thread-details-steps"); }
        })
        .build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-details-steps-toggle");
    let head_row = row().w_full().gap(7.0).center_y().child(text("Steps").font(k.ty.text_xsmall_medium).color(k.c.text_base).nowrap())
        .child(theme::tech(k, g.count()).key("thread-details-steps-count").nowrap()).child(spacer()).child(toggle);
    let mut block = col().key("thread-details-steps").w_full().padding(8.0).gap(6.0).radius(k.radius.md).fill(details_row_fill(k)).child(head_row);
    if open { block = block.child(steps_list_el(k, list, &g)); }
    Some(block)
}

/// Floating Thread Steps popover (320 pt, anchored locally under `thread-steps` inside `main-pane`).
fn steps_popover(k: &Kit, v: &ProjectView, t: &ThreadMeta, centre_h: f32) -> Option<El> {
    let (list, g) = (t.steps.as_ref()?, t.steps.as_ref()?.glance(v.activity.iter().find(|a| a.tid == t.id).map(|a| a.turn_started))?);
    let close_btn = theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Close").row().help("Close Steps · Esc").on_press(|s: &mut UiState, tx: &mut Tx| { s.open_menu = None; tx.focus("thread-steps", false); }).build().key("thread-steps-close").my(-6.0).mr(-4.0);
    let head = row().w_full().pr(10.0).pb(6.0).gap(6.0).center_y().border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak)
        .child(text("Steps").font(k.ty.ui_medium).color(k.c.text_base)).child(theme::tech(k, g.count()).key("thread-steps-popover-count").nowrap()).child(spacer()).child(close_btn);
    let avail = (centre_h - 120.0).max(80.0);
    let body = k.scroll_bar(col().key("thread-steps-scroll").w_full().max_h(avail.min(260.0).max(120.0_f32.min(avail))).min_h(0.0).shrink().scroll(ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).child(steps_list_el(k, list, &g).pr(DETAILS_SCROLL_GUTTER).pb(4.0)));
    let panel = col().key("thread-steps-popover").w(320.0).pl(12.0).pr(2.0).py(12.0).gap(10.0).radius(k.radius.lg).fill(k.c.surface_raised).clip_rounded(k.radius.lg).role("dialog").label("Steps").child(super::popover_hit_shield()).child(head).child(body);
    Some(theme::motion::appear(k.elevate(with_strip_popover_dismiss(panel, "thread-steps", Align::Start, (0.0, 0.0)), &k.elevation.floating), theme::motion::POPOVER))
}

fn details_ports_block(s: &UiState, k: &Kit, slug: &str, t: &ThreadMeta) -> Option<El> {
    let ports = s.ports.for_scope(&crate::ports::thread_scope_key(slug, &t.id));
    if ports.is_empty() { return None; }
    let mut head = row().key("ports-popover-head").w_full().gap(6.0).center_y().child(text("Listening ports").font(k.ty.text_xsmall_medium).color(k.c.text_base).nowrap());
    if let Some(off) = t.port_offset() {
        head = head.child(rune::el().key("ports-popover-offset").px(6.0).py(1.0).radius(k.radius.sm).fill(k.c.layer_02).child(theme::tech(k, format!("offset +{off}")).nowrap()));
    }
    let refresh = theme::icon_button(k, &theme::REBUILD, "Refresh listening ports").row().on_press(crate::ports::refresh_now).build().key("ports-popover-refresh");
    let mut list = col().key("ports-popover-list").w_full().gap(4.0).role("list").label("Listening ports");
    for (i, p) in ports.iter().enumerate() { list = list.child(super::ports::inline_row(s, k, i, p)); }
    Some(col().key("thread-details-ports").w_full().gap(4.0).child(head.child(spacer()).child(refresh)).child(list))
}

fn details_autopilot_block(s: &UiState, k: &Kit, slug: &str, t: &ThreadMeta) -> Option<El> {
    let p = s.project()?;
    if t.repo().is_none() || super::review::merged(t) || t.state.kind() == StateKind::Resolved { return None; }
    let eff = s.effective(p);
    let (project_on, cap, effective, st) = (eff.autopilot, clamp_max_loops(eff.autopilot_max_loops), is_effective_enabled(eff.autopilot, t.autopilot), &t.autopilot_state);
    let (label, ink) = autopilot_spec(s, k, t).map_or_else(|| ("Auto-pilot · off".to_owned(), k.c.text_faint), |sp| (sp.full_label, sp.ink));
    let status_line = if super::model_deck::autopilot_needs_human(project_on, t) {
        st.reason.clone().unwrap_or_else(|| "Auto-pilot paused and needs your attention.".to_owned())
    } else if super::model_deck::autopilot_ready_to_sign(project_on, t) {
        if st.base_stale { "Safeguards verified and Advisor clean. Base moved. Will rebase at Land.".to_owned() } else { "Safeguards verified and Advisor clean. Hard stop before Sign & Merge.".to_owned() }
    } else if effective && st.paused_by_user {
        "Paused because you sent a direct message or stopped this thread.".to_owned()
    } else if effective && st.stage.is_active() {
        if st.rebase_loops > 0 && st.loops > 0 { format!("Stage: {} · review {}/{cap}, rebase {}/{cap}", st.stage.label(), st.loops, st.rebase_loops) }
        else { let (used, kind) = st.display_budget(cap); format!("Stage: {} · {kind} {used}/{cap}", st.stage.label()) }
    } else if effective {
        if st.rebase_loops > 0 { format!("Watching this thread (loop {}/{cap}, rebase {}/{cap}). Never merges.", st.loops, st.rebase_loops) } else { format!("Watching this thread (loop {}/{cap}). Never merges.", st.loops) }
    } else if project_on { "Opted out for this thread while project Auto-pilot is on.".to_owned() } else { "Auto-pilot is off for this thread.".to_owned() };
    Some(col().key("thread-details-autopilot").w_full().padding(8.0).gap(6.0).radius(k.radius.md).fill(details_row_fill(k))
        .child(row().w_full().gap(6.0).center_y().child(rune::el().size(7.0, 7.0).radius(3.5).fill(ink).a11y_hidden()).child(text(label).font(k.ty.text_xsmall_medium).color(k.c.text_base)))
        .child(text(status_line).key("thread-autopilot-status").font(k.ty.caption()).color(k.c.text_muted).wrap().w_full())
        .child(autopilot_popover_actions(k, slug, t, project_on)))
}

fn details_quiet_row(k: &Kit, slug: &str, t: &ThreadMeta) -> El {
    let (sl, th, next) = (slug.to_owned(), t.id.clone(), !t.quiet);
    let tip = "The Coordinator reads this thread's reports on its next turn, not at once. Failures still wake it.";
    let btn = Button::new(if t.quiet { "Turn off" } else { "Turn on" }).variant(ButtonVariant::Outline).control_size(ControlSize::Regular).help(tip)
        .on_press(move |s: &mut UiState| s.send(Command::SetThreadQuiet { slug: sl.clone(), tid: th.clone(), quiet: next }))
        .build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-details-quiet-toggle");
    row().key("thread-details-quiet").w_full().px(8.0).py(6.0).gap(7.0).center_y().radius(k.radius.md).fill(details_row_fill(k)).help(tip)
        .child(rune::icon(&theme::BELL_SLASH, 13.0).color(if t.quiet { k.c.text_base } else { k.c.text_faint }).a11y_hidden())
        .child(text("Quiet reports").font(k.ty.text_xsmall_medium).color(k.c.text_base).nowrap()).child(theme::faint(k, if t.quiet { "On" } else { "Off" }).nowrap()).child(spacer()).child(btn)
}

/// Floating Thread Details popover (356 pt, `HasPopup::Dialog`, Escape focus return to
/// `thread-details`, anchored horizontally to `thread-details` inside `main-pane`). Reserves
/// a right-hand scroll gutter so the 14 pt vertical scrollbar never overlaps trailing row controls.
fn details_popover(s: &UiState, k: &Kit, v: &ProjectView, slug: &str, t: &ThreadMeta, centre_h: f32, steps_mounted: bool) -> El {
    let close_btn = theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Close").row().help("Close Thread details · Esc")
        .on_press(|s: &mut UiState, tx: &mut Tx| { s.open_menu = None; tx.focus("thread-details", false); }).build().key("thread-details-close").my(-6.0).mr(-4.0);
    let head = row().w_full().pr(10.0).pb(6.0).gap(6.0).center_y().border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak)
        .child(text("Thread details").font(k.ty.ui_medium).color(k.c.text_base)).child(spacer()).child(theme::tech(k, "⌃⌘I").color(k.c.text_faint).nowrap()).child(close_btn);
    let ws = col().w_full().gap(5.0).child(details_branch_row(k, t)).children(details_back_research_row(s, k, v, t)).children(details_stack_or_order(s, k, v, t));
    let mut sections = col().w_full().gap(10.0).child(details_section(k, "Workspace & provenance", ws));
    let (pr_row, sg_block) = (details_pr_row(k, t), details_safeguards_block(s, k, slug, t));
    let st_block = if steps_mounted { None } else { details_steps_block(s, k, v, t) };
    if pr_row.is_some() || sg_block.is_some() || st_block.is_some() {
        let title = if st_block.is_some() { "PR, safeguards & steps" } else { "PR & safeguards" };
        sections = sections.child(details_section(k, title, col().w_full().gap(5.0).children(pr_row).children(sg_block).children(st_block)));
    }
    let rt = col().w_full().gap(5.0).children(details_ports_block(s, k, slug, t)).children(details_autopilot_block(s, k, slug, t)).child(details_quiet_row(k, slug, t));
    sections = sections.child(details_section(k, "Runtime & automation", rt));
    let avail = (centre_h - 120.0).max(80.0);
    let body_max_h = avail.min(560.0).max(160.0_f32.min(avail));
    let body = k.scroll_bar(col().key("thread-details-scroll").w_full().max_h(body_max_h).min_h(0.0).shrink().scroll(ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).child(sections.pr(DETAILS_SCROLL_GUTTER).pb(6.0)));
    let panel = col().key("thread-details-popover").w(356.0).pl(12.0).pr(2.0).py(12.0).gap(10.0).radius(k.radius.lg).fill(k.c.surface_raised).clip_rounded(k.radius.lg)
        .role("dialog").label("Thread details").child(super::popover_hit_shield()).child(head).child(body);
    theme::motion::appear(k.elevate(with_strip_popover_dismiss(panel, "thread-details", Align::Center, (0.5, 0.0)), &k.elevation.floating), theme::motion::POPOVER)
}

struct AutopilotChipSpec {
    full_label: String,
    short_label: String,
    ink: rune::Color,
    help: &'static str,
    project_on: bool,
}

fn autopilot_spec(s: &UiState, k: &Kit, t: &ThreadMeta) -> Option<AutopilotChipSpec> {
    let p = s.project()?;
    if t.repo().is_none() || super::review::merged(t) || t.state.kind() == StateKind::Resolved {
        return None;
    }
    let eff = s.effective(p);
    let project_on = eff.autopilot;
    let effective = is_effective_enabled(project_on, t.autopilot);
    if !project_on && t.autopilot.is_none() && t.autopilot_state.is_default() {
        return None;
    }
    let cap = clamp_max_loops(eff.autopilot_max_loops);
    let st = &t.autopilot_state;
    let (full_label, short_label, ink, help) = if super::model_deck::autopilot_needs_human(project_on, t) {
        let (lbl, short) = if st.stage == AutopilotStage::CircuitTripped {
            let (used, kind) = st.display_budget(cap);
            if kind == "rebase" {
                (format!("Auto-pilot · rebase {used}/{cap}"), format!("Rebase {used}/{cap}"))
            } else {
                (format!("Auto-pilot · tripped {used}/{cap}"), format!("Tripped {used}/{cap}"))
            }
        } else {
            ("Auto-pilot · needs you".to_owned(), "Needs you".to_owned())
        };
        (lbl, short, k.c.warning.icon, "Auto-pilot paused for your input. Press to retry or turn off.")
    } else if super::model_deck::autopilot_ready_to_sign(project_on, t) {
        ("Auto-pilot · Ready to sign".to_owned(), "Ready".to_owned(), k.c.success.icon, "Auto-pilot finished. Ready for your Sign & Merge.")
    } else if effective && st.paused_by_user {
        ("Auto-pilot · paused".to_owned(), "Paused".to_owned(), k.c.text_muted, "Auto-pilot paused because you took over. Press to resume or turn off.")
    } else if effective {
        let (used, kind) = st.display_budget(cap);
        let (lbl, short) = if used > 0 {
            if kind == "rebase" {
                (format!("Auto-pilot · rebase {used}/{cap}"), format!("Rebase {used}/{cap}"))
            } else {
                (format!("Auto-pilot · {used}/{cap}"), format!("{used}/{cap}"))
            }
        } else {
            ("Auto-pilot".to_owned(), "Auto-pilot".to_owned())
        };
        (lbl, short, k.c.text_accent, "Auto-pilot is active for this thread. Press to pause or opt out.")
    } else {
        ("Auto-pilot · off".to_owned(), "Off".to_owned(), k.c.text_faint, "Auto-pilot is opted out for this thread. Press to re-enable.")
    };
    Some(AutopilotChipSpec { full_label, short_label, ink, help, project_on })
}

fn autopilot_popover_actions(k: &Kit, slug: &str, t: &ThreadMeta, project_on: bool) -> El {
    let effective = is_effective_enabled(project_on, t.autopilot);
    let actions = row().w_full().gap(6.0).flex_wrap().center_y();
    if super::model_deck::autopilot_needs_human(project_on, t) {
        let ((sl1, th1), (sl2, th2), (sl3, th3)) = ((slug.to_owned(), t.id.clone()), (slug.to_owned(), t.id.clone()), (slug.to_owned(), t.id.clone()));
        return actions
            .child(Button::new("Retry 1 loop").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).help("Grant one more Auto-pilot loop for this thread").on_press(move |s: &mut UiState| { s.open_menu = None; s.send(Command::ResumeAutopilot { slug: sl1.clone(), tid: th1.clone(), mode: AutopilotResume::RetryOne }); }).build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-autopilot-popover-retry"))
            .child(Button::new("Reset & resume").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).help("Reset the loop counter and resume Auto-pilot for this thread").on_press(move |s: &mut UiState| { s.open_menu = None; s.send(Command::ResumeAutopilot { slug: sl2.clone(), tid: th2.clone(), mode: AutopilotResume::Full }); }).build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-autopilot-popover-resume"))
            .child(Button::new("Turn off for thread").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).help("Disable Auto-pilot on this thread and keep manual control").on_press(move |s: &mut UiState| { s.open_menu = None; s.send(Command::SetThreadAutopilot { slug: sl3.clone(), tid: th3.clone(), autopilot: Some(false) }); }).build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-autopilot-popover-off"));
    }
    if effective && t.autopilot_state.paused_by_user {
        let ((sl1, th1), (sl2, th2)) = ((slug.to_owned(), t.id.clone()), (slug.to_owned(), t.id.clone()));
        return actions
            .child(Button::new("Resume Auto-pilot").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).help("Hand this thread back to Auto-pilot").on_press(move |s: &mut UiState| { s.open_menu = None; s.send(Command::ResumeAutopilot { slug: sl1.clone(), tid: th1.clone(), mode: AutopilotResume::Full }); }).build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-autopilot-popover-resume"))
            .child(Button::new("Turn off for thread").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).help("Opt this thread out of Auto-pilot").on_press(move |s: &mut UiState| { s.open_menu = None; s.send(Command::SetThreadAutopilot { slug: sl2.clone(), tid: th2.clone(), autopilot: Some(false) }); }).build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-autopilot-popover-off"));
    }
    if effective {
        let (sl, th, title, prev) = (slug.to_owned(), t.id.clone(), t.title.clone(), t.autopilot);
        return actions.child(Button::new("Turn off for thread").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).help("Turn off Auto-pilot for this thread and keep manual control (Undo puts it back)").on_press(move |s: &mut UiState| {
            s.open_menu = None;
            s.send(Command::SetThreadAutopilot { slug: sl.clone(), tid: th.clone(), autopilot: Some(false) });
            s.toast_undo(format!("Turned off Auto-pilot for {title}"), Command::SetThreadAutopilot { slug: sl.clone(), tid: th.clone(), autopilot: prev });
        }).build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-autopilot-popover-off"));
    }
    let (sl, th) = (slug.to_owned(), t.id.clone());
    let next = if project_on { None } else { Some(true) };
    let lbl = if project_on { "Follow project" } else { "Turn on for thread" };
    actions.child(Button::new(lbl).variant(ButtonVariant::Outline).control_size(ControlSize::Regular).help("Enable Auto-pilot for this thread").on_press(move |s: &mut UiState| { s.open_menu = None; s.send(Command::SetThreadAutopilot { slug: sl.clone(), tid: th.clone(), autopilot: next }); }).build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-autopilot-popover-on"))
}

fn pending_model_notice(s: &UiState, k: &Kit, slug: &str, t: &ThreadMeta) -> Option<El> {
    let pm = t.pending_model.as_ref()?;
    let tid = t.id.as_str();
    let model_name = loom_engine::model_display(&t.provider, &pm.model);
    let effort_name = super::model_deck::effort_short(&pm.effort);
    let active_project = s.project().is_some_and(|p| p.status == ProjectStatus::Active);
    let waiting_answer = t.state.kind() == StateKind::WaitingOnYou && t.state.park().is_none();
    let can_force_stop = active_project && t.state == ThreadState::Working;
    let words = if can_force_stop {
        format!("Switches to {model_name} at {effort_name} effort after this turn. History and worktree stay intact.")
    } else if waiting_answer {
        format!("Switches to {model_name} at {effort_name} effort after this turn (answer the open request first).")
    } else {
        format!("Will switch to {model_name} at {effort_name} effort when resumed. History and worktree stay intact.")
    };
    let (sl_c, th_c, m_c, e_c) = (slug.to_owned(), tid.to_owned(), t.model.clone(), t.effort.clone());
    let cancel_btn = Button::new("Cancel").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).help("Cancel queued switch and keep the current model and effort")
        .on_press(move |s: &mut UiState| s.send(Command::SetThreadModel { slug: sl_c.clone(), tid: th_c.clone(), model: m_c.clone(), effort: e_c.clone() }))
        .build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-pending-model-cancel");
    let mut controls = row().gap(6.0).center_y().child(cancel_btn);
    if can_force_stop {
        let (sl_f, th_f, m_f, e_f) = (slug.to_owned(), tid.to_owned(), pm.model.clone(), pm.effort.clone());
        controls = controls.child(
            Button::new("Force stop & resume").variant(ButtonVariant::Outline).control_size(ControlSize::Regular)
                .help("Stop the running turn immediately and resume on the new model and effort. Keeps history and worktree.")
                .on_press(move |s: &mut UiState| { s.open_menu = None; s.send(Command::ForceStopAndSwitchThreadModel { slug: sl_f.clone(), tid: th_f.clone(), model: m_f.clone(), effort: e_f.clone() }); })
                .build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-pending-model-force"),
        );
    }
    let said = text(words).font(k.ty.caption()).color(k.c.text_base).wrap().grow(1.0).shrink().min_w(0.0);
    Some(theme::banner_icon(k, &theme::CLOCK, k.c.text_muted, said, Some(controls)).key("thread-pending-model"))
}

fn autopilot_notice(s: &UiState, k: &Kit, slug: &str, t: &ThreadMeta) -> Option<El> {
    let p = s.project()?;
    if t.read_only() { return None; }
    let project_on = s.effective(p).autopilot;
    let tid = t.id.as_str();
    if super::model_deck::autopilot_needs_human(project_on, t) {
        let reason = t.autopilot_state.reason.clone().unwrap_or_else(|| "Auto-pilot paused and needs your attention.".to_owned());
        let ((sl1, th1), (sl2, th2)) = ((slug.to_owned(), tid.to_owned()), (slug.to_owned(), tid.to_owned()));
        let controls = row().gap(6.0).flex_wrap().center_y()
            .child(Button::new("Retry 1 loop").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).help("Grant one more Auto-pilot loop for this thread").on_press(move |s: &mut UiState| s.send(Command::ResumeAutopilot { slug: sl1.clone(), tid: th1.clone(), mode: AutopilotResume::RetryOne })).build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-autopilot-retry"))
            .child(Button::new("Turn off").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).help("Disable Auto-pilot on this thread").on_press(move |s: &mut UiState| s.send(Command::SetThreadAutopilot { slug: sl2.clone(), tid: th2.clone(), autopilot: Some(false) })).build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-autopilot-off"));
        let said = text(reason).font(k.ty.caption()).color(k.c.text_base).wrap_anywhere().grow(1.0).shrink().min_w(0.0);
        return Some(theme::banner_el(k, theme::state_color(k, DisplayState::WaitingOnYou), said, Some(controls)).key("thread-autopilot-notice"));
    }
    if is_effective_enabled(project_on, t.autopilot) && t.autopilot_state.paused_by_user {
        let (sl, th) = (slug.to_owned(), tid.to_owned());
        let resume = Button::new("Resume Auto-pilot").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).help("Hand this thread back to Auto-pilot").on_press(move |s: &mut UiState| s.send(Command::ResumeAutopilot { slug: sl.clone(), tid: th.clone(), mode: AutopilotResume::Full })).build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-autopilot-resume");
        return Some(theme::banner(k, k.c.text_muted, "Auto-pilot paused for this thread because you took over.", Some(resume)).key("thread-autopilot-paused"));
    }
    None
}

fn halt_notice(s: &UiState, k: &Kit, slug: &str, t: &ThreadMeta) -> Option<El> {
    if !matches!(t.state, ThreadState::Failed { .. } | ThreadState::Stopped { .. }) || t.read_only() {
        return None;
    }
    let tid = t.id.as_str();
    let auto_retry = t.state.retry().is_some();
    let failed = t.state.kind() == StateKind::Failed && !auto_retry;
    let why = if t.reason().is_empty() {
        (if failed { "The turn failed." } else { "Stopped." }).to_owned()
    } else {
        t.reason().into_owned()
    };
    let setup = t.setup_failed();
    let words = match (auto_retry, setup) {
        (true, _) => why,
        (false, true) => format!("{why} Re-run setup runs the setup command again, then sends your first request again."),
        (false, false) => format!("{why} Resume continues the same session. Nothing was re-sent."),
    };
    let (sl, th, th_h) = (slug.to_owned(), tid.to_owned(), tid.to_owned());
    let resume = Button::new(if auto_retry { "Resume now" } else if setup { "Re-run setup" } else { "Resume" })
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Regular)
        .on_press(move |s: &mut UiState| s.send(Command::ResumeThread { slug: sl.clone(), tid: th.clone() }))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("thread-resume")
        .on_hover_change(move |s: &mut UiState, inside: bool, _: &mut Tx| s.set_tangle_hover(&th_h, inside));
    let said = text(words).font(k.ty.caption()).color(k.c.text_base).wrap_anywhere().grow(1.0).shrink().min_w(0.0);
    let actions = row().gap(8.0).center_y().children(fix_buttons(s, k, slug, t, ButtonVariant::Outline, "thread-fix")).child(resume);
    Some(theme::banner_el(k, if failed { k.c.danger.icon } else { k.c.text_muted }, said, Some(actions)).key("thread-halt"))
}

fn park_notices(s: &UiState, k: &Kit, slug: &str, t: &ThreadMeta, layer: &mut Vec<El>, out: &mut Vec<El>) {
    let Some(park) = t.state.park().filter(|_| t.state.kind() == StateKind::WaitingOnYou) else { return };
    let now = s.now();
    let words = match (park.resets_at, park.auto) {
        (Some(r), true) if r > now => format!("Parked on the usage limit. Loom resumes it automatically shortly after {} (in {}).", loom_core::clock::format_local(r), crate::strip::countdown(r - now)),
        (Some(_), true) => "Parked on the usage limit. The limit has reset: resuming now.".to_owned(),
        (Some(r), false) => format!("Parked on the usage limit, which resets {}. Manual resume only: press Resume when you are ready.", loom_core::clock::format_local(r)),
        (None, _) => "Parked on the usage limit. No reset time was reported, so this is manual resume only: press Resume once your limit has reset.".to_owned(),
    };
    let (sl, th) = (slug.to_owned(), t.id.clone());
    let resume = Button::new("Resume now").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| s.send(Command::ContinueAfterLimit { slug: sl.clone(), tid: th.clone() })).build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-continue");
    let ink = theme::state_color(k, DisplayState::ParkedOnLimit { manual: !park.auto });
    out.push(theme::banner(k, ink, words, Some(resume)).key("thread-park"));
    if loom_engine::PROVIDERS.contains(&t.provider.as_str()) {
        out.push(switch_model_row(s, k, layer, slug, t));
    }
}

fn notices(s: &UiState, k: &Kit, v: &ProjectView, slug: &str, t: &ThreadMeta, layer: &mut Vec<El>) -> Option<El> {
    let tid = t.id.as_str();
    let mut out: Vec<El> = Vec::new();
    out.extend(super::write_error(s, k, "thread-resolve"));
    out.extend(pending_model_notice(s, k, slug, t));
    if let Some(notice) = &t.model_notice { out.push(text(notice.clone()).key("thread-model-notice").font(k.ty.small).color(k.c.text_muted).wrap().w_full()); }
    out.extend(imported_note(s, k, t));
    if let Some(rec) = super::advisor::receipt_line(s, k, tid, t.git.head.as_deref(), "thread") { out.push(rec); }
    out.extend(autopilot_notice(s, k, slug, t));
    let model_paused = matches!(t.state, ThreadState::Queued { .. }) && !t.read_only() && t.reason().starts_with(loom_core::transient::MODEL_PAUSED_PREFIX);
    if model_paused {
        let (sl, th) = (slug.to_owned(), tid.to_owned());
        let resume = Button::new("Resume now").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| s.send(Command::ResumeThread { slug: sl.clone(), tid: th.clone() })).build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-model-resume");
        out.push(theme::banner(k, k.c.warning.icon, format!("{}.", t.reason()), Some(resume)).key("thread-model-paused"));
    }
    let conflict_kind = loom_core::readiness::Conflict::of(t);
    let is_conflict = conflict_kind != loom_core::readiness::Conflict::None && !t.read_only();
    if is_conflict {
        let base = t.base().unwrap_or("main");
        let msg = match conflict_kind {
            loom_core::readiness::Conflict::GitHub(n) => format!("Pull request #{n} conflicts with {base}. Ask the thread to rebase onto origin/{base}."),
            loom_core::readiness::Conflict::None | loom_core::readiness::Conflict::LocalMerge => format!("{}. The merge was aborted and {base} is unchanged.", t.reason()),
        };
        let (sl_r, th_r, th_h) = (slug.to_owned(), tid.to_owned(), tid.to_owned());
        let rebase = Button::new("Ask thread to rebase").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).help("Ask this thread to rebase onto its base branch and resolve conflicts")
            .on_press(move |s: &mut UiState| { s.send(Command::AskRebase { slug: sl_r.clone(), tid: th_r.clone() }); let title = s.thread(&th_r).map_or_else(|| th_r.clone(), |t| t.title.clone()); s.toast(format!("Asked {title} to rebase")); })
            .build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-conflict-rebase").on_hover_change(move |s: &mut UiState, inside: bool, _: &mut Tx| s.set_tangle_hover(&th_h, inside));
        out.push(theme::banner(k, k.c.danger.icon, msg, Some(rebase)).key("thread-conflict"));
    }
    if !is_conflict && !t.reason().is_empty() && !t.read_only() && !model_paused && t.state.park().is_none() && matches!(t.state, ThreadState::WaitingOnYou(_) | ThreadState::Queued { .. } | ThreadState::Idle { .. }) {
        out.push(text(super::mention::with_titles(&v.threads, &t.reason_words())).key("thread-reason").font(k.ty.small).color(if t.state.kind() == StateKind::WaitingOnYou { k.c.warning.icon } else { k.c.text_muted }).wrap_anywhere().w_full());
    }
    if let Some(stall) = v.stalls.get(tid) {
        let (sl, th) = (slug.to_owned(), tid.to_owned());
        let action = stall.nudge().map(|nudge| {
            let label = match nudge { loom_core::stall::Nudge::StopTurn => "Stop turn", loom_core::stall::Nudge::RestartAgent => "Restart agent", loom_core::stall::Nudge::RetryTurn => "Retry turn" };
            let act = Button::new(label).variant(theme::SECONDARY_BUTTON).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| s.send(Command::NudgeThread { slug: sl.clone(), tid: th.clone() })).build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-stall-nudge");
            if nudge != loom_core::stall::Nudge::RetryTurn {
                return act;
            }
            let switch = Button::new("Switch model").variant(theme::SECONDARY_BUTTON).control_size(ControlSize::Regular).on_press(|s: &mut UiState| s.open_menu = Some(super::model_deck::THREAD_MODEL_MENU.into())).build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-stall-switch");
            row().gap(8.0).center_y().child(act).child(switch)
        });
        out.push(theme::banner(k, theme::state_color(k, DisplayState::WaitingOnYou), format!("{}. {}", stall.headline(s.now()), stall.sentence()), action).key("thread-stall"));
    }
    out.extend(halt_notice(s, k, slug, t));
    out.extend(diagnostic_notice(s, k, v, slug, t));
    park_notices(s, k, slug, t, layer, &mut out);
    (!out.is_empty()).then(|| col().key("thread-notices").w_full().gap(8.0).children(out))
}

/// Mix 2 post-failure "What was missing?" diagnostic card in `thread-notices`:
/// 28 pt semantic `state_tile`, Five Inks, recessed patch preview, at most 1 Contrast button
/// (`Apply & Resume`), plus `Apply only`, `Dismiss`, and optional 1-shot AI diagnosis.
/// Renders only while `v.diagnostics.get(tid)` is present, so Dismiss / Apply-only hides it completely.
fn diagnostic_notice(_s: &UiState, k: &Kit, v: &ProjectView, slug: &str, t: &ThreadMeta) -> Option<El> {
    if t.read_only() { return None; }
    let tid = t.id.as_str();
    let diag = v.diagnostics.get(tid)?;
    let amber = theme::state_color(k, DisplayState::WaitingOnYou);
    if diag.ai_pending && diag.fixes.is_empty() {
        let (sl, th, sig) = (slug.to_owned(), tid.to_owned(), diag.failure_sig.clone());
        let dismiss = Button::new("Dismiss").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular)
            .help("Hide this diagnostic")
            .on_press(move |s: &mut UiState| s.send(Command::Diagnostic { slug: sl.clone(), op: loom_core::diagnostics::DiagnosticOp::Dismiss { tid: th.clone(), failure_sig: sig.clone() } }))
            .build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-diagnostic-dismiss");
        return Some(
            theme::lifted_card(k).key("thread-diagnostic-pending").w_full().min_w(0.0).px(theme::CARD_PAD).py(10.0)
                .role("status").label("Diagnosing what was missing")
                .child(row().w_full().min_w(0.0).gap(10.0).center_y().child(theme::state_tile(k, &theme::ASK, amber))
                    .child(text("Checking what was missing with 1-shot AI…").font(k.ty.caption()).color(k.c.text_muted).grow(1.0).shrink().min_w(0.0))
                    .child(dismiss)),
        );
    }
    let Some(primary) = diag.fixes.first() else {
        if let Some(err) = &diag.ai_error {
            let (sl, th, sl_d, th_d, sig_d) = (slug.to_owned(), tid.to_owned(), slug.to_owned(), tid.to_owned(), diag.failure_sig.clone());
            let controls = row().gap(6.0).center_y()
                .child(Button::new("Retry AI").variant(theme::SECONDARY_BUTTON).control_size(ControlSize::Regular)
                    .on_press(move |s: &mut UiState| s.send(Command::Diagnostic { slug: sl.clone(), op: loom_core::diagnostics::DiagnosticOp::RunAi { tid: th.clone() } }))
                    .build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-diagnostic-ai"))
                .child(Button::new("Dismiss").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular)
                    .on_press(move |s: &mut UiState| s.send(Command::Diagnostic { slug: sl_d.clone(), op: loom_core::diagnostics::DiagnosticOp::Dismiss { tid: th_d.clone(), failure_sig: sig_d.clone() } }))
                    .build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-diagnostic-dismiss"));
            return Some(theme::banner(k, k.c.text_muted, format!("AI diagnosis did not return a fix: {err}"), Some(controls)).key("thread-diagnostic-error"));
        }
        return diagnostic_empty_card(k, slug, tid, &diag.failure_sig, amber);
    };
    let patch_well = col().key("thread-diagnostic-patch").w_full().min_w(0.0).px(10.0).py(7.0).gap(3.0).radius(k.radius.sm).fill(theme::log_well(k))
        .child(text(primary.patch_location.clone()).font(k.ty.small).color(k.c.text_faint).wrap_anywhere().w_full().min_w(0.0))
        .child(text(diagnostic_patch_preview(primary)).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_base).wrap_anywhere().w_full().min_w(0.0));
    let can_resume = v.stalls.get(tid).map_or_else(
        || matches!(t.state, ThreadState::Failed { .. } | ThreadState::Stopped { .. } | ThreadState::Queued { .. }),
        |st| st.nudge().is_some(),
    );
    let mut card = theme::lifted_card(k).key("thread-diagnostic").w_full().min_w(0.0).px(theme::CARD_PAD).py(12.0).gap(8.0)
        .role("region").label(primary.headline.clone())
        .child(diagnostic_header(k, diag, primary, amber))
        .child(patch_well)
        .child(diagnostic_actions(k, slug, tid, diag, primary, can_resume));
    if let Some(secondary) = diag.fixes.get(1) {
        card = card.child(rune::hairline(k.c.border_weak).key("thread-diagnostic-secondary-sep")).child(diagnostic_secondary_row(k, slug, tid, secondary));
    }
    Some(card)
}

fn diagnostic_empty_card(k: &Kit, slug: &str, tid: &str, failure_sig: &str, amber: rune::Color) -> Option<El> {
    let (sl, th) = (slug.to_owned(), tid.to_owned());
    let ask_ai = Button::new("Diagnose with AI").variant(theme::SECONDARY_BUTTON).control_size(ControlSize::Regular)
        .help("Run a 1-shot AI check over setup.log, tool stderr, and harness notes")
        .on_press(move |s: &mut UiState| s.send(Command::Diagnostic { slug: sl.clone(), op: loom_core::diagnostics::DiagnosticOp::RunAi { tid: th.clone() } }))
        .build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-diagnostic-ai");
    let (sl_d, th_d, sig_d) = (slug.to_owned(), tid.to_owned(), failure_sig.to_owned());
    let dismiss = Button::new("Dismiss").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular)
        .help("Hide this diagnostic until a new failure happens")
        .on_press(move |s: &mut UiState| s.send(Command::Diagnostic { slug: sl_d.clone(), op: loom_core::diagnostics::DiagnosticOp::Dismiss { tid: th_d.clone(), failure_sig: sig_d.clone() } }))
        .build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-diagnostic-dismiss");
    Some(
        theme::lifted_card(k).key("thread-diagnostic-empty").w_full().min_w(0.0).px(theme::CARD_PAD).py(10.0)
            .role("region").label("What was missing diagnostic")
            .child(row().w_full().min_w(0.0).gap(10.0).center_y().child(theme::state_tile(k, &theme::ASK, amber))
                .child(text("What was missing? No local match for this failure.").font(k.ty.caption()).color(k.c.text_muted).wrap().grow(1.0).shrink().min_w(0.0))
                .child(ask_ai)
                .child(dismiss)),
    )
}

fn diagnostic_header(k: &Kit, diag: &loom_core::diagnostics::ThreadDiagnostic, primary: &loom_core::diagnostics::DiagnosticFix, amber: rune::Color) -> El {
    let tier_label = match diag.tier {
        loom_core::diagnostics::DiagnosticTier::Local => format!("Local · {} ms", diag.elapsed_ms.max(1)),
        loom_core::diagnostics::DiagnosticTier::Ai => format!("AI · {} ms", diag.elapsed_ms),
    };
    row().w_full().min_w(0.0).gap(10.0).items_start()
        .child(theme::state_tile(k, &theme::ASK, amber))
        .child(
            col().grow(1.0).shrink().min_w(0.0).gap(3.0)
                .child(row().w_full().min_w(0.0).gap(6.0).center_y().flex_wrap()
                    .child(text(primary.headline.clone()).font(k.ty.ui_medium).color(k.c.text_base).wrap().grow(1.0).shrink().min_w(0.0))
                    .child(theme::meta_badge(k, None, text(primary.target_badge.clone()).font(k.ty.text_xsmall).color(k.c.text_muted).nowrap()))
                    .child(theme::tech(k, tier_label).color(k.c.text_faint).nowrap()))
                .child(text(primary.explanation.clone()).font(k.ty.caption()).color(k.c.text_muted).wrap().w_full().min_w(0.0)),
        )
}

fn diagnostic_actions(k: &Kit, slug: &str, tid: &str, diag: &loom_core::diagnostics::ThreadDiagnostic, primary: &loom_core::diagnostics::DiagnosticFix, can_resume: bool) -> El {
    let (sl1, th1, fx1) = (slug.to_owned(), tid.to_owned(), primary.clone());
    let primary_label = if can_resume { primary.apply_resume_label.clone() } else { "Apply only".to_owned() };
    let primary_help = if can_resume { "Apply this fix idempotently (with Undo toast) and resume the thread" } else { "Apply this fix idempotently (reversible via Undo)" };
    let apply_primary = Button::new(primary_label).variant(ButtonVariant::Contrast).control_size(ControlSize::Regular)
        .help(primary_help)
        .on_press(move |s: &mut UiState| s.send(Command::Diagnostic { slug: sl1.clone(), op: loom_core::diagnostics::DiagnosticOp::Apply { tid: Some(th1.clone()), fix: Box::new(fx1.clone()), resume: can_resume, friction_entry: None } }))
        .build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-diagnostic-apply");
    let apply_only = can_resume.then(|| {
        let (sl2, th2, fx2) = (slug.to_owned(), tid.to_owned(), primary.clone());
        Button::new("Apply only").variant(theme::SECONDARY_BUTTON).control_size(ControlSize::Regular)
            .help("Apply this fix without resuming the thread yet (reversible via Undo)")
            .on_press(move |s: &mut UiState| s.send(Command::Diagnostic { slug: sl2.clone(), op: loom_core::diagnostics::DiagnosticOp::Apply { tid: Some(th2.clone()), fix: Box::new(fx2.clone()), resume: false, friction_entry: None } }))
            .build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-diagnostic-apply-only")
    });
    let (sl3, th3, sig) = (slug.to_owned(), tid.to_owned(), diag.failure_sig.clone());
    let dismiss = Button::new("Dismiss").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular)
        .help("Hide this diagnostic until a new failure happens")
        .on_press(move |s: &mut UiState| s.send(Command::Diagnostic { slug: sl3.clone(), op: loom_core::diagnostics::DiagnosticOp::Dismiss { tid: th3.clone(), failure_sig: sig.clone() } }))
        .build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-diagnostic-dismiss");
    let ask_ai = (diag.tier == loom_core::diagnostics::DiagnosticTier::Local && !diag.ai_pending).then(|| {
        let (sl4, th4) = (slug.to_owned(), tid.to_owned());
        Button::new("Ask AI").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular)
            .help("Run a 1-shot AI diagnosis for a deeper check")
            .on_press(move |s: &mut UiState| s.send(Command::Diagnostic { slug: sl4.clone(), op: loom_core::diagnostics::DiagnosticOp::RunAi { tid: th4.clone() } }))
            .build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-diagnostic-ai")
    });
    row().w_full().min_w(0.0).gap(6.0).flex_wrap().center_y().child(apply_primary).children(apply_only).children(ask_ai).child(spacer()).child(dismiss)
}

fn diagnostic_patch_preview(fix: &loom_core::diagnostics::DiagnosticFix) -> String {
    match &fix.target {
        loom_core::diagnostics::FixTarget::MemoryPitfall { title, content, paths } => {
            loom_core::diagnostics::format_pitfall_preview(title, content, paths)
        }
        loom_core::diagnostics::FixTarget::SetupCmd { command, .. } => format!("+ {}", command.trim()),
        loom_core::diagnostics::FixTarget::InstructionsAppend { .. }
        | loom_core::diagnostics::FixTarget::LinkPrinciple { .. } => fix.patch_preview.clone(),
    }
}

fn diagnostic_secondary_row(k: &Kit, slug: &str, tid: &str, secondary: &loom_core::diagnostics::DiagnosticFix) -> El {
    let (sl_s, th_s, fx_s) = (slug.to_owned(), tid.to_owned(), secondary.clone());
    let apply_sec = Button::new("Apply").variant(theme::SECONDARY_BUTTON).control_size(ControlSize::Regular)
        .help("Apply this secondary fix (reversible via Undo)")
        .on_press(move |s: &mut UiState| s.send(Command::Diagnostic { slug: sl_s.clone(), op: loom_core::diagnostics::DiagnosticOp::Apply { tid: Some(th_s.clone()), fix: Box::new(fx_s.clone()), resume: false, friction_entry: None } }))
        .build(k).press_scale(theme::motion::PRESS_SCALE).key("thread-diagnostic-secondary-apply");
    row().key("thread-diagnostic-secondary").w_full().min_w(0.0).gap(8.0).items_start()
        .child(col().grow(1.0).shrink().min_w(0.0).gap(2.0)
            .child(text(secondary.headline.clone()).font(k.ty.text_xsmall_medium).color(k.c.text_base).wrap().w_full().min_w(0.0))
            .child(text(secondary.patch_location.clone()).font(k.ty.small).color(k.c.text_faint).wrap_anywhere().w_full().min_w(0.0))
            .child(text(diagnostic_patch_preview(secondary)).font(theme::mono(k.ty.small)).color(k.c.text_muted).wrap_anywhere().w_full().min_w(0.0)))
        .child(apply_sec)
}

/// The buttons beside a Failed thread's Resume that fix what stopped it (the thread banner and
/// the queue's Failed card share them): **Setup log** for a failed setup command (the log in
/// Finder). It runs nothing by itself.
pub fn fix_buttons(s: &UiState, k: &Kit, slug: &str, t: &ThreadMeta, variant: ButtonVariant, key: &str) -> Vec<El> {
    let mut out = Vec::new();
    if t.setup_failed() {
        let log = s.home.join("projects").join(slug).join("threads").join(&t.id).join("setup.log");
        out.push(
            Button::new("Setup log")
                .variant(variant)
                .control_size(ControlSize::Regular)
                .help("Show what the setup command printed")
                .on_press(move |s: &mut UiState, tx: &mut Tx| {
                    if tx.reveal_path(&log).is_err() {
                        s.toast("This thread has no setup log.");
                    }
                })
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .label(format!("Setup log of {}", t.title))
                .key(format!("{key}:setup-log:{}", t.id)),
        );
    }
    out
}

/// What the thread is doing now, in the status slot above its composer, where the coordinator
/// says it is thinking: a quiet dot and one sentence (the composer's dot scope below is the motion), led by the step it is on ("Checking
/// supported devices · editing cart/…"). It stays in view while you scroll up.
fn live_line(k: &Kit, v: &ProjectView, tid: &str) -> El {
    let act = v.activity.iter().find(|a| a.tid == tid);
    let action = act.map(|a| a.action.clone()).unwrap_or_else(|| "starting".to_owned());
    let mut doing = match act.and_then(|a| a.steps.as_ref()).and_then(|g| g.step.clone()) {
        Some(step) => format!("{step} · {action}"),
        None => action,
    };
    if let Some(c) = doing.get_mut(0..1) {
        c.make_ascii_uppercase();
    }
    let line = format!("{doing}…");
    theme::motion::appear(
        row()
            .key("thread-working")
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .pr(4.0)
            .center_y()
            .role("status")
            .label(line.clone())
            .child(trunc::end(text(line.clone()).font(k.ty.text_xsmall).color(k.c.text_muted), line).grow(1.0).shrink().min_w(0.0)),
        theme::motion::POPOVER,
    )
}

/// The Checkpoints sheet (DESIGN.md, Components > Checkpoints sheet), opened from ⋯: Loom's own
/// dialog in the Overview sheet family, 640 pt wide and at most 560 pt tall, over the thread. A
/// revert leaves it open: the new "Before a revert" row at the top is the undo. The Revert menus
/// go into the layer after it, so they draw and take presses above it.
fn checkpoints_sheet(s: &UiState, k: &Kit, v: &ProjectView, t: &ThreadMeta, working: bool, layer: &mut Vec<El>) {
    if s.checkpoints_open() != Some(t.id.as_str()) {
        return;
    }
    let mut menus = Vec::new();
    let body = checkpoints(s, k, &t.id, v.checkpoints.get(&t.id), working, &mut menus);
    super::dialog::Dialog::new("checkpoints", "Checkpoints").subtitle(t.title.clone()).open(true).width(640.0).max_height(560.0).bleed().on_close(|s: &mut UiState| s.checkpoints = None).child(body).build(k, layer);
    layer.extend(menus);
}

fn prompt_snapshot_buckets(k: &Kit, snap: &loom_core::coordinator::prompt::PromptSnapshot) -> El {
    let mut bucket_rows = col().w_full().gap(4.0).padding(10.0).radius(k.radius.md).fill(k.c.layer_01);
    for b in &snap.breakdown.buckets {
        let mut r = row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(text(b.name.clone()).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_base).grow(1.0).shrink().min_w(0.0))
            .child(text(theme::bytes(b.bytes as u64)).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_muted).nowrap())
            .child(text(format!("~{} tok", theme::tokens(b.est_tokens as u64))).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_faint).nowrap());
        if b.truncated {
            r = r.child(text("truncated").font(k.ty.text_xsmall_medium).color(k.c.warning.icon).nowrap());
        }
        bucket_rows = bucket_rows.child(r);
    }
    bucket_rows.child(
        row()
            .w_full()
            .pt(6.0)
            .gap(8.0)
            .center_y()
            .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
            .child(text("Total").font(k.ty.text_xsmall_medium).color(k.c.text_base).grow(1.0).shrink().min_w(0.0))
            .child(text(theme::bytes(snap.breakdown.total_bytes as u64)).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_base).nowrap())
            .child(text(format!("~{} tok", theme::tokens(snap.breakdown.est_tokens as u64))).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_muted).nowrap()),
    )
}

/// Read-only sheet displaying the latest opt-in request-boundary prompt snapshot for a thread
/// (zero UI-thread file I/O: reads purely from `ProjectView.prompt_snapshots`).
fn prompt_snapshot_sheet(s: &UiState, k: &Kit, v: &ProjectView, t: &ThreadMeta, layer: &mut Vec<El>) {
    if s.prompt_snapshot_open() != Some(t.id.as_str()) {
        return;
    }
    let body = match v.prompt_snapshots.get(&t.id) {
        Some(snap) => {
            let model = loom_engine::model_display("pi", &snap.model);
            let turn = snap.turn.map_or_else(|| "—".to_owned(), |n| format!("turn {n}"));
            let hash_part = snap.brief_hash.as_deref().map(|h| format!(" · brief {}", &h[..h.len().min(8)])).unwrap_or_default();
            let meta = format!("{model} · {} · {turn}{hash_part}", snap.effort);
            let body_text = snap.message_body.as_deref().or(snap.prompt.as_deref()).unwrap_or("").to_owned();
            let copy_payload = body_text.clone();
            let copy_btn = Button::new("Copy prompt").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular)
                .on_press(move |s: &mut UiState, tx: &mut Tx| { tx.copy(&copy_payload); s.toast("Copied prompt snapshot."); })
                .build(k).press_scale(theme::motion::PRESS_SCALE).key("prompt-snapshot-copy");
            let well = col().key("prompt-snapshot-well").w_full().padding(10.0).radius(k.radius.md).fill(theme::log_well(k)).border(1.0, k.c.border_weak)
                .child(text(body_text).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_base).wrap_anywhere().w_full());
            let inner = col().w_full().px(theme::SHEET_PAD).pb(theme::SHEET_PAD).gap(10.0)
                .child(row().w_full().gap(8.0).center_y().child(text(meta).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_muted).grow(1.0).shrink().min_w(0.0)).child(copy_btn))
                .child(prompt_snapshot_buckets(k, snap))
                .child(well);
            k.scroll_bar(col().key("prompt-snapshot-scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).child(inner))
        }
        None => col().w_full().px(theme::SHEET_PAD).pb(theme::SHEET_PAD).child(text("No prompt snapshot captured for this thread yet.").font(k.ty.ui).color(k.c.text_muted)),
    };
    super::dialog::Dialog::new("prompt-snapshot", "Last prompt snapshot").subtitle(t.title.clone()).open(true).width(680.0).height(560.0).bleed().on_close(|s: &mut UiState| s.prompt_snapshot_sheet = None).child(body).build(k, layer);
}

fn thread_menu_workspace_items(mut menu: Menu, t: &ThreadMeta) -> Menu {
    let (cwd1, cwd2, id) = (t.cwd.clone(), t.cwd.clone(), t.id.clone());
    menu = menu.separator()
        .item(MenuItem::new("Open in editor").key("thread-menu-editor").help("Open the working folder in Cursor, Zed, or VS Code").on_select(move |s: &mut UiState| { s.open_menu = None; crate::terminal::open_in_editor(s, &cwd2); }))
        .item(MenuItem::new("Reveal in Finder").key("thread-menu-reveal").help("Reveal this thread's working folder in Finder").on_select_tx(move |s: &mut UiState, tx: &mut Tx| { s.open_menu = None; if tx.reveal_path(&cwd1).is_err() { s.toast("The working folder does not exist yet."); } }))
        .item(MenuItem::new("Copy thread ID").key("thread-menu-copy-id").help(format!("Copy {id} to the clipboard")).on_select_tx(move |s: &mut UiState, tx: &mut Tx| { s.open_menu = None; tx.copy(id.clone()); s.toast(format!("Copied {id}")); }));
    menu
}

fn thread_menu(s: &UiState, k: &Kit, slug: &str, v: &ProjectView, t: &ThreadMeta, has_review: bool, layer: &mut Vec<El>) -> El {
    let (tid, working, menu_key) = (t.id.as_str(), t.state.kind() == StateKind::Working, format!("thread-menu:{}", t.id));
    let mk = menu_key.clone();
    let trigger = theme::icon_button(k, &theme::DOTS, "Thread actions").row().expanded(s.open_menu.as_deref() == Some(menu_key.as_str()))
        .on_press(move |s: &mut UiState| s.open_menu = if s.open_menu.as_deref() == Some(mk.as_str()) { None } else { Some(mk.clone()) }).build().key("thread-menu");
    let mut menu = Menu::new("thread-menu-list").label("Thread actions").trigger(trigger).open(s.open_menu.as_deref() == Some(menu_key.as_str()))
        .placement(rune_kit::Placement::BottomEnd).min_width(224.0).on_close(|s: &mut UiState| s.open_menu = None);
    if !has_review && t.repo().is_some() && t.branch().is_some() {
        let (sl, th) = (slug.to_owned(), tid.to_owned());
        menu = menu.item(MenuItem::new("Review changes").key("thread-menu-review").shortcut("⇧⌘D").help("Open the diff and safeguards for this thread").on_select(move |s: &mut UiState| { s.open_menu = None; super::board::open_review(s, &sl, &th); }));
    }
    let n = v.checkpoints.get(tid).map_or(0, |c| c.items.len());
    let cp_help = if n == 0 { "No checkpoints yet. The first is taken when the thread starts.".to_owned() } else { format!("{}. Revert this thread's files or chat to an earlier turn.", loom_core::words::plural(n, "checkpoint")) };
    let cp_label = if n == 0 { "Checkpoints\u{2026}".to_owned() } else { format!("Checkpoints ({n})\u{2026}") };
    let th = tid.to_owned();
    let cp_item = MenuItem::new(cp_label).key("thread-menu-checkpoints").shortcut("⇧⌘H").help(cp_help).on_select(move |s: &mut UiState| { s.open_menu = None; s.checkpoints = Some(th.clone()); });
    menu = menu.item(cp_item);
    if matches!(t.workspace, loom_core::model::Workspace::Worktree { .. }) {
        let disabled = t.read_only() || t.state.kind() == StateKind::Landing || s.project().is_some_and(|p| p.freeze_new_threads || p.status != ProjectStatus::Active);
        let help = if t.read_only() { "Read-only thread. Use Continue as new thread instead." } else if t.state.kind() == StateKind::Landing { "Wait for the merge to finish before forking." } else { "Duplicate committed HEAD into a fresh independent worktree thread." };
        let (sl, th, title) = (slug.to_owned(), tid.to_owned(), t.title.clone());
        menu = menu.item(MenuItem::new("Fork worktree\u{2026}").key("thread-menu-fork").disabled(disabled).help(help).on_select_tx(move |s: &mut UiState, tx: &mut Tx| {
            s.open_menu = None;
            s.fork_dialog = crate::state::ForkDialog { open: true, slug: sl.clone(), tid: th.clone(), source_title: title.clone(), prompt: rune::TextEdit::default() };
            tx.focus_when_shown("fork-prompt", false);
        }));
    }
    if t.provider == "pi" {
        let (block, sl, th) = (s.handoff_block(t), slug.to_owned(), tid.to_owned());
        let why = block.clone().unwrap_or_else(|| "Same thread, worktree, and checkpoints. A new pi session starts from a handoff packet instead of the long context.".to_owned());
        menu = menu.item(MenuItem::new("Start fresh").key("thread-menu-fresh").disabled(block.is_some() || t.state.kind() == StateKind::Resolved).help(why).on_select(move |s: &mut UiState| { s.open_menu = None; s.send(Command::Handoff { slug: sl.clone(), tid: th.clone(), to: Some("pi".to_owned()) }); }));
    }
    let (sl, th) = (slug.to_owned(), tid.to_owned());
    menu = if t.state.kind() == StateKind::Resolved {
        menu.item(MenuItem::new("Reopen").key("thread-menu-reopen").help("Reopen this thread").on_select(move |s: &mut UiState| { s.open_menu = None; s.send(Command::ReopenThread { slug: sl.clone(), tid: th.clone() }); }))
    } else {
        menu.item(MenuItem::new("Mark done").key("thread-menu-resolve").disabled(working).help(if working { "Wait for the running turn to finish." } else { "Mark this thread done and hide it from active work." }).on_select(move |s: &mut UiState| { s.open_menu = None; s.send(Command::ResolveThread { slug: sl.clone(), tid: th.clone() }); }))
    };
    thread_menu_workspace_items(menu, t).build(k, layer)
}

fn checkpoint_revert_menu(s: &UiState, k: &Kit, tid: &str, cp: &loom_core::checkpoint::Checkpoint, title: &str, reasons: (Option<String>, Option<String>), layer: &mut Vec<El>) -> El {
    use loom_core::checkpoint::RevertWhat;
    let (files_why, busy_why) = reasons;
    let menu_key = format!("checkpoint-menu:{}", cp.id);
    let open = s.open_menu.as_deref() == Some(menu_key.as_str());
    let mk = menu_key.clone();
    let trigger = Button::new("Revert").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).expanded(open)
        .help(format!("Revert this thread to {}", title.to_lowercase()))
        .on_press(move |s: &mut UiState| s.open_menu = if s.open_menu.as_deref() == Some(mk.as_str()) { None } else { Some(mk.clone()) })
        .build(k).label(format!("Revert to {}", title.to_lowercase())).press_scale(theme::motion::PRESS_SCALE).key(format!("checkpoint:{}:revert", cp.id));
    let item = |label: &'static str, what: RevertWhat, suffix: &str, why: Option<String>, does: &str| {
        let (th, id) = (tid.to_owned(), cp.id);
        let said = why.clone().unwrap_or_else(|| does.to_owned());
        MenuItem::new(label.to_owned()).key(format!("checkpoint:{}:{suffix}", cp.id)).a11y_label(label.to_owned()).disabled(why.is_some()).description(said).on_select(move |s: &mut UiState| { s.open_menu = None; s.revert(&th, id, what); })
    };
    let menu = Menu::new(menu_key).label(format!("Revert to {}", title.to_lowercase())).trigger(trigger).open(open).placement(rune_kit::Placement::BottomEnd).min_width(220.0).on_close(|s: &mut UiState| s.open_menu = None)
        .item(item("Revert files", RevertWhat::Files, "files", busy_why.clone().or(files_why.clone()), "Files only. The chat stays."))
        .item(item("Revert chat", RevertWhat::Chat, "chat", busy_why.clone(), "Chat only. The files stay."))
        .item(item("Revert both", RevertWhat::Both, "both", busy_why.or(files_why), "Files and chat"));
    anchored_menu(k, menu, layer)
}

fn checkpoint_writes_col(k: &Kit, cp: &loom_core::checkpoint::Checkpoint, rec: &loom_core::checkpoint::TurnChangeRecord) -> El {
    const SHOWN_WRITES: usize = 6;
    let mut writes_col = col().key(format!("checkpoint:{}:writes", cp.id)).w_full().pt(4.0).gap(3.0).role("list").label(format!("Declared writes for turn {}", cp.turn))
        .child(text(format!("Declared writes ({})", loom_core::words::plural(rec.declared_writes.len() + rec.omitted as usize, "file"))).font(k.ty.text_xsmall_medium).color(k.c.text_faint).nowrap());
    for (wi, path) in rec.declared_writes.iter().take(SHOWN_WRITES).enumerate() {
        writes_col = writes_col.child(
            row().key(format!("checkpoint:{}:write:{wi}", cp.id)).w_full().gap(6.0).center_y().role("listitem").label(path.clone())
                .child(theme::dot(k.c.text_faint).a11y_hidden())
                .child(trunc::middle(text(path.clone()).font(k.ty.mono).color(k.c.text_muted), path.clone()).grow(1.0).shrink().min_w(0.0)),
        );
    }
    let hidden = rec.declared_writes.len().saturating_sub(SHOWN_WRITES) + rec.omitted as usize;
    if hidden > 0 {
        writes_col = writes_col.child(text(format!("+{} more", loom_core::words::plural(hidden, "file"))).key(format!("checkpoint:{}:writes-more", cp.id)).font(k.ty.text_xsmall).color(k.c.text_faint));
    }
    writes_col
}

fn checkpoints(s: &UiState, k: &Kit, tid: &str, list: Option<&crate::state::CheckpointList>, working: bool, layer: &mut Vec<El>) -> El {
    let now = s.now();
    let mut c = col().key("checkpoints").w_full().px(16.0).pb(16.0).gap(10.0)
        .child(theme::faint(k, "Every turn ends with a checkpoint of this thread's files and chat. A revert is checkpointed first, so it can be undone.").wrap());
    if let Some(note) = list.and_then(|l| l.files_note.as_ref()) {
        c = c.child(text(note.clone()).key("checkpoints-note").font(k.ty.text_xsmall).color(k.c.warning.icon).wrap());
    }
    if let Some(b) = s.view().and_then(|v| v.revert_blocked.as_ref()).filter(|b| b.tid == tid) {
        c = c.child(theme::motion::appear(blocked(s, k, b), theme::motion::CARD));
    }
    let items = list.map(|l| l.items.as_slice()).unwrap_or(&[]);
    if items.is_empty() {
        return c.child(col().key("checkpoints-empty").w_full().py(24.0).center().gap(6.0).child(crate::dither::loom_illustration(96.0, 60.0, k.c.text_faint)).child(theme::muted(k, "No checkpoints yet. The first one is taken when the thread starts.")));
    }
    let files_ok = list.is_some_and(|l| l.files_note.is_none());
    for cp in items.iter().rev() {
        let title = match cp.kind {
            CheckpointKind::Start => "Start".to_owned(),
            CheckpointKind::Import => "Imported".to_owned(),
            CheckpointKind::BeforeRevert => "Before a revert".to_owned(),
            CheckpointKind::ReviewEdit => "Review edit".to_owned(),
            CheckpointKind::Turn | CheckpointKind::Other(_) => format!("Turn {}", cp.turn),
        };
        let mut head = row().w_full().gap(8.0).center_y().child(text(title.clone()).font(k.ty.ui_medium).color(k.c.text_base).nowrap()).child(theme::tech(k, ago(now, cp.ts)).nowrap()).child(spacer());
        if cp.oid.is_some() && cp.kind == CheckpointKind::Turn {
            head = head.child(theme::pill(k, loom_core::words::phrase(cp.files_changed as usize, "file", "changed"), k.c.text_muted).key(format!("checkpoint:{}:changed", cp.id)));
        }
        if cp.kind != CheckpointKind::Start {
            let files_why = if !files_ok { Some("This thread's files are not checkpointed".to_owned()) } else if cp.oid.is_none() { Some("No file snapshot at this checkpoint".to_owned()) } else { None };
            let busy_why = working.then(|| "The thread is working: stop it or wait for the turn to end".to_owned());
            head = head.child(checkpoint_revert_menu(s, k, tid, cp, &title, (files_why, busy_why), layer));
        }
        let turn_rec = (cp.kind == CheckpointKind::Turn).then(|| list.and_then(|l| l.turn_changes.iter().rev().find(|r| r.turn == cp.turn))).flatten().filter(|r| !r.declared_writes.is_empty() || r.omitted > 0);
        let mut card_body = col().w_full().px(14.0).pt(10.0).pb(10.0).gap(4.0).child(head).child(trunc::end_lines(text(cp.summary.clone()).font(k.ty.caption()).color(k.c.text_muted), cp.summary.clone(), 2));
        if let Some(rec) = turn_rec {
            card_body = card_body.child(checkpoint_writes_col(k, cp, rec));
        }
        c = c.child(theme::lifted_card(k).key(format!("checkpoint:{}", cp.id)).role("group").label(format!("{title}: {}", cp.summary)).child(card_body));
    }
    k.scroll_bar(col().key("checkpoints-scroll").w_full().shrink().min_h(0.0).scroll(ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).child(c))
}

/// "4m ago", or "just now" (never "just now ago").
fn ago(now: i64, then: i64) -> String {
    let a = theme::age(now, then);
    if a == "just now" { a } else { format!("{a} ago") }
}

/// "Switch model" on a pi thread parked on a usage limit: another model takes the interrupted turn
/// over in the same session, with its history. Each model keeps the nearest effort it has.
fn switch_model_row(s: &UiState, k: &Kit, layer: &mut Vec<El>, slug: &str, t: &ThreadMeta) -> El {
    let menu_key = format!("thread-switch-model:{}", t.id);
    let open = s.open_menu.as_deref() == Some(menu_key.as_str());
    let all_models: Vec<String> = s.picker_models_for(&t.provider, &[]);
    let models: Vec<String> = all_models.into_iter().filter(|m| *m != t.model).collect();
    let trigger = Button::new("Switch model")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Regular)
        .disabled(models.is_empty())
        .help("Carry on the interrupted turn on another model, in the same session")
        .on_press({
            let mk = menu_key.clone();
            move |s: &mut UiState| s.open_menu = if s.open_menu.as_deref() == Some(mk.as_str()) { None } else { Some(mk.clone()) }
        })
        .build(k)
        .press_scale(crate::theme::motion::PRESS_SCALE)
        .key("thread-switch-model");
    let mut menu = Menu::new("thread-switch-model-list").label("Switch model").trigger(trigger).open(open).on_close(|s: &mut UiState| s.open_menu = None);
    let labels = loom_engine::model_labels(&t.provider, &models);
    let mut backend: Option<String> = None;
    for (m, label) in models.iter().cloned().zip(labels) {
        let here = m.split_once('/').map(|(b, _)| b.to_owned());
        if here.is_some() && here != backend {
            menu = menu.group_label(here.clone().unwrap_or_default());
            backend = here;
        }
        let effort = super::settings::fit_effort(&super::settings::effort_options_for(s, &t.provider, &m), &t.effort);
        let (sl, th) = (slug.to_owned(), t.id.clone());
        menu = menu.item(MenuItem::new(label).key(format!("thread-switch-model-{m}")).on_select(move |s: &mut UiState| {
            s.open_menu = None;
            s.send(Command::SwitchParkedModel { slug: sl.clone(), tid: th.clone(), model: m.clone(), effort: effort.clone() });
        }));
    }
    let why = if models.is_empty() {
        format!("{} listed no other compatible model to switch to.", t.provider)
    } else {
        "instead of waiting: another model carries on the interrupted turn, with this thread's history.".to_owned()
    };
    row().w_full().pb(8.0).gap(10.0).center_y().child(anchored_menu(k, menu, layer)).child(theme::faint(k, why).key("thread-switch-model-reason").wrap().grow(1.0).shrink())
}

/// Build a kit menu whose surface enters with the house appear motion (scale from 0.95 and
/// fade, the popover token), growing from the corner nearest its trigger: the kit's own menu
/// lands at once.
fn anchored_menu(k: &Kit, menu: Menu, layer: &mut Vec<El>) -> El {
    let mut own = Vec::new();
    let trigger = menu.build(k, &mut own);
    if let Some(surface) = own.pop() {
        for backdrop in own.drain(..) {
            layer.push(
                backdrop
                    .transition(rune::Transition::opacity())
                    .transition_motion(theme::motion::ease_out(theme::motion::POPOVER), theme::motion::ease_out(theme::motion::POPOVER * theme::motion::EXIT_RATIO)),
            );
        }
        layer.push(theme::motion::appear(surface, theme::motion::POPOVER).origin(1.0, 0.0));
    } else {
        layer.extend(own);
    }
    trigger
}

/// A revert the hub stopped. Files changed outside the thread: one sentence and what to do,
/// with the hub's full explanation and the file names behind "Details". Any other reason is
/// already one plain sentence and is shown as it is.
fn blocked(s: &UiState, k: &Kit, b: &crate::state::RevertBlock) -> El {
    if b.changed.is_empty() {
        return theme::banner(k, k.c.warning.icon, b.text.clone(), None).key("checkpoints-blocked");
    }
    let open = s.disclosures.revert_details;
    let details = Button::new("Details")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .expanded(open)
        .help("What changed and why nothing was reverted")
        .on_press(|s: &mut UiState| s.disclosures.revert_details = !s.disclosures.revert_details)
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("checkpoints-blocked-details");
    let mut c = col().key("checkpoints-blocked").w_full().gap(6.0).child(theme::banner(k, k.c.warning.icon, "Files changed outside this thread since its last turn. Commit or move them, then revert.", Some(details)));
    if open {
        let mut more = col().key("checkpoints-blocked-more").w_full().px(14.0).gap(4.0).child(text(b.text.clone()).font(k.ty.text_xsmall).color(k.c.text_muted).wrap());
        // The explanation names the first five; past that, every file is listed here.
        if b.changed.len() > 5 {
            for (i, f) in b.changed.iter().enumerate() {
                more = more.child(trunc::middle(text(f.clone()).key(format!("checkpoints-blocked-file:{i}")).font(k.ty.mono).color(k.c.text_muted), f.clone()));
            }
        }
        c = c.child(theme::motion::appear(more, theme::motion::POPOVER));
    }
    c
}

/// The thread's queued messages: each waits for the turn in flight to end. They can be removed,
/// or sent at once. After a stop or an error they stay here until sent or removed. A thread a
/// message names reads as its title (`threads` are the project's).
fn queue(k: &Kit, slug: &str, tid: &str, items: &[TranscriptItem], threads: &[loom_core::model::ThreadMeta], working: bool) -> Option<El> {
    let queued: Vec<&TranscriptItem> = items.iter().filter(|i| i.delivery() == Some(Delivery::Queued)).collect();
    if queued.is_empty() {
        return None;
    }
    let mut q = col()
        .key("thread-queue")
        .w_full()
        .gap(4.0)
        .role("list")
        .label("Queued messages")
        .transition(rune::Transition::opacity())
        .transition_motion(theme::motion::ease_out(theme::motion::POPOVER), theme::motion::ease_out(theme::motion::POPOVER * theme::motion::EXIT_RATIO));
    for it in queued {
        let n = it.n;
        let (sl, th) = (slug.to_owned(), tid.to_owned());
        let send_text = if working { "Steer now" } else { "Send now" };
        let send = Button::new(send_text).variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| s.send(Command::SendQueuedNow { slug: sl.clone(), tid: th.clone(), id: n })).build(k).label(format!("{send_text}: queued message {n}")).press_scale(theme::motion::PRESS_SCALE).key(format!("tqueue:{n}:send"));
        let (sl, th) = (slug.to_owned(), tid.to_owned());
        let remove = theme::icon_button(k, &rune_kit::glyphs::CLOSE, format!("Remove queued message {n}")).help("Remove queued message").row().on_press(move |s: &mut UiState| s.send(Command::RemoveQueued { slug: sl.clone(), target: loom_core::model::Target::Thread(th.clone()), id: n })).build().key(format!("tqueue:{n}:remove"));
        let shown = super::mention::with_titles(threads, it.text());
        q = q.child(theme::motion::appear(super::conversation::queued_row(k, &shown, format!("tqueue:{n}"), Some(send), remove), theme::motion::POPOVER));
    }
    if !working {
        q = q.child(theme::faint(k, "Held: the last turn did not finish normally. Send or remove them. They also send after the next turn completes.").wrap());
    }
    Some(q)
}

/// One rail entry's place in its turn: whether the line comes in from above and goes on below,
/// whether it is the head, and its group label. `None` for a user's message, which is off the rail.
struct RailFact<'a> {
    join: super::activity_rail::Join,
    head: bool,
    label: Option<loom_core::activity::Label<'a>>,
}

/// The rail facts of each run (see [`RailFact`]). A turn starts at a user's message; group labels
/// come from the tool runs (`activity::run_label`: the task-list step running when the run
/// started, or else its calls' phase), one turn at a time. A reply that is still streaming comes
/// after the last run, as the head while the thread works.
fn rail_facts<'a>(runs: &[&[&'a TranscriptItem]], body: Body, working: bool) -> Vec<Option<RailFact<'a>>> {
    use loom_core::activity::{group_labels, run_label};
    let on = |i: usize| runs.get(i).is_some_and(|r| !matches!(r[0].body, Item::User { .. } | Item::Local { .. }));
    let kinds: Vec<_> = runs.iter().map(|r| r[0].tool_call().and_then(|first| run_label(first.step.as_str(), r.iter().filter_map(|c| c.tool_call()).map(|c| (c.tool.as_str(), c.detail.as_str()))))).collect();
    let mut labels = vec![None; runs.len()];
    let mut start = 0;
    for end in (0..=runs.len()).filter(|&i| i == runs.len() || !on(i)) {
        for (j, l) in group_labels(&kinds[start..end]).into_iter().enumerate() {
            labels[start + j] = l;
        }
        start = end + 1;
    }
    let last = runs.len().checked_sub(1);
    (0..runs.len())
        .map(|i| {
            on(i).then(|| {
                let above = i > 0 && on(i - 1);
                let below = on(i + 1) || (Some(i) == last && body == Body::Streaming);
                let join = match (above, below) {
                    (false, false) => super::activity_rail::Join::Single,
                    (false, true) => super::activity_rail::Join::Start,
                    (true, true) => super::activity_rail::Join::Middle,
                    (true, false) => super::activity_rail::Join::End,
                };
                RailFact {
                    join,
                    head: working && body == Body::Settled && Some(i) == last,
                    label: labels[i],
                }
            })
        })
        .collect()
}

/// What a transcript item's rail dot says, and where it sits.
fn rail_mark(it: &TranscriptItem) -> (Mark, Anchor) {
    use loom_core::report::ReportStatus;
    match &it.body {
        Item::Report(r) => (
            match r.status {
                ReportStatus::Blocked => Mark::Failed,
                ReportStatus::NeedsInput => Mark::Waiting,
                ReportStatus::Done | ReportStatus::InProgress => Mark::Quiet,
            },
            Anchor::Card,
        ),
        Item::Permission(q) if q.tool == "AskUserQuestion" => (if q.status == ReqStatus::Open { Mark::Waiting } else { Mark::Quiet }, Anchor::Card),
        // An answered permission card folds to a 24 pt receipt line, as a run's row is.
        Item::Permission(q) => if q.status == ReqStatus::Open { (Mark::Waiting, Anchor::Card) } else { (Mark::Quiet, Anchor::Run) },
        Item::Handoff { status, .. } => (if matches!(status, HandoffStatus::Preparing | HandoffStatus::Done) { Mark::Quiet } else { Mark::Waiting }, if *status == HandoffStatus::Done { Anchor::Card } else { Anchor::Prose }),
        Item::User { .. }
        | Item::Assistant { .. }
        | Item::System { .. }
        | Item::Tool(_)
        | Item::Local { .. }
        | Item::Unknown(_) => (Mark::Quiet, Anchor::Prose),
    }
}

/// A handoff in the thread: being prepared (the dither field and words), done (who wrote the
/// summary, and the packet one click away), or why it did not happen.
fn handoff(s: &UiState, k: &Kit, r: theme::Rhythm, tid: &str, it: &TranscriptItem, links: &crate::prose::Links) -> El {
    let key = format!("item:{}", it.n);
    let Item::Handoff { text: packet, from, to, status, detail } = &it.body else { return col().key(key) };
    let (from, to) = (from.as_str(), to.as_str());
    let inner = match status {
        HandoffStatus::Preparing => row().key(format!("handoff:{}", it.n)).gap(10.0).center_y().children((!crate::scope::centre_has_live_strand(s)).then(|| crate::dither::live(s, k.c.text_muted, k.c.text_accent))).child(theme::muted(k, if detail == "new thread" { format!("Preparing a new thread on {to}…") } else if from == to { format!("Starting fresh on {to}…") } else { format!("Preparing the handoff to {to}…") })),
        HandoffStatus::Done => {
            // Two lines (R3.11): what this is, then where it went and who wrote the summary, from
            // the event's own fields. The thread's name is in the panel header already; a new
            // thread it continued as is named by its title, not its id.
            let (heading, mut subline) = loom_core::handoff::card_lines(from, to, detail);
            if let Some(new) = loom_core::handoff::continued_as(detail).and_then(|(id, _)| s.thread(&id).map(|t| (id, t.title.clone()))) {
                subline = subline.replacen(&new.0, &new.1, 1);
            }
            let open_key = format!("{tid}:{}", it.n);
            let open = s.packets_open.contains(&open_key);
            let toggle = Button::new(if open { "Hide packet" } else { "Show packet" })
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .expanded(open)
                .help("What the new session was told: the project instructions, the summary and the last turns")
                .on_press(move |s: &mut UiState| {
                    if !s.packets_open.remove(&open_key) {
                        s.packets_open.insert(open_key.clone());
                    }
                })
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key(format!("handoff:{}:toggle", it.n));
            let mut c = theme::conv_card(k, r)
                .key(format!("handoff:{}", it.n))
                .role("group")
                .label(format!("{heading}. {subline}"))
                .child(row().w_full().px(r.card_px).pt(r.card_py).gap(8.0).center_y().child(rune::icon(&theme::THREAD, 14.0).color(k.c.icon_muted)).child(text(heading).key(format!("handoff:{}:title", it.n)).font(k.ty.ui_medium).color(k.c.text_base).grow(1.0).shrink()).child(toggle))
                .child(row().w_full().px(r.card_px).pl(r.card_px + 14.0 + 8.0).pt(2.0).pb(r.card_py).child(theme::faint(k, subline).key(format!("handoff:{}:subline", it.n)).wrap().grow(1.0).shrink().min_w(0.0)));
            if open {
                c = c.child(theme::motion::appear(col().key(format!("handoff:{}:packet", it.n)).w_full().px(14.0).pb(12.0).child(col().w_full().max_h(360.0).min_h(0.0).px(10.0).py(8.0).radius(k.radius.md).fill(k.c.layer_02).scroll(ScrollSpec::default()).child(crate::prose::markdown(k, packet, &format!("handoff:{}:packet", it.n), Wrap::Anywhere, Body::Settled, links, &super::openui::ActionTarget::ReadOnly))), theme::motion::CARD));
            }
            c
        }
        HandoffStatus::Failed | HandoffStatus::Interrupted => {
            let status = word(status);
            let words = match (detail.is_empty(), from == to) {
                (false, _) => detail.clone(),
                (true, true) => format!("Start fresh did not happen ({status}). The thread keeps its {from} session."),
                (true, false) => format!("The handoff to {to} did not happen ({status}). The thread is still on {from}."),
            };
            row().key(format!("handoff:{}", it.n)).w_full().child(text(words).font(k.ty.small).color(k.c.warning.icon).wrap())
        }
    };
    col().key(key).w_full().child(inner)
}

/// A run of consecutive tool calls as one quiet sentence: `● Edited thread.rs +12 −3`,
/// `● Read 3 files · Ran cargo test 4 of 12 failed   5 calls  1 call failed`. Pressing a longer
/// run shows each call as its own sentence; pressing it again folds them back. Folded by default.
/// A run of one call is its own sentence; pressing it shows or hides a command's output.
enum ToolRunHeadMode {
    Single { output: Option<(String, bool)> },
    Multi { open: bool, open_key: String },
}

fn tool_run_head(k: &Kit, r: theme::Rhythm, first: u64, sum: &crate::tool_runs::RunSummary, mode: ToolRunHeadMode, mark_ink: rune::Color) -> El {
    let single = matches!(mode, ToolRunHeadMode::Single { .. });
    let (words, aside) = if single { (clauses(k, &format!("run:{first}"), &sum.parts, |i| format!("run:{first}:obj:{i}")), Vec::new()) } else { rich_clauses(k, &sum.parts) };
    let mut row = row().key(format!("run:{first}")).w_full().h(r.tool_run_h).px(r.tool_run_px).gap(6.0).center_y().radius(k.radius.sm).label(sum.line()).child(words.key(format!("run:{first}:text")).grow(1.0).shrink());
    for (i, t) in aside.iter().enumerate() {
        row = row.child(result_tag(k, format!("run:{first}:tag:{i}"), t));
    }
    if !single {
        row = row.child(theme::tech(k, sum.count()).key(format!("run:{first}:count")));
    }
    if sum.shows_mark() {
        let mark = if sum.bad() { theme::pill(k, sum.mark(), mark_ink) } else { text(sum.mark()).font(theme::mono(k.ty.text_xsmall)).color(mark_ink) };
        row = row.child(mark.key(format!("run:{first}:mark")));
    }
    let row = row.clip_rounded(k.radius.sm);
    let anchor = format!("run:{first}");
    let row = match mode {
        ToolRunHeadMode::Single { output: Some((id, open)) } => row.role("button").expanded(open).focusable(true).help(if open { "Hide output" } else { "Show output" }).on_press(move |s: &mut UiState, tx: &mut Tx| { tx.keep_on_screen(anchor.clone()); super::log_card::toggle(s, &id, open); }),
        ToolRunHeadMode::Single { output: None } => return row.role("listitem").max_w(r.column),
        ToolRunHeadMode::Multi { open, open_key } => row.role("button").expanded(open).focusable(true).help(if open { "Hide the separate calls" } else { "Show the separate calls" }).on_press(move |s: &mut UiState, tx: &mut Tx| {
            tx.keep_on_screen(anchor.clone());
            if !s.tool_runs_open.remove(&open_key) { s.tool_runs_open.insert(open_key.clone()); }
        }),
    };
    k.interactive(row).max_w(r.column)
}

#[expect(clippy::too_many_arguments, reason = "each argument is an independent input; a parameter type comes with the type cuts")]
fn tool_run(s: &UiState, k: &Kit, r: theme::Rhythm, slug: &str, tid: &str, run: &[&TranscriptItem], roots: &[trunc::Root], home: &str, links: &crate::prose::Links) -> El {
    let calls: Vec<(&TranscriptItem, &ToolCall)> = run.iter().filter_map(|it| Some((*it, it.tool_call()?))).collect();
    let Some(first) = run.first().map(|it| it.n) else { return col() };
    let open_key = format!("{tid}:{first}");
    let sum = crate::tool_runs::summarize(&calls.iter().map(|(_, c)| *c).collect::<Vec<_>>());
    let single = calls.len() == 1;
    let open = !single && s.tool_runs_open.contains(&open_key);
    let status = if sum.running > 0 { ToolStatus::Running } else if sum.failed > 0 { ToolStatus::Error } else if sum.interrupted > 0 { ToolStatus::Interrupted } else { ToolStatus::Ok };
    let mark_ink = theme::tool_ink(k, status);
    let output = calls.first().filter(|(_, c)| single && has_output(c)).map(|(it, c)| {
        let id = format!("{tid}:{}", it.n);
        let open = super::log_card::is_open(s, &id, c.status);
        (id, open)
    });
    let head = rune::memo(format!("run:{first}"), (&sum, open, k.dark, r.column.to_bits(), &output), || {
        let mode = if single { ToolRunHeadMode::Single { output: output.clone() } } else { ToolRunHeadMode::Multi { open, open_key: open_key.clone() } };
        tool_run_head(k, r, first, &sum, mode, mark_ink)
    });
    let mut c = col().key(format!("run:{first}:group")).w_full().max_w(r.column).items_center().gap(6.0).child(head);
    let shown = |c: &ToolCall| trunc::display_path(&loom_core::activity::input_summary(&c.tool, &c.detail), roots, home);
    if open {
        let mut calls_col = col().key(format!("run:{first}:calls")).w_full().items_center().gap(6.0).role("list");
        for &(it, c) in &calls {
            let shown = shown(c);
            let object = crate::tool_runs::call_part(c, |o| trunc::display_path(o, roots, home)).object;
            let card_open = super::log_card::is_open(s, &format!("{tid}:{}", it.n), c.status);
            let call = rune::memo(format!("item:{}", it.n), (&c.text, c.status, &c.detail, &object, k.dark, r.column.to_bits(), card_open), || item(s, k, r, slug, tid, it, &object, false, false, false, r.bubble_max_w - 2.0 * r.bubble_px, links, &super::openui::ActionTarget::ReadOnly));
            calls_col = calls_col.child(col().key(format!("item:{}:slot", it.n)).w_full().max_w(r.column).pl(14.0).child(call)).children(output_card(s, k, tid, it.n, c, &shown));
        }
        c = c.child(calls_col);
    } else {
        c = c.children(calls.iter().filter_map(|&(it, call)| output_card(s, k, tid, it.n, call, &shown(call))));
    }
    c
}

/// A sentence's clauses in a row, `·` between them: the verb in words, the object as a chip when
/// it names one thing (a path cut in the middle, anything else at the end, the whole value as the
/// CLI reported it one hover away), a muted note, and the result tag. `obj_key` keys each object.
fn clauses(k: &Kit, key: &str, parts: &[crate::tool_runs::Part], obj_key: impl Fn(usize) -> String) -> El {
    use loom_core::activity::ObjectKind;
    let mut r = row().gap(6.0).center_y().min_w(0.0);
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            r = r.child(theme::faint(k, "·").a11y_hidden());
        }
        r = r.child(text(p.verb.clone()).key(format!("{key}:verb:{i}")).font(k.ty.text_xsmall).color(k.c.text_muted));
        if !p.object.is_empty() {
            let el = text(p.object.replace('\n', " ")).key(obj_key(i)).font(theme::mono(k.ty.text_xsmall)).color(if p.chip { k.c.text_base } else { k.c.text_muted });
            let whole = p.full.replace('\n', " ");
            let el = if p.kind == ObjectKind::Path { trunc::middle(el, whole) } else { trunc::end(el, whole) }.shrink();
            r = r.child(if p.chip { row().h(18.0).px(5.0).center_y().radius(5.0).fill(k.c.hover).min_w(0.0).shrink().child(el) } else { el });
        }
        if !p.note.is_empty() {
            let note = p.note.replace('\n', " ");
            r = r.child(trunc::end(text(note.clone()).key(format!("{key}:note:{i}")).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_faint), note).shrink());
        }
        if let Some(t) = &p.tag {
            r = r.child(result_tag(k, format!("{key}:tag:{i}"), t));
        }
    }
    r
}

/// A longer run's clauses as one line of text, cut at its end: each verb in words, a named
/// object on a chip, line counts in place. Test and failure tags come back separately, for the
/// row to show where the cut cannot reach them.
fn rich_clauses(k: &Kit, parts: &[crate::tool_runs::Part]) -> (El, Vec<loom_core::activity::Tag>) {
    use loom_core::activity::Tag;
    use rune::Span;
    let (mut content, mut spans, mut aside) = (String::new(), Vec::new(), Vec::new());
    let mut push = |content: &mut String, s: &str, span: Option<Span>| {
        let start = content.len();
        content.push_str(s);
        if let Some(sp) = span {
            spans.push(Span { start: start as u32, end: content.len() as u32, ..sp });
        }
    };
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            push(&mut content, " · ", Some(Span::new(0, 0).color(k.c.text_faint)));
        }
        push(&mut content, &p.verb, None);
        if !p.object.is_empty() {
            content.push(' ');
            let obj = p.object.replace('\n', " ");
            // Names (files, programs, tools) are Tech; a count reads as words.
            let sp = Span::new(0, 0).color(if p.chip { k.c.text_base } else { k.c.text_muted });
            let sp = if p.kind == loom_core::activity::ObjectKind::Text { sp } else { sp.mono() };
            if p.chip {
                content.push(' ');
                push(&mut content, &obj, Some(sp.bg(k.c.hover, 3.0)));
                content.push(' ');
            } else {
                push(&mut content, &obj, Some(sp));
            }
        }
        if !p.note.is_empty() {
            content.push(' ');
            push(&mut content, &p.note.replace('\n', " "), Some(Span::new(0, 0).mono().color(k.c.text_faint)));
        }
        match &p.tag {
            Some(Tag::Diff(d)) => {
                let both = d.added == 0 && d.removed == 0;
                if d.added > 0 || both {
                    content.push(' ');
                    push(&mut content, &format!("+{}", d.added), Some(Span::new(0, 0).mono().color(k.c.success.icon)));
                }
                if d.removed > 0 || both {
                    content.push(' ');
                    push(&mut content, &format!("\u{2212}{}", d.removed), Some(Span::new(0, 0).mono().color(k.c.danger.icon)));
                }
            }
            Some(t) => aside.push(t.clone()),
            None => {}
        }
    }
    let el = text(content.clone()).font(k.ty.text_xsmall).color(k.c.text_muted).spans(spans);
    (trunc::end(el, content), aside)
}

/// A result tag. Line counts are quiet Tech, `+12` green and `−3` red; test counts and failures
/// are tinted pills whose words say the result on their own (never colour alone).
fn result_tag(k: &Kit, key: String, tag: &loom_core::activity::Tag) -> El {
    use loom_core::activity::{Tag, Tone};
    if let Tag::Diff(d) = tag {
        let n = |s: String, c| text(s).font(theme::mono(k.ty.text_xsmall)).color(c);
        let both = d.added == 0 && d.removed == 0;
        let r = row().key(key).gap(4.0).center_y();
        let r = if d.added > 0 || both { r.child(n(format!("+{}", d.added), k.c.success.icon)) } else { r };
        return if d.removed > 0 || both { r.child(n(format!("\u{2212}{}", d.removed), k.c.danger.icon)) } else { r };
    }
    let ink = match tag.tone() {
        Tone::Quiet => k.c.text_muted,
        Tone::Success => k.c.success.icon,
        Tone::Warning => k.c.warning.icon,
        Tone::Danger => k.c.danger.icon,
        Tone::Accent => k.c.text_accent,
    };
    theme::pill(k, tag.words(), ink).key(key)
}

/// A command's output as a log card, when it has output and its card is open (by hand, or while
/// it runs or after it failed).
fn output_card(s: &UiState, k: &Kit, tid: &str, n: u64, it: &ToolCall, shown: &str) -> Option<El> {
    if !has_output(it) {
        return None;
    }
    let id = format!("{tid}:{n}");
    if !super::log_card::is_open(s, &id, it.status) {
        return None;
    }
    let state = match it.status {
        ToolStatus::Running => "running",
        ToolStatus::Error => "failed",
        ToolStatus::Interrupted => "interrupted",
        ToolStatus::Ok => "done",
    };
    let src = super::log_card::Source {
        id,
        key: format!("log:{n}"),
        title: "Output".to_owned(),
        meta: format!("{} · {state}", loom_core::activity::tool_label(&it.tool)),
        failed: it.status == ToolStatus::Error,
        source: shown.to_owned(),
        text: &it.text,
        live: it.status == ToolStatus::Running,
    };
    Some(theme::motion::appear(super::log_card::card(s, k, src), theme::motion::CARD))
}

/// A command call with output to show in a log card.
fn has_output(it: &ToolCall) -> bool {
    loom_core::logstream::is_command_tool(&it.tool) && !it.text.trim().is_empty()
}

/// One transcript item. `shown` is the tool detail as displayed (paths made relative).
fn user_item(s: &UiState, k: &Kit, r: theme::Rhythm, it: &TranscriptItem, (key, state_key): (String, String), io_gap: bool, bubble_inner_w: f32) -> El {
    let note = match it.body {
        Item::Local { .. } => Some("Sending…"),
        Item::User { status: Delivery::Sent, steer: Some(Steer::Steering), .. } => Some("steering: the agent reads it at its next step"),
        Item::User { status: Delivery::Sent, steer: Some(Steer::Steered), .. } => Some("steered into the running turn"),
        Item::User { status: Delivery::Pending | Delivery::Sending, .. } => Some("waiting to be delivered"),
        Item::User { status: Delivery::Uncertain, .. } => Some("delivery uncertain · not re-sent"),
        Item::User { status: Delivery::Failed, .. } => Some("not delivered"),
        Item::User { status: Delivery::Sent, steer: None, .. } | Item::User { status: Delivery::Queued | Delivery::Removed, .. }
        | Item::Assistant { .. } | Item::System { .. } | Item::Tool(_) | Item::Permission(_) | Item::Report(_) | Item::Handoff { .. } | Item::Unknown(_) => None,
    };
    let (words, images) = crate::images::message_images(it.text(), &[]);
    let bubble = (!words.trim().is_empty()).then(|| super::conversation::user_bubble_box(s, k, r, &key, state_key, &words, bubble_inner_w));
    let bubble = bubble.map(|b| if matches!(it.body, Item::Local { .. }) { b.opacity(PENDING_OPACITY) } else { b });
    let tiles = super::viewer::message_tiles(s, k, &key, &images);
    let pb = if io_gap { r.io_gap_extra } else { 0.0 };
    col().key(key).w_full().pl(theme::BUBBLE_INSET).pb(pb).items_end().gap(6.0).children(bubble).children(tiles).children(note.map(|n| theme::faint(k, n)))
}

fn tool_call_item(s: &UiState, k: &Kit, tid: &str, n: u64, call: &ToolCall, shown: &str, key: String) -> El {
    let ink = theme::tool_ink(k, call.status);
    let part = crate::tool_runs::call_part(call, |_| shown.to_owned());
    let line = loom_core::activity::sentence(&call.tool, &call.detail, &call.text).line(call.status, shown);
    let r = row()
        .key(key)
        .w_full()
        .h(26.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(k.radius.sm)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_weak)
        .role("listitem")
        .label(line)
        .child(theme::dot(ink))
        .child(clauses(k, &format!("item:{n}"), std::slice::from_ref(&part), |_| format!("item:{n}:detail")).grow(1.0).shrink());
    if !has_output(call) {
        return r;
    }
    let id = format!("{tid}:{n}");
    let open = super::log_card::is_open(s, &id, call.status);
    let anchor = format!("item:{n}");
    k.interactive(r.role("button").expanded(open).focusable(true).help(if open { "Hide output" } else { "Show output" }).on_press(move |s: &mut UiState, tx: &mut Tx| {
        tx.keep_on_screen(anchor.clone());
        super::log_card::toggle(s, &id, open);
    }).clip_rounded(k.radius.sm))
}

#[expect(clippy::too_many_arguments, reason = "each argument is an independent input; a parameter type comes with the type cuts")]
#[expect(clippy::fn_params_excessive_bools, reason = "live, editable, and io_gap are independent inputs of one item; a parameter type comes with the type cuts")]
fn item(s: &UiState, k: &Kit, r: theme::Rhythm, slug: &str, tid: &str, it: &TranscriptItem, shown: &str, live: bool, editable: bool, io_gap: bool, bubble_inner_w: f32, links: &crate::prose::Links, target: &super::openui::ActionTarget) -> El {
    let key = format!("item:{}", it.n);
    match &it.body {
        Item::User { .. } | Item::Local { .. } => user_item(s, k, r, it, (key, super::conversation::thread_bubble_key(slug, tid, it.n)), io_gap, bubble_inner_w),
        Item::Assistant { text: said } => {
            col().key(key.clone()).w_full().gap(2.0).child(crate::prose::citable(crate::prose::markdown_with_cards(k, said, &key, Wrap::Anywhere, Body::Settled, crate::prose::Weight::Normal, links, target, s.genui_cards.snapshot(&crate::genui::entry_key_for(&target.scope_key(), &key), false)), Target::Thread(tid.to_owned()), key))
        }
        Item::Tool(call) => tool_call_item(s, k, tid, it.n, call, shown, key),
        Item::Permission(q) => permission(s, k, r, slug, tid, key, q, None),
        Item::Report(rep) => {
            use loom_core::report::ReportStatus;
            let (label, ink) = if live && !rep.options.is_empty() {
                ("Waiting on you", k.c.warning.icon)
            } else {
                match rep.status {
                    ReportStatus::NeedsInput => ("Needs input", k.c.warning.icon),
                    ReportStatus::Blocked => ("Blocked", k.c.danger.icon),
                    ReportStatus::InProgress => ("In progress", k.c.text_accent),
                    ReportStatus::Done => ("Done", k.c.success.icon),
                }
            };
            let mut c = theme::conv_card(k, r).key(key.clone()).child(row().w_full().px(r.card_px).pt(r.card_py).gap(8.0).center_y().child(text("Report").font(k.ty.text_xsmall_medium).color(k.c.text_muted)).child(theme::pill(k, label, ink))).child(col().w_full().px(r.card_px).pt(6.0).pb(r.card_py).child(crate::prose::markdown_with_cards(k, &loom_core::model::with_card_text(&rep.text, &rep.ui), &key, Wrap::Anywhere, Body::Settled, crate::prose::Weight::Normal, links, target, s.genui_cards.snapshot(&crate::genui::entry_key_for(&target.scope_key(), &key), false))));
            if !rep.safeguards.is_empty() { c = c.child(super::checks::report_receipts(s, k, tid, it.n, &rep.safeguards, editable)); }
            if !rep.options.is_empty() { c = c.child(col().w_full().px(r.card_px).pb(r.card_py).child(decision_options(s, k, slug, tid, it.n, rep, live))); }
            if !rep.detail.is_empty() { c = c.child(row().w_full().px(r.card_px).pb(r.card_py).child(theme::faint(k, rep.detail.clone()))); }
            c
        }
        Item::System { .. } | Item::Handoff { .. } | Item::Unknown(_) => {
            col().key(key).w_full().child(system_line(s, k, it.text()))
        }
    }
}

fn system_line(s: &UiState, k: &Kit, raw: &str) -> El {
    const PREFIX: &str = "Reused the build of ";
    let resolved = match raw.strip_prefix(PREFIX) {
        Some(rest) => {
            let end = rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_').unwrap_or(rest.len());
            let (id, tail) = (&rest[..end], &rest[end..]);
            if id.strip_prefix("t-").is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())) {
                if s.thread(id).is_some() { Cow::Owned(format!("{PREFIX}@{id}{tail}")) } else { Cow::Owned(format!("{PREFIX}a previous thread{tail}")) }
            } else { Cow::Borrowed(raw) }
        }
        None => Cow::Borrowed(raw),
    };
    super::mention::linked(s, k, &resolved, |shown| text(shown).font(k.ty.text_xsmall).color(k.c.text_faint).wrap_anywhere())
}

/// A decision card's answers: research / multi-choice / follow-up decisions use the structured
/// in-thread decision gate (single- or multi-select with explicit Confirm, optional staging, and
/// "None · Mark done" escape hatch); legacy code-thread single-choice prompts keep 1-click rows.
pub fn decision_options(s: &UiState, k: &Kit, slug: &str, tid: &str, n: u64, it: &TurnReport, live: bool) -> El {
    let kind = s.thread(tid).map_or(ThreadKind::Research, ThreadMeta::kind);
    if it.uses_decision_gate(kind) {
        return decision_gate_card(s, k, slug, tid, n, it, live);
    }
    legacy_decision_options(s, k, slug, tid, n, it, live)
}

fn legacy_decision_options(s: &UiState, k: &Kit, slug: &str, tid: &str, n: u64, it: &TurnReport, live: bool) -> El {
    let key = decision_key(slug, tid, n);
    if let Some(said) = s.answering(&key).filter(|_| live) {
        return pending_answer_line(k, format!("decision:{tid}:{n}:pending"), said);
    }
    let mut list = col().key(format!("decision:{tid}:{n}")).w_full().gap(6.0).role("list").label("Options");
    for (i, c) in it.options.iter().enumerate() {
        let recommended = it.recommended == Some(i) && !c.destructive;
        let picked = it.picked == Some(i);
        let ink = if live || picked { k.c.text_base } else { k.c.text_muted };
        let mut words = col().gap(2.0).grow(1.0).shrink().child(text(c.label.clone()).font(k.ty.ui_medium).color(ink).wrap());
        if !c.description.is_empty() {
            words = words.child(text(c.description.clone()).font(k.ty.text_xsmall).color(k.c.text_muted).wrap());
        }
        let border = if picked { k.c.text_accent } else if live && c.destructive { k.c.danger.icon } else { k.c.border_weak };
        let mut r = row().key(format!("decision:{tid}:{n}:{i}")).w_full().px(10.0).py(8.0).gap(8.0).center_y().radius(k.radius.md).border(1.0, border).child(words);
        if c.destructive { r = r.child(theme::pill(k, "Destructive", k.c.danger.icon)); }
        if recommended { r = r.child(theme::pill(k, "Recommended", k.c.text_accent)); }
        if picked { r = r.child(theme::pill(k, "Picked", k.c.success.icon)); }
        let mut label = format!("{}. {}", c.label, c.description);
        if c.destructive { label.push_str(". Destructive"); }
        if recommended { label.push_str(". Recommended"); }
        if live {
            let (sl, th, key, said) = (slug.to_owned(), tid.to_owned(), key.clone(), c.label.clone());
            r = r.role("button").label(label).focusable(true).help("Send this answer to the thread").on_press(move |s: &mut UiState| s.answer_card(&key, said.clone(), Command::AnswerDecision { slug: sl.clone(), tid: th.clone(), n, pick: i }));
            list = list.child(k.interactive(r.press_scale(theme::motion::PRESS_SCALE)));
        } else {
            list = list.child(r.role("listitem").label(label));
        }
    }
    if live { list = list.child(theme::faint(k, "Pick one, or reply in your own words.")); }
    else if it.picked.is_none() { list = list.child(theme::faint(k, "Answered in a message, or no longer open.")); }
    list
}

fn decision_gate_card(s: &UiState, k: &Kit, slug: &str, tid: &str, n: u64, it: &TurnReport, live: bool) -> El {
    let key = decision_key(slug, tid, n);
    let selected: Vec<usize> = if live {
        s.decision_picks.get(&key).cloned().unwrap_or_default()
    } else if let Some(DecisionResolution::Chosen { picks, .. }) = &it.decision {
        picks.clone()
    } else if let Some(p) = it.picked {
        vec![p]
    } else {
        Vec::new()
    };
    let pending = live && s.answering(&key).is_some();
    let list_role = if live && !pending && !it.multi_select { "radiogroup" } else { "list" };
    let mut rows = col().key(format!("decision:{tid}:{n}:list")).w_full().gap(6.0).role(list_role).label("Decision options");
    for (i, c) in it.options.iter().enumerate() {
        let is_sel = selected.contains(&i);
        let row_state = if live && !pending { DecisionOptionState::Live { selected: is_sel } } else { DecisionOptionState::Settled { chosen: is_sel } };
        rows = rows.child(decision_gate_option(k, (slug, tid), n, i, c, it, row_state));
    }
    let footer = decision_gate_footer(s, k, slug, tid, n, it, live, &selected);
    col()
        .key(format!("decision:{tid}:{n}"))
        .w_full()
        .pt(10.0)
        .gap(10.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
        .child(decision_gate_head(s, k, tid, n, it, live))
        .child(rows)
        .child(footer)
}

fn decision_gate_head(s: &UiState, k: &Kit, tid: &str, n: u64, it: &TurnReport, live: bool) -> El {
    let (kind, st) = s.thread(tid).map_or((ThreadKind::Research, StateKind::Idle), |t| (t.kind(), t.state.kind()));
    let resolves = it.resolves_on_decision(kind);
    let done = matches!(st, StateKind::Resolved | StateKind::Idle);
    let (icon, tile_ink, sub_text, sub_ink) = if live {
        let prompt = if resolves { "Waiting on you · Inspect options, then choose to resolve" } else { "Waiting on you · Pick your answer to continue this thread" };
        (&theme::ASK, k.c.warning.icon, prompt, k.c.warning.icon)
    } else {
        match &it.decision {
            Some(DecisionResolution::Chosen { .. }) if !resolves => (&theme::CHECK, k.c.success.icon, "Answer sent to thread", k.c.success.icon),
            Some(DecisionResolution::Chosen { .. }) if st == StateKind::ReadyForReview => (&theme::CHECK, k.c.success.icon, "Decision recorded · Ready for review", k.c.success.icon),
            Some(DecisionResolution::Chosen { .. }) if done => (&theme::CHECK, k.c.success.icon, "Decision recorded · Thread marked Done", k.c.success.icon),
            Some(DecisionResolution::Chosen { .. }) => (&theme::CHECK, k.c.success.icon, "Decision recorded", k.c.success.icon),
            Some(DecisionResolution::ClosedNone) if st == StateKind::ReadyForReview => (&theme::CHECK, k.c.text_muted, "Closed without follow-up · Ready for review", k.c.text_muted),
            Some(DecisionResolution::ClosedNone) if done => (&theme::CHECK, k.c.text_muted, "Closed without follow-up · Thread marked Done", k.c.text_muted),
            Some(DecisionResolution::ClosedNone) => (&theme::CHECK, k.c.text_muted, "Closed without follow-up", k.c.text_muted),
            None if it.picked.is_some() => (&theme::CHECK, k.c.success.icon, "Decision recorded", k.c.success.icon),
            None => (&theme::CHECK, k.c.text_muted, "Answered in a message, or no longer open", k.c.text_muted),
        }
    };
    let heading = if it.question.trim().is_empty() { "Choose how to proceed".to_owned() } else { it.question.clone() };
    row()
        .key(format!("decision:{tid}:{n}:head"))
        .w_full()
        .gap(10.0)
        .items_start()
        .child(theme::state_tile(k, icon, tile_ink).key(format!("decision:{tid}:{n}:tile")))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(text(heading).font(k.ty.ui_medium).color(k.c.text_base).wrap())
                .child(text(sub_text).font(k.ty.text_xsmall).color(sub_ink).wrap()),
        )
        .children(live.then(|| theme::tech(k, if it.multi_select { "Pick 1 or more" } else { "Pick 1" }).nowrap()))
}

#[derive(Clone, Copy)]
enum DecisionOptionState {
    Live { selected: bool },
    Settled { chosen: bool },
}

fn decision_indicator(k: &Kit, multi: bool, state: DecisionOptionState) -> El {
    let r = if multi { 4.0 } else { 8.0 };
    let base = rune::el().w(16.0).h(16.0).mt(2.0).radius(r).center().a11y_hidden();
    match state {
        DecisionOptionState::Settled { chosen: true } => base.fill(k.c.success.icon).child(rune::icon(&theme::CHECK, 10.0).color(k.c.bg_base)),
        DecisionOptionState::Live { selected: true } => base.fill(k.c.text_accent).child(rune::icon(&theme::CHECK, 10.0).color(k.c.bg_base)),
        DecisionOptionState::Live { selected: false } | DecisionOptionState::Settled { chosen: false } => base.border(1.5, k.c.text_faint),
    }
}

fn decision_gate_option(k: &Kit, (slug, tid): (&str, &str), n: u64, i: usize, c: &loom_core::report::Choice, it: &TurnReport, state: DecisionOptionState) -> El {
    let (live, selected, settled_picked) = match state {
        DecisionOptionState::Live { selected } => (true, selected, false),
        DecisionOptionState::Settled { chosen } => (false, chosen, chosen),
    };
    let recommended = it.recommended == Some(i) && !c.destructive;
    let ink = if live || selected { k.c.text_base } else { k.c.text_muted };
    let mut top = row().w_full().gap(6.0).center_y().flex_wrap().child(text(c.label.clone()).font(k.ty.ui_medium).color(ink).wrap());
    if c.destructive { top = top.child(theme::pill(k, "Destructive", k.c.danger.icon)); }
    if recommended { top = top.child(theme::pill(k, "Recommended", k.c.text_accent)); }
    if settled_picked { top = top.child(theme::pill(k, "Chosen", k.c.success.icon)); }
    let mut body = col().grow(1.0).shrink().min_w(0.0).gap(3.0).child(top);
    if !c.description.is_empty() {
        body = body.child(text(c.description.clone()).font(k.ty.text_xsmall).color(k.c.text_muted).wrap());
    }
    if let Some(sug) = &c.follow_up {
        let target_label = sug.repo.clone().unwrap_or_else(|| "Research".into());
        let target_ink = if sug.repo.is_some() { theme::value_inks(k).path } else { k.c.text_muted };
        body = body.child(
            row().w_full().pt(2.0).gap(6.0).center_y().flex_wrap()
                .child(text("Follow-up").font(k.ty.caption()).color(k.c.text_faint))
                .child(rune::icon(&theme::ARROW, 11.0).color(k.c.text_faint).a11y_hidden())
                .child(theme::pill(k, target_label, target_ink))
                .child(trunc::end(text(sug.title.clone()).font(k.ty.caption()).color(k.c.text_muted), sug.title.clone()).shrink().min_w(0.0)),
        );
    }
    let border = if settled_picked { k.c.success.icon } else if selected { k.c.text_accent } else if live && c.destructive { k.c.danger.icon } else { k.c.border_weak };
    let mut r = row().key(format!("decision:{tid}:{n}:{i}")).w_full().px(12.0).py(10.0).gap(10.0).items_start().radius(k.radius.md).border(1.0, border)
        .child(decision_indicator(k, it.multi_select, state))
        .child(body);
    if settled_picked { r = r.fill(k.c.success.icon.alpha(if k.dark { 0.12 } else { 0.10 })); } else if selected { r = r.fill(theme::selected_fill(k)); }
    let mut label = if c.description.is_empty() { c.label.clone() } else { format!("{}. {}", c.label, c.description) };
    if recommended { label.push_str(". Recommended"); }
    if c.destructive { label.push_str(". Destructive"); }
    if !live { return r.role("listitem").label(label); }
    let (key, multi) = (decision_key(slug, tid, n), it.multi_select);
    let role = if multi { "checkbox" } else { "radio" };
    let help = if multi { "Toggle this option (select one or more, then confirm below)" } else { "Select this option, then confirm below" };
    let r = r.role(role).label(label).checked(selected).focusable(true).help(help).on_press(move |s: &mut UiState| {
        let entry = s.decision_picks.entry(key.clone()).or_default();
        if multi {
            if let Some(pos) = entry.iter().position(|&x| x == i) { entry.remove(pos); } else { entry.push(i); entry.sort_unstable(); }
        } else {
            *entry = vec![i];
        }
    });
    k.interactive(r.press_scale(theme::motion::PRESS_SCALE))
}

#[expect(clippy::too_many_arguments, reason = "footer takes decision card identifiers, report, and current selection")]
fn decision_gate_footer(s: &UiState, k: &Kit, slug: &str, tid: &str, n: u64, it: &TurnReport, live: bool, selected: &[usize]) -> El {
    let key = decision_key(slug, tid, n);
    if live && let Some(said) = s.answering(&key) {
        return row().key(format!("decision:{tid}:{n}:pending-row")).w_full().h(36.0).pt(8.0).center_y()
            .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
            .child(pending_answer_line(k, format!("decision:{tid}:{n}:pending"), said));
    }
    if live {
        let kind = s.thread(tid).map_or(ThreadKind::Research, ThreadMeta::kind);
        return decision_live_actions(k, slug, tid, n, it, selected, it.resolves_on_decision(kind));
    }
    let st = s.thread(tid).map_or(StateKind::Idle, |t| t.state.kind());
    match &it.decision {
        Some(DecisionResolution::ClosedNone) => {
            let note = match st {
                StateKind::ReadyForReview => "Closed without follow-up · Ready for review · 0 follow-up threads started.",
                StateKind::Resolved | StateKind::Idle => "Closed without follow-up · Thread marked Done · 0 follow-up threads started.",
                StateKind::WaitingOnYou | StateKind::Working | StateKind::Queued | StateKind::Landing | StateKind::Failed | StateKind::Stopped => "Closed without follow-up · 0 follow-up threads started.",
            };
            row().key(format!("decision:{tid}:{n}:closed")).w_full().pt(8.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
                .child(theme::faint(k, note).wrap())
        }
        Some(DecisionResolution::Chosen { picks, spawned, dismissed, .. }) => {
            decision_settled_follow_ups(s, k, slug, tid, n, it, picks, spawned, dismissed)
        }
        None => row().key(format!("decision:{tid}:{n}:settled")).w_full().pt(8.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
            .child(theme::faint(k, if it.picked.is_some() { "Decision recorded." } else { "Answered in a message, or no longer open." }).wrap()),
    }
}

fn decision_live_actions(k: &Kit, slug: &str, tid: &str, n: u64, it: &TurnReport, selected: &[usize], resolves: bool) -> El {
    let key = decision_key(slug, tid, n);
    let n_sel = selected.len();
    let n_follow = selected.iter().filter(|&&i| it.options.get(i).and_then(|o| o.follow_up.as_ref()).is_some()).count();
    let commit_label = if n_sel == 0 {
        "Select an option".to_owned()
    } else if !resolves {
        if n_sel == 1 { "Send answer".to_owned() } else { format!("Send ({n_sel})") }
    } else if n_follow == 1 {
        "Confirm & start".to_owned()
    } else if n_follow > 1 {
        format!("Confirm & start ({n_follow})")
    } else if n_sel == 1 {
        "Confirm choice".to_owned()
    } else {
        format!("Confirm ({n_sel})")
    };
    let commit_help = if !resolves {
        "Send your selection to this thread so it can continue"
    } else if n_follow > 0 {
        "Resolve this decision and start the selected follow-up thread(s)"
    } else {
        "Resolve this decision and mark the thread Done"
    };
    let (sl1, th1, k1, picks1, said1) = (slug.to_owned(), tid.to_owned(), key.clone(), selected.to_vec(), commit_label.clone());
    let commit = Button::new(commit_label).variant(ButtonVariant::Contrast).control_size(ControlSize::Regular).disabled(n_sel == 0)
        .help(commit_help)
        .on_press(move |s: &mut UiState| {
            s.answer_card(&k1, said1.clone(), Command::Decision { slug: sl1.clone(), tid: th1.clone(), n, op: DecisionOp::Resolve { picks: picks1.clone(), launch: DecisionLaunchMode::AutoStart } });
        })
        .build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("decision:{tid}:{n}:confirm"));
    let mut bar = row().key(format!("decision:{tid}:{n}:actions")).w_full().h(36.0).pt(8.0).gap(8.0).center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
        .child(commit);
    if it.has_follow_ups() {
        let (sl2, th2, k2, picks2) = (slug.to_owned(), tid.to_owned(), key.clone(), selected.to_vec());
        let stage = Button::new("Stage first").variant(theme::SECONDARY_BUTTON).control_size(ControlSize::Regular).disabled(n_follow == 0)
            .help("Resolve this thread and review chosen follow-ups inline before starting any thread")
            .on_press(move |s: &mut UiState| {
                s.answer_card(&k2, "Staged follow-ups", Command::Decision { slug: sl2.clone(), tid: th2.clone(), n, op: DecisionOp::Resolve { picks: picks2.clone(), launch: DecisionLaunchMode::StageInline } });
            })
            .build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("decision:{tid}:{n}:stage"));
        bar = bar.child(stage);
    }
    if resolves {
        let (sl3, th3, k3) = (slug.to_owned(), tid.to_owned(), key);
        let close_none = Button::new("None · Done").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular)
            .help("Close this thread without starting follow-up threads or spending extra tokens")
            .on_press(move |s: &mut UiState| {
                s.answer_card(&k3, "None · Done", Command::Decision { slug: sl3.clone(), tid: th3.clone(), n, op: DecisionOp::CloseNone });
            })
            .build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("decision:{tid}:{n}:close-none"));
        bar = bar.child(close_none);
    }
    bar
}

#[expect(clippy::too_many_arguments, reason = "settled follow-up rows need card context and resolution collections")]
fn decision_settled_follow_ups(
    s: &UiState,
    k: &Kit,
    slug: &str,
    tid: &str,
    n: u64,
    it: &TurnReport,
    picks: &[usize],
    spawned: &[DecisionSpawn],
    dismissed: &[usize],
) -> El {
    let follow_picks: Vec<(usize, &loom_core::model::Suggestion)> = picks.iter().filter_map(|&idx| it.options.get(idx).and_then(|o| o.follow_up.as_ref()).map(|s| (idx, s))).collect();
    let spawn_for = |idx: usize| spawned.iter().find(|s| s.option == idx).map(|s| s.thread.as_str());
    let staged_count = follow_picks.iter().filter(|(idx, _)| spawn_for(*idx).is_none() && !dismissed.contains(idx)).count();
    let all_key = format!("decision:{slug}:{tid}:{n}:staged:all");
    let all_pending = s.answering(&all_key).is_some();
    let kind = s.thread(tid).map_or(ThreadKind::Research, ThreadMeta::kind);
    let summary_note = if it.resolves_on_decision(kind) { "Decision settled · Receipt logged in Coordinator." } else { "Answer sent to thread · Receipt logged in Coordinator." };
    let mut head = row().w_full().gap(8.0).center_y()
        .child(theme::faint(k, summary_note).wrap().grow(1.0).shrink());
    if let Some(said) = s.answering(&all_key) {
        head = head.child(theme::pill(k, said, k.c.text_muted).key(format!("decision:{tid}:{n}:start-all-pending")));
    } else if staged_count > 1 {
        let (sl, th, ak) = (slug.to_owned(), tid.to_owned(), all_key);
        head = head.child(
            Button::new(format!("Start all staged ({staged_count})")).variant(ButtonVariant::Contrast).control_size(ControlSize::Regular)
                .help("Start every remaining staged follow-up thread")
                .on_press(move |s: &mut UiState| s.answer_card(&ak, "Starting…", Command::Decision { slug: sl.clone(), tid: th.clone(), n, op: DecisionOp::StartStaged { option: None } }))
                .build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("decision:{tid}:{n}:start-all")),
        );
    }
    let mut box_el = col().key(format!("decision:{tid}:{n}:settled")).w_full().pt(8.0).gap(6.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
        .child(head);
    for (idx, sug) in follow_picks {
        box_el = box_el.child(decision_follow_up_row(s, k, slug, tid, n, idx, sug, spawn_for(idx), dismissed.contains(&idx), all_pending));
    }
    box_el
}

#[expect(clippy::too_many_arguments, reason = "extracted follow-up row keeps decision_settled_follow_ups under 60 lines")]
#[expect(clippy::fn_params_excessive_bools, reason = "dismissed and all_pending are independent display predicates")]
fn decision_follow_up_row(s: &UiState, k: &Kit, slug: &str, tid: &str, n: u64, idx: usize, sug: &loom_core::model::Suggestion, spawned: Option<&str>, dismissed: bool, all_pending: bool) -> El {
    let target_label = sug.repo.clone().unwrap_or_else(|| "Research".into());
    let target_ink = if sug.repo.is_some() { theme::value_inks(k).path } else { k.c.text_muted };
    let dot_ink = if spawned.is_some() { k.c.text_accent } else { k.c.text_faint };
    let r = row().key(format!("decision:{tid}:{n}:follow:{idx}")).w_full().px(10.0).py(7.0).gap(8.0).center_y().radius(k.radius.md).fill(k.c.layer_02)
        .child(theme::dot(dot_ink))
        .child(trunc::end(text(sug.title.clone()).font(k.ty.ui_medium).color(k.c.text_base), sug.title.clone()).grow(1.0).shrink().min_w(0.0))
        .child(theme::pill(k, target_label, target_ink));
    let row_key = format!("decision:{slug}:{tid}:{n}:staged:{idx}");
    if let Some(child_tid) = spawned {
        let cid = child_tid.to_owned();
        return r.child(
            Button::new("Open thread").variant(theme::SECONDARY_BUTTON).control_size(ControlSize::Regular)
                .on_press(move |s: &mut UiState, tx: &mut Tx| { tx.instant(); s.open_thread(&cid); })
                .build(k).press_scale(theme::motion::PRESS_SCALE).label(format!("Open thread: {}", sug.title)).key(format!("decision:{tid}:{n}:open:{idx}")),
        );
    }
    if dismissed { return r.child(theme::pill(k, "Skipped", k.c.text_muted)); }
    if let Some(said) = s.answering(&row_key).or(all_pending.then_some("Starting…")) {
        return r.child(theme::pill(k, said, k.c.text_muted).key(format!("decision:{tid}:{n}:staged-pending:{idx}")));
    }
    let (sl_s, th_s, rk_s, sl_d, th_d, rk_d) = (slug.to_owned(), tid.to_owned(), row_key.clone(), slug.to_owned(), tid.to_owned(), row_key);
    r.child(
        Button::new("Start thread").variant(theme::SECONDARY_BUTTON).control_size(ControlSize::Regular)
            .help(format!("Start follow-up thread: {}", sug.title))
            .on_press(move |s: &mut UiState| s.answer_card(&rk_s, "Starting…", Command::Decision { slug: sl_s.clone(), tid: th_s.clone(), n, op: DecisionOp::StartStaged { option: Some(idx) } }))
            .build(k).press_scale(theme::motion::PRESS_SCALE).label(format!("Start thread: {}", sug.title)).key(format!("decision:{tid}:{n}:start:{idx}")),
    ).child(
        Button::new("Skip").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular)
            .help(format!("Back out without starting {}", sug.title))
            .on_press(move |s: &mut UiState| s.answer_card(&rk_d, "Skipping…", Command::Decision { slug: sl_d.clone(), tid: th_d.clone(), n, op: DecisionOp::DismissStaged { option: idx } }))
            .build(k).press_scale(theme::motion::PRESS_SCALE).label(format!("Skip staged thread: {}", sug.title)).key(format!("decision:{tid}:{n}:skip:{idx}")),
    )
}

/// A permission prompt lives in the thread, and only here: Allow once, Allow for this thread,
/// or Deny. The coordinator conversation mirrors it as a read-only line that opens this thread.
/// Nothing answers it but the user.
///
/// The scope guard decides the rest. Inside the worktree the card also offers "Always allow in
/// this project". Outside it, the card says why in one sentence and offers only the narrow grant
/// it computed; the thread-wide allow is withheld, because it would let every later call of the
/// tool through unchecked. A call Loom always asks about offers no grant at all.
///
/// While open it is the most consequential thing on screen, so it differs in kind, not tint: the
/// raised surface with its shadow and the amber lock tile at its top-left. Answered, it goes quiet:
/// one Faint receipt line ("Allowed once · <command>") that a press opens to the full record.
/// `error` is the line saying the last answer did not go through (`write-error:perm:<req>`).
fn permission_controls(s: &UiState, k: &Kit, slug: &str, tid: &str, it: &PermissionAsk, error: Option<El>) -> El {
    use loom_core::scope::ScopeReach;
    let req = it.id.clone();
    let inside = matches!(it.scope, None | Some(ScopeReach::Inside));
    let btn = |label: &str, variant: ButtonVariant, choice: PermChoice, suffix: &str| {
        let (sl, th, rq, said) = (slug.to_owned(), tid.to_owned(), req.clone(), label.to_owned());
        Button::new(label).variant(variant).control_size(ControlSize::Regular)
            .on_press(move |s: &mut UiState| {
                s.perm_deny_notes.remove(&rq);
                s.answer_card(&rq, said.clone(), Command::AnswerPermission { slug: sl.clone(), tid: th.clone(), req: rq.clone(), choice: choice.clone() });
            })
            .build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("perm:{req}:{suffix}"))
    };
    let r = theme::rhythm_from_kit(k);
    let sec = theme::SECONDARY_BUTTON;
    let grant = it.scope.as_ref().and_then(|r| r.grant());
    let mut buttons = row().w_full().px(r.card_px).pb(8.0).gap(8.0).flex_wrap().child(btn("Allow once", ButtonVariant::Contrast, PermChoice::AllowOnce, "allow"));
    if inside {
        buttons = buttons.child(btn("Allow for this thread", sec, PermChoice::AllowSession, "allow-session"))
            .child(btn("Always allow in this project", sec, PermChoice::AllowInProject, "allow-project").help(format!("Every thread of this project may use {} inside its worktree without asking. Revoke it in Settings.", loom_core::activity::tool_label(&it.tool))));
    }
    if let Some(g) = grant {
        buttons = buttons.child(btn("Always allow here", sec, PermChoice::AllowOutside, "allow-outside").help(format!("Keeps a project grant: {}. Revoke it in Settings.", g.label)));
    }
    let (sl_d, th_d, rq_d) = (slug.to_owned(), tid.to_owned(), req.clone());
    let deny_btn = Button::new("Deny").variant(sec).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| s.answer_permission_deny(sl_d.clone(), th_d.clone(), rq_d.clone())).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("perm:{req}:deny"));
    let (sl_n, th_n, rq_e, rq_s) = (slug.to_owned(), tid.to_owned(), req.clone(), req.clone());
    let note_input = rune_kit::TextInput::new(s.perm_deny_note(&req))
        .label("Optional note if denying").placeholder("Optional note if denying (Enter to deny)…").width(None)
        .on_edit(move |s: &mut UiState| s.perm_deny_notes.entry(rq_e.clone()).or_insert_with(|| rune::TextEdit::new("")))
        .on_submit(move |s: &mut UiState, _: &mut Tx| s.answer_permission_deny(sl_n.clone(), th_n.clone(), rq_s.clone()))
        .build(k).w_full().key(format!("perm:{req}:deny-note"));
    let mut c = col().w_full().child(buttons.child(deny_btn)).child(row().w_full().px(r.card_px).pb(r.card_py).child(note_input))
        .children(error.map(|e| row().w_full().px(r.card_px).pb(r.card_py).child(e)));
    if let Some(g) = grant {
        c = c.child(row().w_full().px(r.card_px).pb(r.card_py).child(trunc::middle(text(format!("Always allow here: {}", g.label)).key(format!("perm:{req}:grant")).font(k.ty.text_xsmall).color(k.c.text_faint), format!("Always allow here: {}", g.label)).grow(1.0).shrink()));
    }
    c
}

#[expect(clippy::too_many_arguments, reason = "permission card receives density rhythm and request context")]
pub fn permission(s: &UiState, k: &Kit, r: theme::Rhythm, slug: &str, tid: &str, key: String, it: &PermissionAsk, error: Option<El>) -> El {
    let req = it.id.clone();
    let heading = loom_core::activity::permission_heading(&it.tool, &it.detail);
    if it.status != ReqStatus::Open {
        return settled_permission(s, k, slug, tid, key, it, heading);
    }
    let sub = match it.review.as_ref().map(|m| m.layer) {
        Some(2) => "Waiting on you · Escalated by reviewer",
        Some(1) => "Waiting on you · Escalated by rule",
        _ => "Waiting on you",
    };
    let caution = (!it.text.trim().is_empty()).then(|| text(it.text.clone()).key(format!("perm:{req}:caution")).font(k.ty.text_xsmall_medium).color(k.c.warning.icon).wrap());
    let head_row = row()
        .w_full()
        .gap(10.0)
        .items_start()
        .child(theme::state_tile(k, &theme::LOCK, k.c.warning.icon).key(format!("perm:{req}:tile")))
        .child(col().grow(1.0).shrink().min_w(0.0).gap(2.0).child(text(heading.clone()).font(k.ty.ui_medium).color(k.c.text_base).wrap()).child(text(sub).font(k.ty.text_xsmall).color(k.c.warning.icon)));
    let body = col().w_full().px(r.card_px).pt(r.card_py).pb(8.0).gap(6.0).child(head_row)
        .child(trunc::end_lines(text(it.detail.clone()).key(format!("perm:{req}:detail")).font(k.ty.mono).color(k.c.text_muted).wrap_anywhere(), it.detail.clone(), 8))
        .children(caution)
        .children(scope_note(k, it, true));
    let card = theme::conv_card(k, r).key(key).role("group").label(heading).child(body);
    if let Some(said) = s.answering(&req) {
        return card.child(pending_answer(k, format!("perm:{req}:pending"), said));
    }
    card.child(permission_controls(s, k, slug, tid, it, error))
}

/// Why a call outside the worktree asks, in one sentence: Waiting Amber while the card waits on
/// the user, Muted once it is answered (a caution, not a failure: never the Failed ink).
fn scope_note(k: &Kit, it: &PermissionAsk, live: bool) -> Option<El> {
    let reach = it.scope.as_ref().filter(|r| !r.is_inside())?;
    let req = &it.id;
    let ink = if live { k.c.warning.icon } else { k.c.text_muted };
    let mut note = col().key(format!("perm:{req}:scope")).w_full().gap(2.0).pt(4.0).child(text(reach.reason().to_owned()).font(k.ty.text_xsmall_medium).color(ink).wrap());
    if reach.is_always_ask() && live {
        note = note.child(text("Loom asks every time for this. It can't be saved as a rule.").key(format!("perm:{req}:always-ask")).font(k.ty.text_xsmall).color(k.c.text_muted).wrap());
    }
    Some(note)
}

/// An answered permission card: one receipt line, the answer in words with its mark, then the
/// request cut in the middle (the whole of it on hover). A press opens the full record under it,
/// and a second press folds it again.
fn perm_review_banner(s: &UiState, k: &Kit, v: &ProjectView, tid: &str) -> Option<El> {
    let (started, label) = v.activity.iter().find(|a| a.tid == tid).and_then(|a| a.perm_review.as_ref())?;
    if s.now() - *started < 1 { return None; }
    let words = format!("{label}…");
    let bayer = if crate::scope::centre_has_live_strand(s) || s.reduced_motion.get() {
        crate::dither::field(crate::dither::Field::at(crate::dither::Mode::Thinking).still_frame(), k.c.text_faint, k.c.text_accent).key("perm-review-bayer").a11y_hidden()
    } else {
        crate::dither::live(s, k.c.text_faint, k.c.text_accent).a11y_hidden()
    };
    Some(row().key("perm-review-inflight").w_full().px(10.0).py(6.0).gap(8.0).center_y().radius(k.radius.sm).fill(k.c.layer_01).border(1.0, k.c.border_weak).role("status").label(words.clone()).child(bayer).child(trunc::end(text(words.clone()).font(k.ty.text_xsmall).color(k.c.text_muted), words).grow(1.0).shrink().min_w(0.0)).child(text("timeout 4s → Ask").font(k.ty.text_xsmall).color(k.c.text_faint).nowrap()))
}

fn settled_permission(s: &UiState, k: &Kit, slug: &str, tid: &str, key: String, it: &PermissionAsk, heading: String) -> El {
    let req = it.id.clone();
    let layer = it.review.as_ref().map(|m| m.layer);
    let (done, allowed) = match it.status {
        ReqStatus::Allowed => ("Allowed once".to_owned(), Some(true)),
        ReqStatus::AllowedSession => ("Allowed for this thread".to_owned(), Some(true)),
        ReqStatus::AllowedProject => ("Always allowed in this project".to_owned(), Some(true)),
        ReqStatus::AllowedOutside => ("Allowed by a project grant".to_owned(), Some(true)),
        ReqStatus::AllowedRule => ("Allowed by rule".to_owned(), Some(true)),
        ReqStatus::AllowedAi => ("AI allowed".to_owned(), Some(true)),
        ReqStatus::BlockedPolicy => (if layer == Some(0) { "Blocked (Layer 0)" } else { "Blocked by policy" }.to_owned(), Some(false)),
        ReqStatus::Denied if !it.text.trim().is_empty() => (format!("Denied: {}", it.text.split_whitespace().collect::<Vec<_>>().join(" ")), Some(false)),
        ReqStatus::Denied => ("Denied".to_owned(), Some(false)),
        ReqStatus::Open | ReqStatus::Answered | ReqStatus::Skipped | ReqStatus::Expired => ("No longer open".to_owned(), None),
    };
    let open_key = format!("{tid}:{req}");
    let open = s.perms_open.contains(&open_key);
    let what = it.detail.split_whitespace().collect::<Vec<_>>().join(" ");
    let mark = match allowed { Some(true) => Some(&rune_kit::glyphs::CHECK), Some(false) => Some(&rune_kit::glyphs::CLOSE), None => None };
    let mark_ink = if it.status == ReqStatus::BlockedPolicy { k.c.danger.icon } else { k.c.icon_muted };
    let tag = it.review.as_ref().and_then(|m| if m.layer == 0 { Some("Layer 0".to_owned()) } else if m.duration_ms > 0 { Some(format!("{} ms", m.duration_ms)) } else { None });
    let label = if what.is_empty() { format!("{heading} {done}") } else { format!("{done} · {what}") };
    let line = row().key(format!("perm:{req}:receipt")).w_full().h(24.0).px(6.0).gap(6.0).center_y().radius(k.radius.sm).role("button").label(label).expanded(open).focusable(true).help(if open { "Hide the request" } else { "Show the request" }).on_press(move |s: &mut UiState| { if !s.perms_open.remove(&open_key) { s.perms_open.insert(open_key.clone()); } })
        .children(mark.map(|m| rune::icon(m, 14.0).color(mark_ink).a11y_hidden()))
        .child(text(done.clone()).key(format!("perm:{req}:done")).font(k.ty.text_xsmall).color(k.c.text_faint).nowrap())
        .children((!what.is_empty()).then(|| text("·").font(k.ty.text_xsmall).color(k.c.text_faint).a11y_hidden()))
        .child(row().grow(1.0).shrink().min_w(0.0).children((!what.is_empty()).then(|| trunc::middle(text(what.clone()).key(format!("perm:{req}:what")).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_faint), it.detail.clone()).shrink().min_w(0.0))))
        .children(tag.map(|t| text(t).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_faint).nowrap()))
        .child(rune::icon(if open { &theme::CHEVRON_DOWN } else { &theme::CHEVRON }, 12.0).color(k.c.icon_muted).a11y_hidden())
        .clip_rounded(k.radius.sm);
    let mut c = col().key(key).w_full().gap(4.0).child(k.interactive(line));
    if open {
        let meta_line = it.review.as_ref().map(|m| match m.layer {
            0 => "Layer 0 non-negotiable floor — cannot be relaxed by rules or AI.".to_owned(),
            1 => "Layer 1 deterministic policy rule.".to_owned(),
            _ => match (m.model.is_empty(), m.cost_usd) {
                (false, Some(usd)) => format!("{} · {} ms · ${usd:.4}", loom_engine::model_display("pi", &m.model), m.duration_ms),
                (false, None) => format!("{} · {} ms", loom_engine::model_display("pi", &m.model), m.duration_ms),
                _ => format!("AI reviewer · {} ms", m.duration_ms),
            },
        });
        let overrides = settled_perm_overrides(s, k, slug, it, layer, &req, &what);
        let body = col().key(format!("perm:{req}:record")).w_full().px(14.0).pt(10.0).pb(10.0).gap(6.0)
            .child(text(heading).font(k.ty.ui_medium).color(k.c.text_base).wrap())
            .child(trunc::end_lines(text(it.detail.clone()).key(format!("perm:{req}:detail")).font(k.ty.mono).color(k.c.text_muted).wrap_anywhere(), it.detail.clone(), 8))
            .children((!it.text.trim().is_empty()).then(|| text(it.text.clone()).key(format!("perm:{req}:rationale")).font(k.ty.text_xsmall).color(k.c.text_muted).wrap()))
            .children(meta_line.map(|m| text(m).font(k.ty.text_xsmall).color(k.c.text_faint).wrap()))
            .children(scope_note(k, it, false))
            .children(overrides);
        c = c.child(theme::motion::appear(theme::card(k).child(body), theme::motion::CARD));
    }
    c
}

fn settled_perm_overrides(s: &UiState, k: &Kit, slug: &str, it: &PermissionAsk, layer: Option<u8>, req: &str, what: &str) -> Option<El> {
    if layer == Some(0) || !matches!(it.status, ReqStatus::AllowedAi | ReqStatus::AllowedRule | ReqStatus::AllowedProject | ReqStatus::AllowedSession | ReqStatus::BlockedPolicy) { return None; }
    let pats = loom_core::perm_review::narrow_patterns(&it.tool, &it.detail);
    let active = s.project().and_then(|p| p.permission_policy.rule_action_for(&it.tool, &it.detail));
    let mk = |lbl: &str, act: loom_core::perm_review::RuleAction, suf: &str, saved: bool| {
        let (sl, rules): (_, Vec<_>) = (slug.to_owned(), pats.iter().map(|pat| loom_core::perm_review::PermissionRule::new(act, &it.tool, pat)).collect());
        Button::new(if saved { format!("Saved: {lbl}") } else { lbl.to_owned() }).variant(theme::SECONDARY_BUTTON).control_size(ControlSize::Small).disabled(saved).on_press(move |s: &mut UiState| { for r in &rules { s.send(Command::UpdateProject { slug: sl.clone(), edit: loom_core::hub::ProjectEdit::AddPermissionRule(r.clone()) }); } }).build(k).press_scale(theme::motion::PRESS_SCALE).label(format!("{lbl}: {what}")).key(format!("perm:{req}:{suf}"))
    };
    let mut r = row().w_full().gap(8.0).pt(2.0).child(mk("Ask next time", loom_core::perm_review::RuleAction::Ask, "tighten-ask", active == Some(loom_core::perm_review::RuleAction::Ask)));
    if it.status != ReqStatus::BlockedPolicy { r = r.child(mk("Block", loom_core::perm_review::RuleAction::Block, "tighten-block", active == Some(loom_core::perm_review::RuleAction::Block))); }
    Some(r)
}

/// A card's answer, sent and not yet recorded: one Faint line in place of its buttons, so the
/// press answers on its own frame and cannot be repeated.
fn pending_answer(k: &Kit, key: String, said: &str) -> El {
    pending_answer_line(k, key, said).px(14.0).pb(12.0)
}

/// [`pending_answer`] without its own padding (inside a card body that has some).
pub fn pending_answer_line(k: &Kit, key: String, said: &str) -> El {
    let words = format!("Sending your answer: {said}");
    row().key(key).w_full().gap(8.0).center_y().role("status").label(words.clone()).child(trunc::end(theme::faint(k, words.clone()), words).grow(1.0).shrink())
}

/// What the thread's decision card `n` and the queue's card for it share while a press waits for
/// the hub (`UiState::answer_card`), scoped by project `slug` so identically numbered threads in
/// different projects never collide in Right Rail `All` mode.
pub fn decision_key(slug: &str, tid: &str, n: u64) -> String {
    format!("decision:{slug}:{tid}:{n}")
}

/// How strongly a message drawn at once, before the hub has it, shows (a step quieter than sent).
pub const PENDING_OPACITY: f32 = 0.6;

/// A worker's question (`AskUserQuestion`), asked mid-turn. The turn waits on it. One question
/// with one answer is answered by a single press of an option; several questions or a
/// multi-select one collect picks and send them with Answer. Typing in the thread composer
/// answers it in the user's own words; Skip tells the worker to use its judgment.
///
/// While open it is drawn like a permission card (raised, with the warning rule) because it is
/// the same kind of thing: the thread is stopped until the user answers.
struct QuestionRef<'a> {
    slug: &'a str,
    tid: &'a str,
    req: &'a str,
}

fn question_options_row(k: &Kit, qr: QuestionRef<'_>, qi: usize, q: &loom_core::questions::Question, picks: &[(usize, String)], one_press: bool) -> El {
    let QuestionRef { slug, tid, req } = qr;
    let mut opts = row().w_full().gap(6.0).flex_wrap();
    for (oi, o) in q.options.iter().enumerate() {
        let picked = picks.iter().any(|(i, l)| *i == qi && *l == o.label);
        let (sl, th, rq, label, qtext, multi) = (slug.to_owned(), tid.to_owned(), req.to_owned(), o.label.clone(), q.question.clone(), q.multi);
        let mut b = Button::new(&o.label).variant(ButtonVariant::Outline).control_size(ControlSize::Regular);
        if !one_press { b = b.pressed(picked); }
        if picked { b = b.icon(&theme::CHECK); }
        let b = b.on_press(move |s: &mut UiState| {
            if one_press {
                s.question_picks.remove(&rq);
                s.answer_card(&rq, label.clone(), Command::AnswerQuestion { slug: sl.clone(), tid: th.clone(), req: rq.clone(), answers: Some(vec![(qtext.clone(), label.clone())]) });
                return;
            }
            let p = s.question_picks.entry(rq.clone()).or_default();
            if let Some(at) = p.iter().position(|(i, l)| *i == qi && *l == label) {
                p.remove(at);
            } else {
                if !multi { p.retain(|(i, _)| *i != qi); }
                p.push((qi, label.clone()));
            }
        });
        let mut el = b.build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("q:{req}:{qi}:{oi}"));
        if picked { el = el.fill(theme::selected_fill(k)).border(1.0, k.c.text_accent); }
        if !o.description.is_empty() { el = el.help(o.description.clone()); }
        opts = opts.child(el);
    }
    opts
}

fn question_live_actions(k: &Kit, slug: &str, tid: &str, req: &str, qs: &[loom_core::questions::Question], picks: &[(usize, String)], one_press: bool) -> El {
    let mut actions = row().w_full().px(theme::CARD_PAD).pb(10.0).gap(6.0).flex_wrap().center_y();
    if !one_press {
        let ready = qs.iter().enumerate().all(|(qi, _)| picks.iter().any(|(i, _)| *i == qi));
        let (sl, th, rq, qs2) = (slug.to_owned(), tid.to_owned(), req.to_owned(), qs.to_vec());
        let answer = Button::new("Answer").variant(ButtonVariant::Contrast).control_size(ControlSize::Regular).disabled(!ready).on_press(move |s: &mut UiState| {
            let picks = s.question_picks.remove(&rq).unwrap_or_default();
            let answers: Vec<(String, String)> = qs2.iter().enumerate().map(|(qi, q)| {
                let labels: Vec<String> = picks.iter().filter(|(i, _)| *i == qi).map(|(_, l)| l.clone()).collect();
                (q.question.clone(), labels.join(", "))
            }).collect();
            let said = answers.iter().map(|(_, a)| a.as_str()).collect::<Vec<_>>().join("; ");
            s.answer_card(&rq, said, Command::AnswerQuestion { slug: sl.clone(), tid: th.clone(), req: rq.clone(), answers: Some(answers) });
        });
        actions = actions.child(answer.build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("q:{req}:answer")));
    }
    let (sl, th, rq) = (slug.to_owned(), tid.to_owned(), req.to_owned());
    let skip = Button::new("Skip").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| {
        s.question_picks.remove(&rq);
        s.answer_card(&rq, "Skip", Command::AnswerQuestion { slug: sl.clone(), tid: th.clone(), req: rq.clone(), answers: None });
    });
    actions.child(skip.build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("q:{req}:skip")).help("The thread carries on with its best judgment and says what it assumed"))
        .child(theme::faint(k, "or type your own answer below"))
}

pub fn question(s: &UiState, k: &Kit, r: theme::Rhythm, slug: &str, tid: &str, key: String, it: &PermissionAsk) -> El {
    let req = it.id.clone();
    let qs = serde_json::from_str::<serde_json::Value>(&it.detail).map(|v| loom_core::questions::parse(&v)).unwrap_or_default();
    let live = it.status == ReqStatus::Open;
    let pending = if live { s.answering(&req).map(str::to_owned) } else { None };
    let picks = s.question_picks.get(&req).cloned().unwrap_or_default();
    let one_press = qs.len() == 1 && !qs[0].multi;
    let mut body = col().w_full().px(14.0).pt(12.0).pb(8.0).gap(10.0);
    if live {
        body = body.child(
            row().w_full().gap(10.0).center_y()
                .child(theme::state_tile(k, &theme::ASK, k.c.warning.icon).key(format!("q:{req}:tile")))
                .child(col().gap(1.0).child(text("Question").font(k.ty.ui_medium).color(k.c.text_base)).child(text("Waiting on you").font(k.ty.text_xsmall).color(k.c.warning.icon))),
        );
    }
    for (qi, q) in qs.iter().enumerate() {
        let mut head = row().w_full().gap(8.0).center_y();
        if !q.header.is_empty() { head = head.child(theme::pill(k, &q.header, k.c.text_muted)); }
        head = head.child(text(q.question.clone()).key(format!("q:{req}:{qi}:text")).font(k.ty.ui_medium).color(k.c.text_base).wrap_anywhere().grow(1.0).shrink().min_w(0.0));
        let mut block = col().w_full().gap(6.0).child(head);
        if live && pending.is_none() {
            block = block.child(question_options_row(k, QuestionRef { slug, tid, req: &req }, qi, q, &picks, one_press));
        }
        body = body.child(block);
    }
    if qs.is_empty() { body = body.child(text("The worker asked a question with no text.").font(k.ty.ui_medium).color(k.c.text_base)); }
    let label = qs.first().map(|q| q.question.clone()).unwrap_or_else(|| "A question from the thread".into());
    let mut card = if live { theme::conv_card(k, r).key(key).role("group").label(label).child(body) } else { theme::card(k).radius(r.card_radius).key(key).child(body) };
    if let Some(said) = &pending {
        card = card.child(pending_answer(k, format!("q:{req}:pending"), said));
    } else if live {
        card = card.child(question_live_actions(k, slug, tid, &req, &qs, &picks, one_press));
    } else {
        let done = match it.status {
            ReqStatus::Answered if !it.text.is_empty() => format!("You answered: {}", it.text.replace('\n', "; ")),
            ReqStatus::Answered => "Answered".to_owned(),
            ReqStatus::Skipped => "Skipped: the thread used its judgment".to_owned(),
            ReqStatus::Open | ReqStatus::Allowed | ReqStatus::AllowedSession | ReqStatus::AllowedProject | ReqStatus::AllowedOutside | ReqStatus::AllowedRule | ReqStatus::AllowedAi | ReqStatus::BlockedPolicy | ReqStatus::Denied | ReqStatus::Expired => "No longer open".to_owned(),
        };
        card = card.child(row().w_full().px(theme::CARD_PAD).pb(10.0).child(theme::faint(k, done).key(format!("q:{req}:done")).wrap()));
    }
    card
}

/// What an imported thread says under its header: where it works and what Loom does there; for
/// a read-only import, why, and "Continue as new thread".
fn imported_note(s: &UiState, k: &Kit, t: &ThreadMeta) -> Option<El> {
    let slug = s.current.clone().unwrap_or_default();
    // A thread that ran on claude, which Loom no longer runs, is read-only like a read-only import,
    // whether or not it was also imported.
    let ran_on_claude = || {
        col()
            .key("thread-legacy")
            .w_full()
            .pb(8.0)
            .gap(6.0)
            .child(theme::banner(k, k.c.warning.icon, format!("This thread ran on the {} CLI, which Loom no longer runs. It cannot receive messages here. Its transcript, diff, and checkpoints stay.", t.provider), None).key("thread-readonly"))
            .child(continue_row(s, k, &slug, t, "pi"))
    };
    let is_legacy = t.retired_engine();
    let Some(i) = t.imported.as_ref() else {
        return is_legacy.then(ran_on_claude);
    };
    if is_legacy && !i.read_only {
        return Some(ran_on_claude());
    }
    let project_dir = t.repo().and_then(|r| s.project().and_then(|p| p.repo(r))).map(|r| r.path.clone()).unwrap_or_default();
    let differs = !project_dir.is_empty() && project_dir != t.cwd;
    let short = i.session_id.chars().take(8).collect::<String>();
    let mut c = col().key("thread-imported").w_full().pb(8.0).gap(6.0);
    if i.read_only {
        c = c.child(theme::banner(k, k.c.warning.icon, format!("Read-only import of the {} CLI session {short}: {}. It cannot be sent messages here.", i.provider, i.note), None).key("thread-readonly"));
        c = c.child(continue_row(s, k, &slug, t, &i.provider));
    } else {
        let mut words = format!("Imported from the {} CLI session {short}, resumed in place: your messages continue that same session.", i.provider);
        let roots = s.project().map(trunc::project_roots).unwrap_or_default();
        words.push_str(&format!(" It works in {}", trunc::display_path(&t.cwd, &roots, &trunc::home(s.harness.fixture))));
        words.push_str(if differs { ", which differs from the project folder." } else { ", the project folder." });
        c = c.child(text(words).key("thread-imported-where").font(k.ty.text_xsmall).color(k.c.text_muted).wrap());
    }
    // What Loom will and will not do in a folder it did not create.
    let mut rules = "Loom checkpoints this thread's chat only: no file snapshots and no file revert, and it never creates, removes or cleans anything in this folder.".to_owned();
    if !i.read_only {
        match (&t.branch(), &t.base()) {
            (Some(b), Some(base)) => rules.push_str(&format!(" Its branch {b} is reviewable against {base} from where the two meet.")),
            _ => rules.push_str(" Its changes are not reviewable in Loom: the folder has no branch of its own to compare."),
        }
    }
    c = c.child(theme::faint(k, rules).key("thread-imported-rules").wrap());
    Some(c)
}

/// "Continue as new thread" and what it does, under a read-only thread's banner. `provider` runs
/// the new thread.
fn continue_row(s: &UiState, k: &Kit, slug: &str, t: &ThreadMeta, provider: &str) -> El {
    let (slug, tid) = (slug.to_owned(), t.id.clone());
    let button = Button::new("Continue as new thread")
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Small)
        .disabled(s.handoff_preparing(&t.id))
        .help(format!("A fresh {provider} thread whose first message carries a handoff packet: a summary of this transcript and its last turns"))
        .on_press(move |s: &mut UiState| s.send(Command::ContinueImport { slug: slug.clone(), tid: tid.clone() }))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("thread-continue-import");
    row().w_full().gap(10.0).center_y().child(button).child(theme::faint(k, format!("A fresh {provider} thread, briefed with a handoff packet built from this transcript.")).wrap().grow(1.0).shrink())
}

/// A read-only import has no live composer: the input is shown disabled, and the card itself
/// says why and what to do instead (there is no hint line under it). Nothing can ever be sent
/// from it, so it has no send control at all.
fn read_only_composer(s: &UiState, k: &Kit, t: &ThreadMeta) -> Option<El> {
    // A thread that ran on claude is read-only too (Loom runs only pi); its note says why.
    if !t.read_only() {
        return None;
    }
    let (label, placeholder, hint) = ("Message to thread (read-only)", "Read-only: nothing can be sent here", "This thread cannot be resumed here. Continue as new thread keeps the work going in a fresh thread.");
    Some(
        col()
            .key("thread-composer")
            .w_full()
            .fill(k.c.layer_01)
            .border(1.0, k.c.border_weak)
            .radius(k.radius.lg)
            .on_layout(|s: &mut UiState, r: [f32; 4]| s.thread_composer_w = r[2])
            .child(
                crate::listbox::plain_composer_area(k, &s.thread_draft, label, placeholder, true, 1, 2, Vec::new(), None, |f| f)
                    .key("thread-composer-input"),
            )
            .child(row().w_full().px(theme::CARD_PAD).pb(10.0).child(theme::faint(k, hint).key("thread-composer-readonly").wrap().grow(1.0).shrink().min_w(0.0))),
    )
}
