//! V2 Anchored Loom Constellation Sheet:
//! - 3-column Constellation canvas (scrollable Project Signals left, live measured scroll-synced
//!   Bezier filaments converging at Loom's `u = 0.56` Strand nexus center, quiet 2-line Future
//!   Strands right) + fixed bottom Quiet Inspector & Action Dock (0 px filament jump on strand switch).
//! - Clean `<520 pt` narrow viewport fallback to a single-column linear lineage stack.
//! - Single-owner `ConstellationPhase` (`ColdStart | Synthesizing | Ready | Error`), zero boolean soup.

use crate::scope::LANDING_NEXUS_U;
use crate::state::{
    CONSTELLATION_SHEET, CONSTELLATION_TRIGGER, ConstellationArrivalKind, ConstellationHover,
    ConstellationPhase, ConstellationState, InFlightOp, ProjectView, UiState, WeavePick,
};
use crate::theme;
use crate::trunc;
use loom_core::ideas::{IdeaLens, ProactiveIdea, ProjectSignal, SignalKind, StarterSpark};
use loom_core::model::{ProjectStatus, ThreadKind, ThreadMeta};
use loom_core::routing::{AdvisoryTone, IdeaRoutingHint, RoutingInspectorView, advisory_hint_for_idea};
use loom_core::words::{number, plural};
use rune::{
    Color, Cx, El, Key, KeyEvent, LineCap, ScrollSpec, Shape, StrokeStyle, Transition, Tx, col, el,
    row, text,
};
use rune_kit::{Button, ButtonSkin, ButtonVariant, ControlSize, Kit, ScrollBar, ScrollBarStyle, TextInput};
use std::collections::{HashMap, HashSet};

/// Width below which the 3-column Bezier canvas collapses cleanly into a linear lineage stack.
pub const NARROW_BREAKPOINT: f32 = 520.0;
const SHEET_MAX_W: f32 = 860.0;
const SHEET_MAX_H: f32 = 584.0;
const BEZIER_STEPS: usize = 24;

#[derive(Clone, Copy)]
enum CanvasMode<'a> {
    Synthesizing,
    Error(&'a str),
    Ready { focus_id: &'a str, weave_pick: &'a WeavePick, weaving_now: bool },
}

#[derive(Clone, Copy)]
struct LayoutCfg {
    sheet_w: f32,
    narrow: bool,
}

#[derive(Clone, Copy)]
struct DockFlags {
    prompt_expanded: bool,
    paused: bool,
    thread_kind: ThreadKind,
}

/// Resolve `@t-NNNN` and bare `t-NNNN` thread IDs to titles, then strip raw Markdown (F13).
fn clean_prose(threads: &[ThreadMeta], raw: &str) -> String {
    let resolved = loom_core::search::resolve_thread_titles(raw, |id| threads.iter().find(|t| t.id == id).map(|t| t.title.as_str()));
    loom_core::files::strip_markdown_plain(&resolved)
}

/// Human-readable provenance label for a signal card: never leaks raw `t-NNNN` thread IDs (F13).
fn display_signal_ref(threads: &[ThreadMeta], sig: &ProjectSignal) -> String {
    let raw = sig.ref_label.trim();
    if let Some(t) = threads.iter().find(|t| t.id == raw) {
        return if sig.kind == SignalKind::RecentArc { t.repo().map_or_else(|| "Landed".to_owned(), |r| format!("{r} · landed")) } else { t.title.trim().to_owned() };
    }
    if raw.starts_with("t-") && raw.len() >= 5 && raw[2..].bytes().all(|b| b.is_ascii_digit()) {
        return if sig.kind == SignalKind::RecentArc { "Landed".to_owned() } else { "Thread".to_owned() };
    }
    raw.to_owned()
}

/// Render the V2 Anchored Constellation modal sheet onto `layer` when open.
pub fn sheet(s: &UiState, cx: &Cx<UiState>, k: &Kit, layer: &mut Vec<El>) {
    if !s.constellation_open() { return; }
    let (Some(v), Some(p)) = (s.view(), s.project()) else { return };
    let paused = p.status != ProjectStatus::Active;
    let win_w = cx.layout_with("split", |r| r[2].round()).unwrap_or(crate::SIZE.0);
    let win_h = cx.layout_with("split", |r| r[3].round()).unwrap_or(crate::SIZE.1);
    let sheet_w = (win_w - 32.0).clamp(320.0, SHEET_MAX_W);
    let narrow = sheet_w < NARROW_BREAKPOINT;
    let sheet_h = (win_h - 32.0).clamp(360.0, if narrow { 720.0 } else { SHEET_MAX_H });
    let cfg = LayoutCfg { sheet_w, narrow };
    let thread_kind = if p.repos.is_empty() { ThreadKind::Research } else { ThreadKind::Code };
    let body = sheet_body(cx, k, &v.constellation, &v.threads, &v.routing, cfg, paused, thread_kind);

    let panel_bg = if k.dark { k.c.layer_02 } else { k.c.bg_base };
    let panel = col()
        .key(CONSTELLATION_SHEET)
        .w(sheet_w)
        .h(sheet_h)
        .shrink()
        .min_h(0.0)
        .radius(theme::PANE_RADIUS)
        .fill(panel_bg)
        .border(1.0, k.c.border_strong)
        .clip_rounded(theme::PANE_RADIUS)
        .role("dialog")
        .label("Idea Constellation")
        .focus_return(CONSTELLATION_TRIGGER)
        .on_escape(|s: &mut UiState, tx: &mut Tx| { tx.instant(); if s.constellation_escape() { tx.focus(CONSTELLATION_TRIGGER, false); } })
        .modal_tx(true, |s: &mut UiState, tx: &mut Tx| { s.close_constellation(); tx.focus(CONSTELLATION_TRIGGER, false); })
        .modal_scope("app-surface")
        .child(sheet_head(k, &v.constellation, paused))
        .child(rune::hairline(k.c.border_weak))
        .child(body);

    let dur_in = theme::motion::CARD;
    let dur_out = theme::motion::CARD * theme::motion::EXIT_RATIO;
    let tr = if cx.is_reduced_motion() { Transition::opacity() } else { Transition::scale(0.96).combined(Transition::opacity()) };
    let panel = k.elevate(panel, &k.elevation.overlay).transition(tr).transition_motion(theme::motion::ease_out(dur_in), theme::motion::ease_out(dur_out));
    // Mount on Loom's standard Overlay modal scrim (scrim-dark 45% / scrim-light 28%) immediately at full opacity (F22).
    let scrim = el().key("constellation-scrim").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).w_full().h_full().fill(k.c.scrim).a11y_hidden();
    layer.push(scrim);
    layer.push(col().key("constellation-layer").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).padding(16.0).center().child(panel));
}

#[expect(clippy::too_many_arguments, reason = "sheet body dispatches ConstellationPhase with threads, routing, and layout config")]
fn sheet_body(cx: &Cx<UiState>, k: &Kit, st: &ConstellationState, threads: &[ThreadMeta], routing: &RoutingInspectorView, cfg: LayoutCfg, paused: bool, thread_kind: ThreadKind) -> El {
    match &st.phase {
        Some(ConstellationPhase::ColdStart { starters }) => cold_start_body(k, starters, cfg.narrow),
        Some(ConstellationPhase::Synthesizing { signals, .. }) => col().w_full().grow(1.0).min_h(0.0).child(steer_bar(k, st, paused)).child(rune::hairline(k.c.border_weak)).child(constellation_canvas(cx, k, st, threads, signals, &[], CanvasMode::Synthesizing, cfg)),
        Some(ConstellationPhase::Error { signals, message, .. }) => col().w_full().grow(1.0).min_h(0.0).child(steer_bar(k, st, paused)).child(rune::hairline(k.c.border_weak)).child(constellation_canvas(cx, k, st, threads, signals, &[], CanvasMode::Error(message), cfg)),
        Some(ConstellationPhase::Ready { signals, focus_idea_id, weave_pick, prompt_expanded, in_flight, .. }) => {
            let shown = st.visible_ideas();
            let active = st.active_idea();
            let mode = CanvasMode::Ready { focus_id: focus_idea_id, weave_pick, weaving_now: matches!(in_flight, Some(InFlightOp::Weaving(_))) };
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(steer_bar(k, st, paused))
                .child(rune::hairline(k.c.border_weak))
                .child(constellation_canvas(cx, k, st, threads, signals, &shown, mode, cfg))
                .child(rune::hairline(k.c.border_weak))
                .child(inspector_dock(k, threads, signals, active, weave_pick, in_flight.as_ref(), routing, DockFlags { prompt_expanded: *prompt_expanded, paused, thread_kind }))
        }
        None => cold_start_body(k, &[], cfg.narrow),
    }
}

/// Handle Constellation keyboard shortcuts at 0 ms (`↑/↓`, `1-6`, `W`, `R`, `D`, `P`, `Enter`).
pub fn handle_key(s: &mut UiState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if tx.focus_within("constellation-steer-input") || ev.mods.cmd || ev.mods.ctrl || ev.mods.alt {
        return false;
    }
    #[expect(clippy::wildcard_enum_match_arm, reason = "external rune::Key has many non-navigation variants")]
    match &ev.key {
        Key::Down => { tx.instant(); s.constellation_step_focus(1); true }
        Key::Up => { tx.instant(); s.constellation_step_focus(-1); true }
        Key::Enter => { tx.instant(); s.constellation_start_focused(); true }
        Key::Text(t) => handle_letter_key(s, t, tx),
        _ => false,
    }
}

fn handle_letter_key(s: &mut UiState, t: &str, tx: &mut Tx) -> bool {
    match t {
        "j" => { tx.instant(); s.constellation_step_focus(1); true }
        "k" => { tx.instant(); s.constellation_step_focus(-1); true }
        "1" | "2" | "3" | "4" | "5" | "6" => { tx.instant(); s.constellation_toggle_signal_index((t.as_bytes()[0] - b'1') as usize); true }
        "w" | "W" => {
            let ready = s.view().is_some_and(|v| matches!(&v.constellation.phase, Some(ConstellationPhase::Ready { weave_pick: WeavePick::Two(_, _), in_flight: None, .. })));
            if ready { tx.instant(); s.constellation_weave(); }
            ready
        }
        "r" | "R" => { tx.instant(); s.constellation_remix(); true }
        "d" | "D" => { tx.instant(); s.constellation_discuss_focused(); tx.focus(crate::compose::Target::Coordinator.input(), false); true }
        "p" | "P" => { tx.instant(); s.constellation_park_focused(); true }
        _ => false,
    }
}

fn head_meta(k: &Kit, st: &ConstellationState) -> (&'static rune::Icon, Color, String) {
    let v_ink = theme::value_inks(k).path;
    match &st.phase {
        Some(ConstellationPhase::ColdStart { .. }) | None => (&theme::LIGHTBULB_LIT, k.c.text_accent, "New project · Pick a starter spark to seed your first direction".to_owned()),
        Some(ConstellationPhase::Synthesizing { signals, .. }) => (&theme::IMPROVE, v_ink, format!("{} loaded locally · Weaving future strands…", plural(signals.len(), "signal"))),
        Some(ConstellationPhase::Error { signals, .. }) => (&theme::WARN, k.c.danger.icon, format!("{} available · Synthesis paused", plural(signals.len(), "local signal"))),
        Some(ConstellationPhase::Ready { signals, in_flight, .. }) => {
            let sub = match in_flight {
                Some(InFlightOp::Weaving(_)) => "Weaving crossover strand at the Strand nexus…".to_owned(),
                Some(InFlightOp::Remixing(_)) => "Remixing a bolder angle…".to_owned(),
                Some(InFlightOp::Steering(q)) => format!("Steering Constellation toward \"{q}\"…"),
                Some(InFlightOp::Refreshing) => "Synthesizing a fresh set of strands…".to_owned(),
                None => format!("{} · Pick any 2 on the left to weave a crossover", plural(signals.len(), "project signal")),
            };
            (&theme::IMPROVE, v_ink, sub)
        }
    }
}

fn sheet_head(k: &Kit, st: &ConstellationState, paused: bool) -> El {
    let (tile_icon, tile_ink, subtitle) = head_meta(k, st);
    let show_refresh = st.phase.is_some();
    let refresh_btn = show_refresh.then(|| {
        Button::new("Fresh set")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .disabled(paused || st.is_pending())
            .help("Synthesize a fresh set of forward-looking strands")
            .on_press(|s: &mut UiState| s.constellation_refresh())
            .build(k)
            .press_scale(theme::motion::PRESS_SCALE)
            .key("constellation-refresh")
    });
    let close_btn = theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Close Idea Constellation")
        .row()
        .help("Close Idea Constellation (Esc)")
        .on_press(|s: &mut UiState, tx: &mut Tx| { s.close_constellation(); tx.focus(CONSTELLATION_TRIGGER, false); })
        .build()
        .key("constellation-close");
    let titles = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(1.0)
        .child(text("Idea Constellation").key("constellation-title").font(theme::serif_style(k, 19.0, 22.0, -0.3)).color(k.c.text_base).nowrap())
        .child(trunc::end(theme::faint(k, subtitle.clone()).key("constellation-subtitle"), subtitle).w_full());
    row()
        .key("constellation-header")
        .w_full()
        .px(15.0)
        .py(11.0)
        .gap(10.0)
        .center_y()
        .child(theme::state_tile(k, tile_icon, tile_ink))
        .child(titles)
        .children(refresh_btn)
        .child(close_btn)
}

fn steer_bar(k: &Kit, st: &ConstellationState, paused: bool) -> El {
    let mut chips = row().gap(5.0).center_y().flex_wrap().child(lens_chip(k, "All", None, st.lens_filter.is_none()));
    for lens in IdeaLens::ALL {
        chips = chips.child(lens_chip(k, lens.label(), Some(lens), st.lens_filter == Some(lens)));
    }
    let steer_input = TextInput::new(&st.steer_edit)
        .label("Focus topic")
        .placeholder("Steer ideas… e.g. faster releases, onboarding")
        .width(None)
        .on_edit(|s: &mut UiState| &mut s.views.entry(s.current.clone().unwrap_or_default()).or_default().constellation.steer_edit)
        .on_submit(|s: &mut UiState, _: &mut Tx| s.constellation_steer())
        .build(k)
        .key("constellation-steer-input")
        .grow(1.0)
        .shrink()
        .min_w(140.0);
    let steer_btn = Button::new("Steer")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .disabled(paused || st.is_pending())
        .help("Steer Constellation synthesis toward your focus")
        .on_press(|s: &mut UiState| s.constellation_steer())
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("constellation-steer-submit");
    row()
        .key("constellation-steer-bar")
        .w_full()
        .px(15.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .fill(theme::log_well(k).alpha(0.55))
        .child(chips)
        .child(row().grow(1.0).shrink().min_w(180.0).gap(6.0).center_y().child(steer_input).child(steer_btn))
}

fn lens_chip(k: &Kit, label: &'static str, lens: Option<IdeaLens>, active: bool) -> El {
    let key = match lens {
        None => "constellation-lens:all",
        Some(IdeaLens::NextLeap) => "constellation-lens:next_leap",
        Some(IdeaLens::FrictionKiller) => "constellation-lens:friction_killer",
        Some(IdeaLens::WildCard) => "constellation-lens:wild_card",
        Some(IdeaLens::Unfinished) => "constellation-lens:unfinished",
    };
    let (bg, border, ink) = if active { (theme::selected_fill(k), k.c.text_accent, k.c.text_accent) } else { (Color::TRANSPARENT, k.c.border_weak, k.c.text_muted) };
    k.interactive(
        row()
            .key(key)
            .h(24.0)
            .px(9.0)
            .center()
            .radius(12.0)
            .fill(bg)
            .border(1.0, border)
            .role("button")
            .label(format!("Filter lens: {label}"))
            .help(format!("Show {label} strands"))
            .focusable(true)
            .child(text(label).font(k.ty.text_xsmall_medium).color(ink).nowrap()),
    )
    .press_scale(theme::motion::PRESS_SCALE)
    .on_press(move |s: &mut UiState, tx: &mut Tx| { tx.instant(); s.constellation_set_lens(lens); })
}

fn cold_start_body(k: &Kit, starters: &[StarterSpark], narrow: bool) -> El {
    let mut cards = if narrow { col().w_full().gap(8.0) } else { row().w_full().max_w(680.0).gap(10.0) };
    for spark in starters {
        let sid = spark.id.clone();
        let card = k
            .interactive(
                col()
                    .key(format!("constellation-starter:{}", spark.id))
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .padding(11.0)
                    .gap(5.0)
                    .radius(k.radius.md)
                    .fill(k.c.layer_01)
                    .border(1.0, k.c.border_weak)
                    .role("button")
                    .label(format!("Starter spark: {}", spark.title))
                    .help("Pre-fill this starter spark in the Coordinator composer")
                    .focusable(true)
                    .child(row().child(theme::pill(k, spark.lens.label(), lens_color(k, spark.lens))))
                    .child(text(spark.title.clone()).font(k.ty.ui_medium).color(k.c.text_base).wrap().w_full())
                    .child(text(spark.hook.clone()).font(k.ty.text_xsmall).color(k.c.text_muted).wrap().w_full()),
            )
            .press_scale(theme::motion::PRESS_SCALE)
            .on_press(move |s: &mut UiState, tx: &mut Tx| { s.constellation_pick_starter(&sid); tx.focus(crate::compose::Target::Coordinator.input(), false); });
        cards = cards.child(card);
    }
    col()
        .key("constellation-cold-start")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(24.0)
        .gap(12.0)
        .center()
        .child(theme::state_tile(k, &theme::LIGHTBULB_LIT, k.c.text_accent))
        .child(text("No project history to weave yet").font(theme::serif_style(k, 20.0, 24.0, -0.3)).color(k.c.text_base))
        .child(text("As you land threads and save Project Memory, Loom weaves them into forward-looking strands here. Start with one spark to seed your project:").font(k.ty.caption()).color(k.c.text_muted).wrap().max_w(460.0))
        .child(cards)
}

#[expect(clippy::too_many_arguments, reason = "3-column canvas coordinates signals, strands, threads, and Bezier filaments")]
fn constellation_canvas(cx: &Cx<UiState>, k: &Kit, st: &ConstellationState, threads: &[ThreadMeta], signals: &[ProjectSignal], shown: &[&ProactiveIdea], mode: CanvasMode<'_>, cfg: LayoutCfg) -> El {
    let hover_sig = match &st.hover { ConstellationHover::Signal(id) => Some(id.as_str()), ConstellationHover::None | ConstellationHover::WeaveBtn => None };
    let empty_pick = WeavePick::Empty;
    let (active_idea, weave_pick) = match mode {
        CanvasMode::Ready { focus_id, weave_pick, .. } => (shown.iter().copied().find(|i| i.id == focus_id).or_else(|| shown.first().copied()), weave_pick),
        CanvasMode::Synthesizing | CanvasMode::Error(_) => (None, &empty_pick),
    };
    let linked: HashSet<&str> = match hover_sig {
        Some(h) => HashSet::from([h]),
        None => active_idea.map(|c| c.signal_ids.iter().map(String::as_str).collect()).unwrap_or_default(),
    };
    let sig_list = signals_list(k, threads, signals, weave_pick, &linked, hover_sig, mode, cfg.narrow);
    let strand_list = match mode {
        CanvasMode::Synthesizing => synthesizing_strands(k, signals.len()),
        CanvasMode::Error(err) => error_strand_card(k, signals.len(), err),
        CanvasMode::Ready { .. } => strands_list(k, threads, signals, shown, active_idea.map(|i| i.id.as_str()), hover_sig, cfg.narrow),
    };
    let sig_right = if signals.len() > 5 { format!("{} · {}/2 picked", number(signals.len()), weave_pick.len()) } else { format!("{}/2 picked", weave_pick.len()) };
    let sig_hdr = col_hdr(k, "Project signals", sig_right);
    let strand_right = match mode { CanvasMode::Synthesizing => "Weaving…".to_owned(), CanvasMode::Error(_) => "Paused".to_owned(), CanvasMode::Ready { .. } => plural(shown.len(), "strand") };
    let strand_hdr = col_hdr(k, "Future strands", strand_right);

    if cfg.narrow {
        let stack = col().w_full().px(14.0).py(10.0).gap(8.0).child(strand_hdr).child(strand_list).child(rune::hairline(k.c.border_weak)).child(sig_hdr).child(sig_list);
        return k.scroll_bar(col().key("constellation-narrow-stack").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).child(stack));
    }

    let (left_w, gutter_w) = if cfg.sheet_w >= 720.0 { (254.0, 104.0) } else { (214.0, 68.0) };
    let sig_bar = ScrollBarStyle::from_kit(k).thumb(k.c.border_muted).thumb_hover(k.c.border_strong).width(4.0).hover_width(6.0).always_visible();
    let sig_viewport = col().key("constellation-sig-scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).scroll_margin(theme::SCROLL_FADE).child(sig_list).scroll_bar_styled(sig_bar);
    let left_col = col().w(left_w).h_full().min_h(0.0).child(sig_hdr).child(sig_viewport);
    let right_col = col().grow(1.0).shrink().min_w(0.0).h_full().min_h(0.0).child(strand_hdr).child(k.scroll_bar(col().key("constellation-idea-scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).scroll_margin(theme::SCROLL_FADE).child(strand_list)));
    let filaments = filament_layer(cx, k, signals, shown, active_idea.map(|i| i.id.as_str()), &st.hover, mode);
    row().key("constellation-canvas").w_full().grow(1.0).min_h(0.0).px(15.0).pt(12.0).pb(10.0).child(left_col).child(el().w(gutter_w).h_full().a11y_hidden()).child(right_col).child(filaments)
}

fn col_hdr(k: &Kit, left: &'static str, right: String) -> El {
    row().w_full().pb(6.0).center_y().justify_between().child(text(left).font(k.ty.text_xsmall_medium).color(k.c.text_faint).nowrap()).child(theme::tech(k, right).nowrap())
}

#[expect(clippy::too_many_arguments, reason = "renders scrollable list of ProjectSignal cards with thread title resolution")]
fn signals_list(k: &Kit, threads: &[ThreadMeta], signals: &[ProjectSignal], weave_pick: &WeavePick, linked: &HashSet<&str>, hover_sig: Option<&str>, mode: CanvasMode<'_>, narrow: bool) -> El {
    if signals.is_empty() {
        return text("No local signals yet — add Memory notes or land threads to build lineage.").key("constellation-no-signals").font(k.ty.caption()).color(k.c.text_faint).wrap().w_full();
    }
    let mut list = col().w_full().gap(6.0).pt(4.0).pb(12.0).pr(if narrow { 0.0 } else { 10.0 }).role("list").label("Project signals");
    for (idx, sig) in signals.iter().enumerate() {
        list = list.child(signal_node(k, threads, idx, sig, weave_pick, linked, hover_sig, mode, narrow));
    }
    list
}

#[expect(clippy::too_many_arguments, reason = "renders one left-column ProjectSignal card")]
fn signal_node(k: &Kit, threads: &[ThreadMeta], idx: usize, sig: &ProjectSignal, weave_pick: &WeavePick, linked: &HashSet<&str>, hover_sig: Option<&str>, mode: CanvasMode<'_>, narrow: bool) -> El {
    let violet = theme::value_inks(k).path;
    let pick_pos = weave_pick.position(&sig.id);
    let is_picked = pick_pos.is_some();
    let is_linked = !matches!(mode, CanvasMode::Synthesizing) && linked.contains(sig.id.as_str());
    let (bg, border) = if is_picked {
        (violet.alpha(if k.dark { 0.16 } else { 0.11 }), violet)
    } else if is_linked {
        (theme::selected_fill(k), k.c.text_accent.alpha(0.70))
    } else {
        (k.c.layer_01, k.c.border_weak)
    };
    let pick_tag = match pick_pos {
        Some(pos) => Some(theme::tech(k, format!("{}/2", pos + 1)).color(violet).nowrap()),
        None if idx < 6 => Some(theme::tech(k, number(idx + 1)).color(k.c.text_faint.alpha(0.65)).nowrap()),
        None => None,
    };
    let ref_shown = display_signal_ref(threads, sig);
    let title_shown = clean_prose(threads, &sig.title);
    let evidence_shown = clean_prose(threads, &sig.evidence);
    let top = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(row().gap(4.0).center_y().child(el().size(6.0, 6.0).radius(3.0).fill(signal_kind_color(k, sig.kind)).a11y_hidden()).child(theme::tech(k, sig.kind.label()).color(k.c.text_faint).nowrap()))
        .child(trunc::middle(theme::tech(k, ref_shown.clone()).color(k.c.text_faint), ref_shown.clone()).grow(1.0).shrink().min_w(0.0))
        .children(pick_tag);
    let (sid_click, sid_hov) = (sig.id.clone(), sig.id.clone());
    let mut node = k
        .interactive(
            col()
                .key(format!("constellation-sig:{}", sig.id))
                .w_full()
                .pl(9.0)
                .pr(if narrow { 9.0 } else { 12.0 })
                .py(7.0)
                .gap(3.0)
                .radius(k.radius.md)
                .fill(bg)
                .border(1.0, border)
                .role("button")
                .label(format!("Signal {}: {} ({})", idx + 1, title_shown, sig.kind.label()))
                .help(format!("{} — {} (click to pick for Weave Crossover)", ref_shown, evidence_shown))
                .focusable(true)
                .child(top)
                .child(trunc::wrap(text(title_shown.clone()).font(k.ty.text_xsmall_medium).color(k.c.text_base).wrap_anywhere().w_full(), title_shown)),
        )
        .press_scale(theme::motion::PRESS_SCALE)
        .on_press(move |s: &mut UiState, tx: &mut Tx| { tx.instant(); s.constellation_toggle_signal(sid_click.clone()); })
        .on_hover_change(move |s: &mut UiState, inside: bool, tx: &mut Tx| {
            tx.instant();
            if let Some(v) = s.view_mut() {
                if inside { v.constellation.hover = ConstellationHover::Signal(sid_hov.clone()); }
                else if matches!(&v.constellation.hover, ConstellationHover::Signal(id) if id == &sid_hov) { v.constellation.hover = ConstellationHover::None; }
            }
        });
    if hover_sig.is_some_and(|h| h != sig.id) && !is_picked { node = node.dim(0.48); }
    node
}

fn synthesizing_strands(k: &Kit, sig_count: usize) -> El {
    let mut out = col().key("constellation-synthesizing").w_full().gap(8.0).py(4.0).child(
        row().w_full().gap(7.0).center_y().role("status").label("Weaving forward-looking strands").child(theme::dot(k.c.text_accent)).child(text(format!("Weaving {} into forward-looking strands…", plural(sig_count, "signal"))).font(k.ty.caption()).color(k.c.text_muted).wrap().grow(1.0).shrink().min_w(0.0)),
    );
    for i in 0..3 {
        let w1 = (190.0 - (i as f32) * 22.0).max(110.0);
        out = out.child(col().key(format!("constellation-skel:{i}")).w_full().padding(11.0).gap(7.0).radius(k.radius.lg).fill(k.c.layer_01).border(1.0, k.c.border_weak).child(el().w(78.0).h(14.0).radius(7.0).fill(k.c.layer_03).a11y_hidden()).child(el().w(w1).h(11.0).radius(5.0).fill(k.c.layer_03).a11y_hidden()).child(el().w_full().h(9.0).radius(4.0).fill(k.c.layer_02).a11y_hidden()));
    }
    out
}

fn error_strand_card(k: &Kit, sig_count: usize, err: &str) -> El {
    let retry = Button::new("Try again").variant(ButtonVariant::Contrast).control_size(ControlSize::Small).help("Retry Constellation synthesis").on_press(|s: &mut UiState| s.constellation_refresh()).build(k).press_scale(theme::motion::PRESS_SCALE).key("constellation-retry");
    col()
        .key("constellation-error")
        .w_full()
        .padding(14.0)
        .gap(10.0)
        .radius(k.radius.lg)
        .fill(k.c.layer_01)
        .border(1.0, k.c.danger.icon.alpha(0.35))
        .child(
            row().w_full().gap(10.0).items_start().child(theme::state_tile(k, &theme::WARN, k.c.danger.icon)).child(
                col().grow(1.0).shrink().min_w(0.0).gap(4.0).child(text("Could not reach model for synthesis").font(k.ty.ui_medium).color(k.c.text_base).wrap().w_full()).child(text(err.to_owned()).font(k.ty.caption()).color(k.c.danger.icon).wrap().w_full()).child(text(format!("Your {} and steering text are intact. Retry when ready.", plural(sig_count, "local project signal"))).font(k.ty.caption()).color(k.c.text_muted).wrap().w_full()),
            ),
        )
        .child(row().w_full().justify_end().child(retry))
}

fn strands_list(k: &Kit, threads: &[ThreadMeta], signals: &[ProjectSignal], ideas: &[&ProactiveIdea], active_id: Option<&str>, hover_sig: Option<&str>, narrow: bool) -> El {
    if ideas.is_empty() {
        return col().key("constellation-empty").w_full().padding(14.0).gap(8.0).radius(k.radius.lg).fill(k.c.layer_01).border(1.0, k.c.border_weak).child(text("No unstarted strands match this filter yet. Try steering a focus above or generating a fresh set.").font(k.ty.caption()).color(k.c.text_muted).wrap().w_full());
    }
    let sig_map: HashMap<&str, &ProjectSignal> = signals.iter().map(|s| (s.id.as_str(), s)).collect();
    let mut list = col().key("constellation-strands-list").w_full().gap(8.0).py(4.0).role("list").label("Future strands");
    for (idx, idea) in ideas.iter().enumerate() {
        list = list.child(strand_card(k, threads, idx, idea, &sig_map, active_id, hover_sig, narrow));
    }
    list
}

#[expect(clippy::too_many_arguments, reason = "renders one right-column ProactiveIdea card with resolved prose")]
fn strand_card(k: &Kit, threads: &[ThreadMeta], idx: usize, idea: &ProactiveIdea, sig_map: &HashMap<&str, &ProjectSignal>, active_id: Option<&str>, hover_sig: Option<&str>, narrow: bool) -> El {
    let violet = theme::value_inks(k).path;
    let is_active = active_id == Some(idea.id.as_str());
    let (bg, border) = if idea.is_woven && is_active {
        (violet.alpha(if k.dark { 0.16 } else { 0.11 }), violet)
    } else if is_active {
        (theme::selected_fill(k), k.c.text_accent)
    } else if idea.is_woven {
        (k.c.layer_01, violet.alpha(0.55))
    } else {
        (k.c.layer_01, k.c.border_weak)
    };
    let pill_label = if idea.is_woven { "Custom Weave" } else { idea.lens.label() };
    let pill_ink = if idea.is_woven { violet } else { lens_color(k, idea.lens) };
    let title_shown = clean_prose(threads, &idea.title);
    let raw_hook = if idea.hook.trim().is_empty() { &idea.why_now } else { &idea.hook };
    let hook_shown = clean_prose(threads, raw_hook);
    let mut inner = col()
        .key(format!("constellation-idea:{}", idea.id))
        .w_full()
        .pl(if narrow { 11.0 } else { 14.0 })
        .pr(11.0)
        .py(9.0)
        .gap(4.0)
        .radius(k.radius.lg)
        .fill(bg)
        .border(1.0, border)
        .role("button")
        .label(format!("Strand {}: {} ({})", idx + 1, title_shown, pill_label))
        .help("Inspect strand details and actions in the dock below")
        .focusable(true)
        .child(row().w_full().gap(6.0).center_y().justify_between().child(theme::pill(k, pill_label, pill_ink)).child(theme::tech(k, plural(idea.signal_ids.len(), "signal")).nowrap()))
        .child(trunc::wrap(text(title_shown.clone()).font(k.ty.ui_medium).color(k.c.text_base).wrap_anywhere().w_full(), title_shown))
        .child(trunc::end_lines(text(hook_shown.clone()).font(k.ty.caption()).color(k.c.text_muted).wrap_anywhere().w_full(), hook_shown, 2));
    if narrow && !idea.signal_ids.is_empty() {
        inner = inner.child(narrow_lineage_chips(k, threads, &idea.signal_ids, sig_map));
    }
    let focus_id = idea.id.clone();
    let mut card = k.interactive(inner).press_scale(theme::motion::PRESS_SCALE).on_press(move |s: &mut UiState, tx: &mut Tx| { tx.instant(); s.constellation_focus_idea(focus_id.clone()); });
    if hover_sig.is_some_and(|h| !idea.signal_ids.iter().any(|id| id == h)) { card = card.dim(0.48); }
    card
}

fn narrow_lineage_chips(k: &Kit, threads: &[ThreadMeta], signal_ids: &[String], sig_map: &HashMap<&str, &ProjectSignal>) -> El {
    let mut chips = row().w_full().pt(3.0).gap(4.0).flex_wrap();
    for sid in signal_ids {
        if let Some(sig) = sig_map.get(sid.as_str()) {
            let shown = display_signal_ref(threads, sig);
            chips = chips.child(row().h(18.0).px(6.0).center_y().radius(6.0).fill(k.c.hover).max_w(160.0).child(trunc::middle(theme::tech(k, shown.clone()), shown)));
        }
    }
    chips
}

#[expect(clippy::too_many_arguments, reason = "bottom dock coordinates signals, active strand, weave state, routing hint, and flags")]
fn inspector_dock(k: &Kit, threads: &[ThreadMeta], signals: &[ProjectSignal], active: Option<&ProactiveIdea>, weave_pick: &WeavePick, in_flight: Option<&InFlightOp>, routing: &RoutingInspectorView, flags: DockFlags) -> El {
    let weaving_now = matches!(in_flight, Some(InFlightOp::Weaving(_)));
    let can_weave = weave_pick.len() == 2 && !flags.paused && in_flight.is_none();
    let weave_status = weave_status_line(threads, signals, weave_pick, weaving_now);
    let mut weave_builder = Button::new(if weaving_now { "Weaving…" } else { "Weave Crossover" }).variant(if can_weave { ButtonVariant::Submit } else { ButtonVariant::Outline }).control_size(ControlSize::Small).disabled(!can_weave).help("Weave the 2 picked signals into one crossover strand (W)").on_press(|s: &mut UiState| s.constellation_weave());
    if !can_weave {
        weave_builder = weave_builder.skin(ButtonSkin::for_variant(k, ButtonVariant::Outline).fill(k.c.layer_01.alpha(if k.dark { 0.55 } else { 0.72 })).ring(Some((1.0, k.c.border_strong))).ink(k.c.text_muted).disabled_opacity(0.75));
    }
    let weave_btn = weave_builder.build(k).press_scale(theme::motion::PRESS_SCALE).key("constellation-weave")
        .on_hover_change(|s: &mut UiState, inside: bool, tx: &mut Tx| {
            tx.instant();
            if let Some(v) = s.view_mut() {
                if inside { v.constellation.hover = ConstellationHover::WeaveBtn; }
                else if v.constellation.hover == ConstellationHover::WeaveBtn { v.constellation.hover = ConstellationHover::None; }
            }
        });
    let mut dock = col().key("constellation-inspector").w_full().px(15.0).py(11.0).gap(8.0).fill(theme::log_well(k).alpha(0.75));
    let Some(cur) = active else {
        return dock.child(row().w_full().gap(8.0).center_y().child(trunc::end(theme::faint(k, weave_status.clone()), weave_status).grow(1.0).shrink().min_w(0.0)).child(weave_btn));
    };
    dock = dock.child(inspector_top_row(k, threads, cur, DockFlags { prompt_expanded: flags.prompt_expanded, paused: flags.paused || in_flight.is_some(), thread_kind: flags.thread_kind }));
    if let Some(hint) = advisory_hint_for_idea(routing, flags.thread_kind, &cur.title, &cur.prompt) {
        dock = dock.child(routing_hint_strip(k, &hint));
    }
    if flags.prompt_expanded {
        dock = dock.child(prompt_preview_well(k, &cur.prompt));
    }
    dock.child(inspector_action_bar(k, weave_btn, weave_status, flags.paused))
}

fn routing_hint_strip(k: &Kit, hint: &IdeaRoutingHint) -> El {
    let tone_ink = match hint.tone {
        AdvisoryTone::Warning => k.c.warning.icon,
        AdvisoryTone::Clean => k.c.success.icon,
        AdvisoryTone::Affinity => theme::value_inks(k).path,
        AdvisoryTone::WarmingUp => k.c.text_faint,
    };
    let tip = format!(
        "Advisory routing hint from local routing calibration ({}). It does not override your thread model or effort.",
        hint.note
    );
    row()
        .key("constellation-routing-hint")
        .w_full()
        .h(20.0)
        .gap(8.0)
        .center_y()
        .help(tip)
        .child(theme::pill(k, hint.badge.clone(), tone_ink))
        .child(trunc::end(theme::faint(k, hint.note.clone()), hint.note.clone()).grow(1.0).shrink().min_w(0.0))
}

fn weave_status_line(threads: &[ThreadMeta], signals: &[ProjectSignal], weave_pick: &WeavePick, weaving_now: bool) -> String {
    if weaving_now { return "Weaving through the Strand nexus…".to_owned(); }
    let title = |id: &str| -> String { signals.iter().find(|s| s.id == id).map_or_else(|| id.to_owned(), |s| clean_prose(threads, &s.title)) };
    match weave_pick {
        WeavePick::Empty if signals.len() > 6 => format!("Pick any 2 of {} signals (keys 1–6 for first 6, scroll for more)", signals.len()),
        WeavePick::Empty if signals.len() >= 2 => format!("Pick any 2 signals on the left (keys 1–{}) to weave a crossover", signals.len()),
        WeavePick::Empty => "Pick any 2 signals on the left to weave a crossover".to_owned(),
        WeavePick::One(a) => format!("Picked \"{}\" — pick 1 more signal", title(a)),
        WeavePick::Two(a, b) => format!("Ready to weave \"{}\" with \"{}\"", title(a), title(b)),
    }
}

fn inspector_top_row(k: &Kit, threads: &[ThreadMeta], cur: &ProactiveIdea, flags: DockFlags) -> El {
    let raw_body = if cur.why_now.trim().is_empty() { &cur.hook } else { &cur.why_now };
    let title_shown = clean_prose(threads, &cur.title);
    let body_shown = clean_prose(threads, raw_body);
    let pitch = if body_shown.is_empty() { title_shown } else { format!("{title_shown}: {body_shown}") };
    let prompt_btn = Button::new(if flags.prompt_expanded { "Hide prompt" } else { "Prompt" }).variant(ButtonVariant::Ghost).control_size(ControlSize::Small).help("Toggle full thread prompt preview").on_press(|s: &mut UiState, tx: &mut Tx| { tx.instant(); s.constellation_toggle_prompt(); }).build(k).press_scale(theme::motion::PRESS_SCALE).key("constellation-toggle-prompt");
    let remix_btn = Button::new("Remix").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).disabled(flags.paused).help("Push this strand one ambition notch bolder (R)").on_press(|s: &mut UiState| s.constellation_remix()).build(k).press_scale(theme::motion::PRESS_SCALE).key("constellation-remix");
    let dismiss_btn = Button::new("Dismiss").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).help("Dismiss strand with 1-click Undo").on_press(|s: &mut UiState, tx: &mut Tx| { if s.constellation_dismiss_focused() == 0 { tx.focus(CONSTELLATION_TRIGGER, false); } }).build(k).press_scale(theme::motion::PRESS_SCALE).key("constellation-dismiss");
    row().w_full().gap(12.0).items_start().child(text(pitch).key("constellation-inspector-pitch").font(k.ty.caption()).color(k.c.text_base).wrap_anywhere().grow(1.0).shrink().min_w(0.0)).child(row().gap(4.0).center_y().child(prompt_btn).child(remix_btn).child(dismiss_btn))
}

fn prompt_preview_well(k: &Kit, prompt: &str) -> El {
    col().key("constellation-prompt-preview").w_full().max_h(76.0).min_h(0.0).px(10.0).py(7.0).radius(k.radius.md).fill(k.c.bg_base).border(1.0, k.c.border_weak).scroll(ScrollSpec::default()).child(text(prompt.to_owned()).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_base).wrap_anywhere().w_full())
}

fn inspector_action_bar(k: &Kit, weave_btn: El, weave_status: String, paused: bool) -> El {
    let park_btn = Button::new("Park in Plan").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).help("Add to Plan Loose threads with Undo (P)").on_press(|s: &mut UiState| s.constellation_park_focused()).build(k).press_scale(theme::motion::PRESS_SCALE).key("constellation-park");
    let discuss_btn = Button::new("Discuss").variant(ButtonVariant::Outline).control_size(ControlSize::Small).help("Pre-fill the Coordinator composer without sending (D)").on_press(|s: &mut UiState, tx: &mut Tx| { s.constellation_discuss_focused(); tx.focus(crate::compose::Target::Coordinator.input(), false); }).build(k).press_scale(theme::motion::PRESS_SCALE).key("constellation-discuss");
    let start_btn = Button::new("Start thread").variant(ButtonVariant::Contrast).control_size(ControlSize::Small).disabled(paused).help("Start a thread directly with 0 Coordinator tokens (Enter)").on_press(|s: &mut UiState| s.constellation_start_focused()).build(k).press_scale(theme::motion::PRESS_SCALE).key("constellation-start");
    row()
        .w_full()
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(row().grow(1.0).shrink().min_w(180.0).gap(8.0).center_y().child(weave_btn).child(trunc::end(theme::faint(k, weave_status.clone()), weave_status).grow(1.0).shrink().min_w(0.0)))
        .child(row().gap(6.0).center_y().child(park_btn).child(discuss_btn).child(start_btn))
}

#[derive(Clone, Copy, Debug)]
struct Socket { x: f32, y: f32, vis: bool }

#[derive(Clone, Debug)]
struct FilamentSpec { p1: [f32; 2], p2: [f32; 2], nexus_y: Option<f32>, color: Color, width: f32, dashed: bool }

#[derive(Default)]
struct FilamentBatch {
    inactive: Vec<FilamentSpec>,
    active: Vec<FilamentSpec>,
    nexus: Vec<([f32; 2], f32, Color)>,
    sockets: Vec<([f32; 2], Color)>,
}

fn measure_sockets(cx: &Cx<UiState>, canvas: [f32; 4], signals: &[ProjectSignal], ideas: &[&ProactiveIdea]) -> (HashMap<String, Socket>, HashMap<String, Socket>) {
    let sig_vp = cx.window_layout("constellation-sig-scroll").unwrap_or(canvas);
    let idea_vp = cx.window_layout("constellation-idea-scroll").unwrap_or(canvas);
    let sigs = signals.iter().filter_map(|s| {
        let r = cx.window_layout(&format!("constellation-sig:{}", s.id))?;
        let cy = r[1] + r[3] * 0.5;
        Some((s.id.clone(), Socket { x: r[0] + r[2] - canvas[0], y: cy - canvas[1], vis: cy >= sig_vp[1] + 2.0 && cy <= sig_vp[1] + sig_vp[3] - 2.0 }))
    }).collect();
    let strand_map = ideas.iter().filter_map(|i| {
        let r = cx.window_layout(&format!("constellation-idea:{}", i.id))?;
        let cy = r[1] + r[3] * 0.5;
        Some((i.id.clone(), Socket { x: r[0] - canvas[0], y: cy - canvas[1], vis: cy >= idea_vp[1] + 2.0 && cy <= idea_vp[1] + idea_vp[3] - 2.0 }))
    }).collect();
    (sigs, strand_map)
}

fn filament_layer(cx: &Cx<UiState>, k: &Kit, signals: &[ProjectSignal], ideas: &[&ProactiveIdea], active_id: Option<&str>, hover: &ConstellationHover, mode: CanvasMode<'_>) -> El {
    let Some(canvas) = cx.window_layout("constellation-canvas") else {
        return el().key("constellation-filaments").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).inert().a11y_hidden();
    };
    let (sig_s, idea_s) = measure_sockets(cx, canvas, signals, ideas);
    let mut batch = FilamentBatch::default();
    match mode {
        CanvasMode::Synthesizing => collect_synth_filaments(cx, canvas, k, signals, &sig_s, &mut batch),
        CanvasMode::Error(_) => {}
        CanvasMode::Ready { weave_pick, weaving_now, .. } => {
            let hover_sig = match hover { ConstellationHover::Signal(id) => Some(id.as_str()), ConstellationHover::None | ConstellationHover::WeaveBtn => None };
            collect_ready_filaments(k, ideas, active_id, hover_sig, &sig_s, &idea_s, &mut batch);
            if *hover == ConstellationHover::WeaveBtn || weaving_now {
                collect_ghost_weave(k, weave_pick, weaving_now, ideas.first().map(|i| i.id.as_str()), &sig_s, &idea_s, &mut batch);
            }
            collect_signal_sockets(k, signals, ideas, active_id, hover_sig, weave_pick, &sig_s, &mut batch);
        }
    }
    paint_filaments(batch)
}

fn collect_synth_filaments(cx: &Cx<UiState>, canvas: [f32; 4], k: &Kit, signals: &[ProjectSignal], sig_s: &HashMap<String, Socket>, out: &mut FilamentBatch) {
    let skels: Vec<[f32; 2]> = (0..3).filter_map(|i| cx.window_layout(&format!("constellation-skel:{i}"))).map(|r| [r[0] - canvas[0], r[1] + r[3] * 0.5 - canvas[1]]).collect();
    if skels.is_empty() { return; }
    for (idx, sig) in signals.iter().take(6).enumerate() {
        if let Some(p1) = sig_s.get(&sig.id).filter(|p| p.vis) {
            out.inactive.push(FilamentSpec { p1: [p1.x, p1.y], p2: skels[idx % skels.len()], nexus_y: None, color: k.c.text_accent.alpha(0.28), width: 1.2, dashed: true });
        }
    }
}

fn collect_ready_filaments(k: &Kit, ideas: &[&ProactiveIdea], active_id: Option<&str>, hover_sig: Option<&str>, sig_s: &HashMap<String, Socket>, idea_s: &HashMap<String, Socket>, out: &mut FilamentBatch) {
    let (violet, accent, quiet) = (theme::value_inks(k).path, k.c.text_accent, k.c.border_strong.alpha(0.32));
    for idea in ideas {
        let Some(&p2) = idea_s.get(&idea.id).filter(|p| p.vis) else { continue };
        let is_focused = active_id == Some(idea.id.as_str());
        let emphasized = is_focused || hover_sig.is_some_and(|h| idea.signal_ids.iter().any(|s| s == h));
        let valid: Vec<(&str, Socket)> = idea.signal_ids.iter().filter_map(|sid| sig_s.get(sid).filter(|p| p.vis).map(|&p| (sid.as_str(), p))).collect();
        let avg_y = (valid.len() > 1).then(|| (valid.iter().map(|(_, p)| p.y).sum::<f32>() / valid.len() as f32) * 0.45 + p2.y * 0.55);
        for &(sid, p1) in &valid {
            if emphasized {
                let dim = hover_sig.is_some_and(|h| h != sid);
                let base = if idea.is_woven { violet } else { accent };
                out.active.push(FilamentSpec { p1: [p1.x, p1.y], p2: [p2.x, p2.y], nexus_y: idea.is_woven.then_some(avg_y).flatten(), color: base.alpha(if dim { 0.25 } else { 0.92 }), width: if dim { 1.2 } else { 2.0 }, dashed: false });
            } else {
                out.inactive.push(FilamentSpec { p1: [p1.x, p1.y], p2: [p2.x, p2.y], nexus_y: None, color: quiet, width: 1.1, dashed: false });
            }
        }
        if emphasized && idea.is_woven && valid.len() >= 2 && let Some(ny) = avg_y {
            out.nexus.push(([valid[0].1.x + (p2.x - valid[0].1.x) * LANDING_NEXUS_U, ny], 3.5, violet.alpha(0.95)));
        }
        if is_focused { out.sockets.push(([p2.x, p2.y], if idea.is_woven { violet } else { accent })); }
    }
}

fn collect_ghost_weave(k: &Kit, weave_pick: &WeavePick, weaving_now: bool, first_id: Option<&str>, sig_s: &HashMap<String, Socket>, idea_s: &HashMap<String, Socket>, out: &mut FilamentBatch) {
    let violet = theme::value_inks(k).path;
    if let (Some((a, b)), Some(fid)) = (weave_pick.pair(), first_id)
        && let (Some(&pa), Some(&pb), Some(&first)) = (sig_s.get(a).filter(|p| p.vis), sig_s.get(b).filter(|p| p.vis), idea_s.get(fid).filter(|p| p.vis))
    {
        let nx = pa.x + (first.x - pa.x) * LANDING_NEXUS_U;
        let ny = (pa.y + pb.y) * 0.25 + first.y * 0.5;
        for p in [pa, pb] {
            out.active.push(FilamentSpec { p1: [p.x, p.y], p2: [first.x, first.y], nexus_y: Some(ny), color: violet.alpha(0.85), width: 2.0, dashed: !weaving_now });
        }
        out.nexus.push(([nx, ny], 4.0, violet));
    }
}

#[expect(clippy::too_many_arguments, reason = "marks visible picked/linked left signal sockets")]
fn collect_signal_sockets(k: &Kit, signals: &[ProjectSignal], ideas: &[&ProactiveIdea], active_id: Option<&str>, hover_sig: Option<&str>, weave_pick: &WeavePick, sig_s: &HashMap<String, Socket>, out: &mut FilamentBatch) {
    let (violet, accent) = (theme::value_inks(k).path, k.c.text_accent);
    for sig in signals {
        if let Some(&p) = sig_s.get(&sig.id).filter(|p| p.vis) {
            if weave_pick.contains(&sig.id) { out.sockets.push(([p.x, p.y], violet)); }
            else if hover_sig == Some(sig.id.as_str()) || active_id.and_then(|id| ideas.iter().find(|i| i.id == id)).is_some_and(|i| i.signal_ids.iter().any(|s| s == &sig.id)) {
                out.sockets.push(([p.x, p.y], accent));
            }
        }
    }
}

fn paint_filaments(batch: FilamentBatch) -> El {
    rune::canvas_with(move |_size, _| {
        let mut shape = Shape::new();
        let dash = StrokeStyle::new().with_cap(LineCap::Round).with_dash_array([4.0, 3.0]);
        for spec in batch.inactive.iter().chain(batch.active.iter()) {
            let pts = sample_filament(spec.p1, spec.p2, spec.nexus_y);
            shape = if spec.dashed { shape.stroke_styled(pts, false, spec.width, dash.clone(), spec.color) } else { shape.stroke_with(pts, false, spec.width, LineCap::Round, spec.color) };
        }
        for &([x, y], r, color) in &batch.nexus { shape = shape.rounded_rect([x - r, y - r, r * 2.0, r * 2.0], r, color); }
        for &([x, y], color) in &batch.sockets { shape = shape.rounded_rect([x - 3.2, y - 3.2, 6.4, 6.4], 3.2, color); }
        shape
    })
    .key("constellation-filaments")
    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
    .inert()
    .a11y_hidden()
}

/// Sample a smooth cubic Bezier curve from `p1` to `p2` anchored at Loom's `u = 0.56` Strand nexus.
pub(crate) fn sample_filament(p1: [f32; 2], p2: [f32; 2], nexus_y: Option<f32>) -> Vec<[f32; 2]> {
    let dx = p2[0] - p1[0];
    let mut pts = Vec::with_capacity(BEZIER_STEPS + 1);
    if let Some(ny) = nexus_y {
        let nx = p1[0] + dx * LANDING_NEXUS_U;
        let half = BEZIER_STEPS / 2;
        let (c1a, c2a) = ([p1[0] + (nx - p1[0]) * 0.55, p1[1]], [nx - (nx - p1[0]) * 0.25, ny]);
        for i in 0..=half { pts.push(cubic_bezier(p1, c1a, c2a, [nx, ny], i as f32 / half as f32)); }
        let (c1b, c2b) = ([nx + (p2[0] - nx) * 0.35, ny], [p2[0] - (p2[0] - nx) * 0.35, p2[1]]);
        for i in 1..=half { pts.push(cubic_bezier([nx, ny], c1b, c2b, p2, i as f32 / half as f32)); }
    } else {
        let (c1, c2) = ([p1[0] + dx * LANDING_NEXUS_U, p1[1]], [p2[0] - dx * (1.0 - LANDING_NEXUS_U), p2[1]]);
        for i in 0..=BEZIER_STEPS { pts.push(cubic_bezier(p1, c1, c2, p2, i as f32 / BEZIER_STEPS as f32)); }
    }
    pts
}

fn cubic_bezier(p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], p3: [f32; 2], t: f32) -> [f32; 2] {
    let (u, tt) = (1.0 - t, t * t);
    let (uu, uuu, ttt) = (u * u, u * u * u, tt * t);
    [uuu * p0[0] + 3.0 * uu * t * p1[0] + 3.0 * u * tt * p2[0] + ttt * p3[0], uuu * p0[1] + 3.0 * uu * t * p1[1] + 3.0 * u * tt * p2[1] + ttt * p3[1]]
}

fn signal_kind_color(k: &Kit, kind: SignalKind) -> Color {
    match kind {
        SignalKind::Decision | SignalKind::MemoryHub => k.c.text_accent,
        SignalKind::Pitfall => k.c.danger.icon,
        SignalKind::Friction => k.c.warning.icon,
        SignalKind::Pipeline => k.c.success.icon,
        SignalKind::RecentArc => theme::value_inks(k).path,
    }
}

fn lens_color(k: &Kit, lens: IdeaLens) -> Color {
    match lens {
        IdeaLens::NextLeap => k.c.text_accent,
        IdeaLens::FrictionKiller => k.c.success.icon,
        IdeaLens::WildCard => theme::value_inks(k).path,
        IdeaLens::Unfinished => k.c.warning.icon,
    }
}

fn nexus_pill(k: &Kit, ink: Color, lead: El, label: &str, a11y_label: String, help: String, on_press: fn(&mut UiState)) -> El {
    let fill_alpha = if k.dark { 0.16 } else { 0.12 };
    let border_alpha = if k.dark { 0.30 } else { 0.24 };
    k.interactive(
        row()
            .h(24.0)
            .px(8.0)
            .gap(5.0)
            .center_y()
            .radius(12.0)
            .fill(ink.alpha(fill_alpha))
            .border(1.0, ink.alpha(border_alpha))
            .role("button")
            .label(a11y_label)
            .help(help)
            .focusable(true)
            .child(lead)
            .child(text(label).font(k.ty.text_xsmall_medium).color(ink).nowrap()),
    )
    .press_scale(theme::motion::PRESS_SCALE)
    .on_press(on_press)
    .key(CONSTELLATION_TRIGGER)
}

fn pending_dot(s: &UiState, ink: Color) -> El {
    let pulse = |t: f32| 0.45 + 0.55 * (0.5 + 0.5 * (t * 4.5).sin());
    match crate::scope::clock(s) {
        Some(t) => {
            let live = s.scope_live.clone();
            crate::scope::live_canvas(&live, move |size, now| {
                let r = size[0].min(size[1]) / 2.0;
                Shape::new().rounded_rect([0.0, 0.0, size[0], size[1]], r, ink.alpha(pulse(now.unwrap_or(t))))
            })
            .size(7.0, 7.0)
            .key("constellation-trigger-dot")
            .a11y_hidden()
        }
        None => el().size(7.0, 7.0).radius(3.5).fill(ink).key("constellation-trigger-dot").a11y_hidden(),
    }
}

fn cached_trigger(k: &Kit, open: bool, cached_n: usize) -> El {
    let icon_color = if open { k.c.text_base } else { k.c.text_muted };
    let fill = if open { theme::selected_fill(k) } else { Color::TRANSPARENT };
    k.interactive(
        row()
            .h(24.0)
            .px(6.0)
            .gap(4.0)
            .center_y()
            .radius(k.radius.md)
            .fill(fill)
            .role("button")
            .label("Idea Constellation")
            .help(format!("Idea Constellation · {} cached (⇧⌘I)", plural(cached_n, "strand")))
            .focusable(true)
            .child(rune::icon(&theme::LIGHTBULB_LIT, 14.0).color(icon_color).a11y_hidden())
            .child(text(number(cached_n)).key("constellation-cached-count").font(k.ty.text_xsmall).color(k.c.text_faint).nowrap()),
    )
    .press_scale(theme::motion::PRESS_SCALE)
    .on_press(|s: &mut UiState| s.toggle_constellation())
    .key(CONSTELLATION_TRIGGER)
}

/// Toolbar Nexus Pill (`constellation-trigger`) in `main_toolbar`'s trailing cluster.
/// Renders all 4 background-task states using Loom's Five Inks:
/// 1. Idle / Cached (quiet 24 pt icon button, plus faint cached count when strands are cached)
/// 2. Weaving / Remixing / Steering / Refreshing (Loom Indigo 24 pt pill; static dot under Reduce Motion)
/// 3. Arrived while away (Ready Green 24 pt pill; opens focused on the new strand and clears `unseen_arrival`)
/// 4. Error while away (Failed Red 24 pt pill; opens sheet to inline Retry with local signals intact)
pub fn toolbar_trigger(s: &UiState, k: &Kit) -> El {
    let paused = s.project().is_none_or(|p| p.status != ProjectStatus::Active);
    let st = s.view().map(|v| &v.constellation);
    let open = s.constellation_open();
    if paused {
        return theme::icon_button(k, &theme::LIGHTBULB, "Idea Constellation")
            .variant(rune_kit::IconButtonVariant::GhostMuted)
            .disabled(true)
            .help("Project is paused. Resume to open Idea Constellation.")
            .on_press(|s: &mut UiState| s.toggle_constellation())
            .build()
            .key(CONSTELLATION_TRIGGER);
    }
    if let Some(verb) = st.and_then(ConstellationState::pending_verb) {
        let ink = k.c.text_accent;
        return nexus_pill(k, ink, pending_dot(s, ink), verb, format!("Idea Constellation · {verb}"), format!("{verb} Click to inspect (⇧⌘I)"), UiState::toggle_constellation);
    }
    if !open && let Some(arrival) = st.and_then(|c| c.unseen_arrival.as_ref()) {
        let ink = k.c.success.icon;
        let label = match arrival.kind {
            ConstellationArrivalKind::Woven => "Crossover ready",
            ConstellationArrivalKind::Remixed => "Remix ready",
            ConstellationArrivalKind::Steered | ConstellationArrivalKind::Refreshed => "Strands ready",
        };
        let dot = el().size(7.0, 7.0).radius(3.5).fill(ink).key("constellation-trigger-dot").a11y_hidden();
        return nexus_pill(k, ink, dot, label, format!("Idea Constellation · {label}"), format!("{} · Click to view in Idea Constellation (⇧⌘I)", arrival.title), UiState::open_constellation);
    }
    if st.is_some_and(ConstellationState::has_error) {
        let ink = k.c.danger.icon;
        let icon = rune::icon(&theme::WARN, 12.0).color(ink).a11y_hidden();
        return nexus_pill(k, ink, icon, "Synthesis failed", "Idea Constellation · Synthesis failed".to_owned(), "Constellation synthesis failed · Click to retry with local signals intact (⇧⌘I)".to_owned(), UiState::toggle_constellation);
    }
    let cached_n = st.map_or(0, ConstellationState::cached_count);
    if cached_n > 0 {
        return cached_trigger(k, open, cached_n);
    }
    let icon = if open { &theme::LIGHTBULB_LIT } else { &theme::LIGHTBULB };
    let variant = if open { rune_kit::IconButtonVariant::Ghost } else { rune_kit::IconButtonVariant::GhostMuted };
    theme::icon_button(k, icon, "Idea Constellation").variant(variant).help("Idea Constellation (⇧⌘I)").on_press(|s: &mut UiState| s.toggle_constellation()).build().key(CONSTELLATION_TRIGGER)
}

/// Helper for tests/scenes: whether `v` has any cached Constellation strands.
pub fn has_cached_strands(v: &ProjectView) -> bool {
    v.constellation.cached_count() > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bezier_filament_passes_through_u_056_nexus_when_woven() {
        let (p1, p2, ny) = ([250.0, 100.0], [358.0, 200.0], 145.0);
        let pts = sample_filament(p1, p2, Some(ny));
        assert_eq!(pts.len(), BEZIER_STEPS + 1);
        assert_eq!(pts[0], p1);
        assert_eq!(*pts.last().unwrap(), p2);
        let mid = pts[BEZIER_STEPS / 2];
        let expected_nx = p1[0] + (p2[0] - p1[0]) * LANDING_NEXUS_U;
        assert!((mid[0] - expected_nx).abs() < 0.01, "nexus x mismatch: {mid:?} vs {expected_nx}");
        assert!((mid[1] - ny).abs() < 0.01, "nexus y mismatch: {mid:?} vs {ny}");
    }
}
