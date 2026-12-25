//! The project conversation: the coordinator's transcript with thread cards, suggestion cards,
//! instruction proposals and the manual routing chooser, over the composer.

use crate::prose::{Body, Weight, Wrap};
use crate::state::UiState;
use crate::theme;
use crate::trunc;
use loom_core::hub::{Command, Route};
use loom_core::model::*;
use loom_core::words;
use rune::{Cx, El, FileDialogOptions, ScrollSpec, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, Checkbox, ControlSize, Field, IconButtonVariant, Kit, TextArea, TextInput};

use std::borrow::Cow;
use std::rc::Rc;

/// Lightweight descriptor for one row in the virtualized Coordinator conversation list.
/// Built in a single O(N) pass with zero element or string allocations; Rune calls the row
/// builder only for the rows inside the mounted viewport window.
#[derive(Hash)]
enum ConvRow {
    Welcome,
    Outcomes { start: usize, len: usize, first_n: u64 },
    ArtifactPreview { conv_idx: usize, n: u64 },
    TurnRule { n: u64 },
    ReportHead { idx: usize, n: u64, label: &'static str },
    Entry { idx: usize, n: u64, stale: bool, io_gap: bool },
    CitePopover,
    Stream,
}

impl ConvRow {
    fn key(&self) -> Cow<'static, str> {
        match *self {
            ConvRow::Welcome => Cow::Borrowed("conv-welcome"),
            ConvRow::Outcomes { first_n, .. } => Cow::Owned(format!("outcomes:{first_n}")),
            ConvRow::ArtifactPreview { n, .. } => Cow::Owned(format!("artifact-preview:{n}")),
            ConvRow::TurnRule { n } => Cow::Owned(format!("turn:{n}")),
            ConvRow::ReportHead { n, .. } => Cow::Owned(format!("report-head:{n}")),
            ConvRow::Entry { n, .. } => Cow::Owned(format!("entry:{n}")),
            ConvRow::CitePopover => Cow::Borrowed("cite-popover"),
            ConvRow::Stream => Cow::Borrowed("conv-stream"),
        }
    }
}

/// Map each thread with previewable outbox artifacts to `(emit_after_conv_idx, source_conv_idx)`
/// so each thread renders one inline preview card right after its latest `Outcome` (or the
/// `catch_up` card that absorbed it, falling back to its latest `ThreadCard`).
fn artifact_preview_anchors(v: &crate::state::ProjectView, absorbed_by: &[Option<usize>]) -> Vec<(usize, usize)> {
    let mut tids: Vec<&str> = Vec::new();
    for it in &v.library {
        if super::viewer::is_previewable_artifact(it) && let Some(tid) = it.thread.as_deref() && !tids.contains(&tid) {
            tids.push(tid);
        }
    }
    if tids.is_empty() { return Vec::new(); }
    let mut out = Vec::with_capacity(tids.len());
    for tid in tids {
        let src = v.conv.iter().rposition(|e| matches!(&e.body, ConvBody::Outcome(o) if o.thread == tid))
            .or_else(|| v.conv.iter().rposition(|e| matches!(&e.body, ConvBody::ThreadCard { thread, .. } if thread == tid)));
        if let Some(src_idx) = src {
            let emit_idx = absorbed_by[src_idx].unwrap_or(src_idx);
            out.push((emit_idx, src_idx));
        }
    }
    out.sort_by_key(|&(emit, src)| (emit, src));
    out
}

fn absorbed_outcome_owners(conv: &[ConvEntry]) -> Vec<Option<usize>> {
    let mut absorbed_by: Vec<Option<usize>> = vec![None; conv.len()];
    for (idx, e) in conv.iter().enumerate() {
        if is_catch_up(e) {
            for j in (0..idx).rev() {
                match &conv[j].body {
                    ConvBody::User { .. } | ConvBody::Local { .. } | ConvBody::Coordinator { .. } => break,
                    ConvBody::Outcome(_) => absorbed_by[j] = Some(idx),
                    ConvBody::System { .. } | ConvBody::ThreadCard { .. } | ConvBody::Suggestions(_)
                    | ConvBody::SafeguardsReceipt(_) | ConvBody::CheckSuggestions(_) | ConvBody::Proposal { .. }
                    | ConvBody::RoutingProposal { .. } | ConvBody::RouteChoice { .. } | ConvBody::DecisionReceipt { .. }
                    | ConvBody::RemoteOp { .. } | ConvBody::ProjectQuery { .. } | ConvBody::Unknown(_) => {}
                }
            }
        }
    }
    absorbed_by
}

fn collect_conv_rows(s: &UiState, v: &crate::state::ProjectView) -> Vec<ConvRow> {
    let absorbed_by = absorbed_outcome_owners(&v.conv);
    let anchors = artifact_preview_anchors(v, &absorbed_by);
    let mut rows: Vec<ConvRow> = Vec::with_capacity(v.conv.len() + anchors.len() + 2);
    if v.conv.is_empty() && !v.busy {
        rows.push(ConvRow::Welcome);
    }
    let cite_anchor_n: Option<u64> = s.cite.as_ref().filter(|d| d.target == Target::Coordinator).and_then(|d| d.anchor_key.strip_prefix("entry:")).and_then(|num| num.parse().ok());
    let mut turns = 0;
    let newest = v.conv.iter().rposition(|e| matches!(e.body, ConvBody::Coordinator { .. }));
    let mut after_reply = false;
    for (i, e) in v.conv.iter().enumerate() {
        if outcome_of(e).is_some() {
            if absorbed_by[i].is_some() { continue; }
            if i == 0 || outcome_of(&v.conv[i - 1]).is_none() || absorbed_by[i - 1].is_some() {
                let len = v.conv[i..].iter().enumerate().take_while(|(k, x)| outcome_of(x).is_some() && absorbed_by[i + k].is_none()).count();
                rows.push(ConvRow::Outcomes { start: i, len, first_n: e.n });
                for &(emit, src) in &anchors {
                    if emit >= i && emit < i + len {
                        rows.push(ConvRow::ArtifactPreview { conv_idx: src, n: v.conv[src].n });
                    }
                }
            }
            continue;
        }
        match &e.body {
            ConvBody::User { .. } | ConvBody::Local { .. } => {
                if turns > 0 { rows.push(ConvRow::TurnRule { n: e.n }); }
                turns += 1;
                after_reply = false;
            }
            ConvBody::Coordinator { event, .. } => {
                if event != "catch_up" && let Some(label) = report_label(event, after_reply) {
                    rows.push(ConvRow::ReportHead { idx: i, n: e.n, label });
                }
                after_reply = true;
            }
            ConvBody::System { .. } | ConvBody::ThreadCard { .. } | ConvBody::Suggestions(_)
            | ConvBody::SafeguardsReceipt(_) | ConvBody::CheckSuggestions(_) | ConvBody::Proposal { .. }
            | ConvBody::RoutingProposal { .. } | ConvBody::RouteChoice { .. } | ConvBody::DecisionReceipt { .. }
            | ConvBody::Outcome(_) | ConvBody::RemoteOp { .. } | ConvBody::ProjectQuery { .. } | ConvBody::Unknown(_) => {}
        }
        if !matches!(e.body, ConvBody::Unknown(_)) {
            rows.push(ConvRow::Entry { idx: i, n: e.n, stale: newest.is_some_and(|last| i < last), io_gap: false });
        }
        for &(emit, src) in &anchors {
            if emit == i {
                rows.push(ConvRow::ArtifactPreview { conv_idx: src, n: v.conv[src].n });
            }
        }
        if matches!(e.body, ConvBody::Coordinator { .. }) && cite_anchor_n == Some(e.n) {
            rows.push(ConvRow::CitePopover);
        }
    }
    if v.busy && !v.stream_pace.visible(&v.stream).trim().is_empty() { rows.push(ConvRow::Stream); }
    mark_conv_io_gaps(&v.conv, &mut rows);
    rows
}

fn mark_conv_io_gaps(conv: &[ConvEntry], rows: &mut [ConvRow]) {
    for i in 0..rows.len() {
        let is_user = matches!(rows[i], ConvRow::Entry { idx, .. } if matches!(conv[idx].body, ConvBody::User { .. } | ConvBody::Local { .. }));
        let next_is_output = rows.get(i + 1).is_some_and(|next| !matches!(next, ConvRow::TurnRule { .. }));
        if is_user && next_is_output && let ConvRow::Entry { io_gap, .. } = &mut rows[i] {
            *io_gap = true;
        }
    }
}

fn render_conv_row(s: &UiState, k: &Kit, slug: &str, p_status: ProjectStatus, bubble_inner_w: f32, row_spec: &ConvRow, links_cell: &std::cell::OnceCell<crate::prose::Links>) -> El {
    let (Some(p), Some(v)) = (s.project(), s.view()) else { return col() };
    let r = theme::rhythm_from_kit(k);
    let density = s.density();
    match *row_spec {
        ConvRow::Welcome => welcome(s, p, k).max_w(r.column),
        ConvRow::Outcomes { start, len, .. } => {
            let run: Vec<(u64, &Outcome)> = v.conv[start..start + len].iter().filter_map(|e| outcome_of(e).map(|o| (e.n, o))).collect();
            outcomes(s, k, r, &run)
        }
        ConvRow::ArtifactPreview { conv_idx, n } => {
            let Some(tid) = v.conv.get(conv_idx).and_then(|e| e.body.thread()) else { return col() };
            let items = super::viewer::thread_preview_artifacts(&v.library, tid);
            if items.is_empty() { return col(); }
            super::viewer::inline_artifact_card(s, k, r, slug, format!("artifact-preview:{n}"), tid, &items).max_w(r.column)
        }
        ConvRow::TurnRule { n } => theme::turn_rule_for(k, r, format!("turn:{n}")),
        ConvRow::ReportHead { idx, label, .. } => report_head(k, r, &v.conv[idx], label),
        ConvRow::Entry { idx, stale, io_gap, .. } => {
            let e = &v.conv[idx];
            let links = links_cell.get_or_init(|| crate::prose::Links::project(s, slug));
            let target = super::openui::ActionTarget::coordinator(slug, p_status);
            let again = send_again_offered(&v.conv, idx);
            let weight = if stale { Weight::Quiet } else { Weight::Normal };
            let genui_rev = s.genui_cards.entry_rev(&crate::genui::entry_key_for(&target.scope_key(), &format!("entry:{}", e.n)));
            match &e.body {
                ConvBody::Coordinator { event, .. } if event == "catch_up" => away_summary_card(s, k, r, slug, v, idx, weight, links, &target).max_w(r.column),
                ConvBody::User { .. } | ConvBody::Local { .. } | ConvBody::Coordinator { .. } | ConvBody::System { .. } => {
                    let bubble_open = !s.expanded_user_bubbles.is_empty() && s.expanded_user_bubbles.contains(&conv_bubble_key(slug, e.n));
                    let mem_open = !s.expanded_memory_diffs.is_empty() && s.expanded_memory_diffs.contains(&memory_diff_key(slug, e.n));
                    let bw = matches!(e.body, ConvBody::User { .. } | ConvBody::Local { .. }).then_some(bubble_inner_w.round() as u32);
                    rune::memo(
                        format!("entry:{}", e.n),
                        ((e.text(), std::mem::discriminant(&e.body), again, bubble_open, mem_open, bw, k.dark, density), (stale, io_gap, links, &target, v.threads.len(), genui_rev)),
                        || entry(s, k, slug, e, weight, again, if io_gap { r.io_gap_extra } else { 0.0 }, bubble_inner_w, links, &target).max_w(r.column),
                    )
                }
                ConvBody::ThreadCard { thread, asked, .. } => rune::memo(
                    format!("entry:{}", e.n),
                    (e.text(), asked, s.thread(thread).map(|t| (t.title.as_str(), t.effort.as_str())), s.effective(p).threads.effort, asked.trim().is_empty() && v.transcripts.contains_key(thread.as_str()), k.dark, density),
                    || entry(s, k, slug, e, weight, again, 0.0, bubble_inner_w, links, &target).max_w(r.column),
                ),
                ConvBody::Suggestions(_) | ConvBody::SafeguardsReceipt(_) | ConvBody::CheckSuggestions(_)
                | ConvBody::Proposal { .. } | ConvBody::RoutingProposal { .. } | ConvBody::RouteChoice { .. }
                | ConvBody::DecisionReceipt { .. } | ConvBody::Outcome(_) | ConvBody::RemoteOp { .. } | ConvBody::ProjectQuery { .. }
                | ConvBody::Unknown(_) => entry(s, k, slug, e, weight, again, 0.0, bubble_inner_w, links, &target).max_w(r.column),
            }
        }
        ConvRow::CitePopover => crate::prose::cite_popover(s, k).map_or_else(col, |el| el.max_w(r.column)),
        ConvRow::Stream => {
            let links = links_cell.get_or_init(|| crate::prose::Links::project(s, slug));
            let target = super::openui::ActionTarget::coordinator(slug, p_status);
            let shown = v.stream_pace.visible(&v.stream);
            col().key("conv-stream").w_full().max_w(r.column).child(crate::prose::markdown(k, shown, "conv-stream", Wrap::Anywhere, Body::Streaming, links, &target))
        }
    }
}

fn coord_pending_model_banner(k: &Kit, slug: &str, running: &loom_core::model::AgentChoice, configured: &loom_core::model::AgentChoice) -> El {
    let run_m = loom_engine::model_display(&running.provider, &running.model);
    let run_e = super::model_deck::effort_short(&running.effort);
    let next_m = loom_engine::model_display(&configured.provider, &configured.model);
    let next_e = super::model_deck::effort_short(&configured.effort);
    let words = format!("Current Coordinator turn is still running on {run_m} ({run_e}). Next turns use {next_m} ({next_e}).");
    let (sl_r, ch_r) = (slug.to_owned(), running.clone());
    let cancel_btn = Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .help("Cancel switch and keep the running model and effort for future turns")
        .on_press(move |s: &mut UiState| s.send(Command::UpdateProject { slug: sl_r.clone(), edit: loom_core::hub::ProjectEdit::Coordinator(ch_r.clone()) }))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("coord-pending-model-cancel");
    let (sl_f, ch_f) = (slug.to_owned(), configured.clone());
    let force_btn = Button::new("Force stop & re-run")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Regular)
        .help("Cancel the current Coordinator turn and re-run it immediately on the new setting")
        .on_press(move |s: &mut UiState| {
            s.open_menu = None;
            s.send(Command::ForceStopAndSwitchCoordinator { slug: sl_f.clone(), choice: ch_f.clone() });
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("coord-pending-model-force");
    let controls = row().gap(6.0).flex_wrap().center_y().child(cancel_btn).child(force_btn);
    let said = text(words).font(k.ty.caption()).color(k.c.text_base).wrap().grow(1.0).shrink().min_w(0.0);
    theme::banner_icon(k, &theme::CLOCK, k.c.text_muted, said, Some(controls)).key("coord-pending-model")
}

fn conv_banners(s: &UiState, k: &Kit, p: &Project, v: &crate::state::ProjectView) -> Option<El> {
    let slug = &p.slug;
    let mut banners = col().w_full();
    let mut any_banner = false;
    if let Some(problem) = s.cli_problem() {
        any_banner = true;
        let recheck = Button::new("Recheck").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).on_press(|s: &mut UiState| s.send(Command::Recheck)).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("banner-recheck");
        banners = banners.child(theme::banner(k, k.c.danger.icon, format!("Loom cannot reach pi ({problem}). Install it or sign in, then recheck."), Some(recheck)).key("banner-cli-missing"));
    }
    if p.status == ProjectStatus::Paused {
        any_banner = true;
        let sl = slug.clone();
        let resume = Button::new("Resume").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| s.send(Command::Resume { slug: sl.clone() })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("banner-resume");
        banners = banners.child(theme::banner(k, k.c.warning.icon, "This project is paused. Loom stopped its threads and blocks new messages.", Some(resume)).key("banner-paused"));
    }
    if let Some(stuck) = &v.stuck {
        any_banner = true;
        let sl = slug.clone();
        let restart = Button::new("Restart coordinator").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| s.send(Command::RestartCoordinator { slug: sl.clone() })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("banner-restart-btn");
        banners = banners.child(theme::banner(k, k.c.warning.icon, stuck.clone(), Some(restart)).key("banner-restart"));
    }
    if v.busy && p.status == ProjectStatus::Active && let Some(running) = &v.coord_running {
        let configured = s.effective(p).coordinator;
        if running != &configured {
            any_banner = true;
            banners = banners.child(coord_pending_model_banner(k, slug, running, &configured));
        }
    }
    any_banner.then(|| theme::banner_slot_for(theme::rhythm(s.density()), banners))
}

pub fn pane(s: &UiState, cx: &Cx<UiState>, k: &Kit, centre_w: f32, layer: &mut Vec<El>) -> El {
    let (Some(p), Some(v)) = (s.project(), s.view()) else { return empty(s, k) };
    let slug = p.slug.clone();
    let density = s.density();
    let r = theme::rhythm(density);
    let activity = crate::strip::model(s);
    let rows = collect_conv_rows(s, v);
    if let Some(pop) = open_outcomes_popover(s, k, r, v, &rows) { layer.push(pop); }
    let row_count = rows.len();
    let rows_rc = Rc::new(rows);
    let (rows_k, rows_b) = (Rc::clone(&rows_rc), Rc::clone(&rows_rc));
    let (dark, slug_b, p_status) = (k.dark, slug.clone(), p.status);
    let kit_cell: std::cell::OnceCell<Kit> = std::cell::OnceCell::new();
    let links_cell: std::cell::OnceCell<crate::prose::Links> = std::cell::OnceCell::new();
    let lib_ver: usize = v.library.iter().map(|i| i.versions.len().max(1)).sum();
    let viewer_path = s.viewer.as_ref().map(|vw| vw.path.as_os_str());
    let list = col()
        .key("conv-list")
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
                render_conv_row(s, k, &slug_b, p_status, user_bubble_inner_w(r, centre_w), &rows_b[i], &links_cell)
            },
        )
        .virtual_rows_version((&slug, density, user_bubble_inner_w(r, centre_w).round() as u32, lib_ver, viewer_path, &*rows_rc));
    let mut main = col().w_full().h_full().min_h(0.0);
    if let Some(slot) = conv_banners(s, k, p, v) {
        main = main.child(slot);
    }
    let scroll = col().key("conv").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::stick_bottom()).scroll_edge_fade(theme::SCROLL_FADE).on_at_bottom_if(|s: &mut UiState, at| std::mem::replace(&mut s.follow.conv, at) != at).child(theme::lane_for(r, list));
    let latest = (!s.follow.conv).then(|| latest_pill(k, "conv-latest", "conv", |s| s.follow.conv = true));
    main.child(k.scroll_bar(scroll).children(latest)).child(theme::dock_for(r, composer(s, cx, k, r, p, v.busy, &activity, centre_w, layer)))
}

/// The single actionable "Waiting on you" banner, shared by the conversation pane and full-window
/// surfaces (Review, Settings) so urgent prompts stay reachable from any screen.
pub fn waiting_banner(k: &Kit, w: &crate::strip::Waiting) -> El {
    let (w_slug, w_tid) = (w.slug.clone(), w.tid.clone());
    let open = Button::new("Open")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Regular)
        .on_press(move |s: &mut UiState, tx: &mut Tx| open_waiting(s, tx, &w_slug, w_tid.as_deref()))
        .build(k)
        .press_scale(crate::theme::motion::PRESS_SCALE)
        .key("banner-waiting-open");
    theme::banner(k, k.c.warning.icon, w.text.clone(), Some(open)).key("banner-waiting")
}

fn open_waiting(s: &mut UiState, tx: &mut Tx, slug: &str, tid: Option<&str>) {
    tx.instant();
    s.screen = crate::state::Screen::Main;
    if s.current.as_deref() != Some(slug) {
        s.select_project(slug);
    }
    if let Some(tid) = tid {
        s.open_thread(tid);
    }
}

/// "Latest", over the bottom of a transcript scrolled up from its end: jumps back to the end
/// (where the viewport follows new lines again) and goes away.
pub fn latest_pill(k: &Kit, key: &'static str, viewport: &'static str, follow: fn(&mut UiState)) -> El {
    let button = Button::new("Latest")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .icon(&theme::ARROW_DOWN)
        .help("Jump to the latest message")
        .on_press(move |s: &mut UiState, tx: &mut Tx| {
            follow(s);
            tx.scroll_to_bottom(viewport);
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(key);
    theme::motion::appear(
        row().key(format!("{key}-layer")).w_full().justify_center().pin(Some(0.0), None, Some(0.0), Some(12.0)).child(k.elevate(button, &k.elevation.raised)),
        theme::motion::CARD,
    )
}

enum PiSetupKind {
    Missing,
    Auth { cmd: &'static str, version: Option<String>, path: String, anthropic_auth: bool },
    Offline,
    PermissionDenied,
    Broken { path: String, why: String },
}

fn classify_pi_setup(s: &UiState) -> Option<PiSetupKind> {
    if !s.startup.probed { return None; }
    let want = s.project_defaults().coordinator.provider;
    let p = match s.probe(&want) {
        Some(p) if p.usable() => return None,
        Some(p) => p,
        None if want != "pi" => return Some(PiSetupKind::Broken { path: want, why: "not installed or unavailable".into() }),
        None => return Some(PiSetupKind::Missing),
    };
    let problems = p.problems.join("; ");
    let why = || if problems.is_empty() { "unavailable".to_owned() } else { problems.clone() };
    if want != "pi" {
        let path = p.path.as_ref().map(|x| x.display().to_string()).unwrap_or(want);
        return Some(PiSetupKind::Broken { path, why: why() });
    }
    let lower = problems.to_ascii_lowercase();
    // Local `--version` failure (timeout, EACCES) or non-executable binary is always Broken -> Advanced.
    if let Some(path) = &p.path && (lower.contains("--version failed:") || lower.contains("not an executable file")) {
        return Some(PiSetupKind::Broken { path: path.display().to_string(), why: problems });
    }
    if let Some(path) = &p.path && (p.signed_in == Some(false) || ["not signed in", "sign in", "auth login"].iter().any(|w| lower.contains(w))) {
        let anthropic_auth = lower.contains("pi auth login anthropic");
        let cmd = if anthropic_auth { "pi auth login anthropic" } else { "pi" };
        return Some(PiSetupKind::Auth { cmd, version: p.version.clone(), path: path.display().to_string(), anthropic_auth });
    }
    if ["operation not permitted", "eperm", "privacy", "macos permission"].iter().any(|w| lower.contains(w)) { return Some(PiSetupKind::PermissionDenied); }
    if ["offline", "cannot reach", "network", "could not resolve", "vpn"].iter().any(|w| lower.contains(w)) { return Some(PiSetupKind::Offline); }
    match &p.path {
        Some(path) => Some(PiSetupKind::Broken { path: path.display().to_string(), why: why() }),
        None => Some(PiSetupKind::Missing),
    }
}

fn cmd_well(k: &Kit, key: &'static str, cmd: &str) -> El {
    row().key(key).w_full().min_w(0.0).px(12.0).py(8.0).radius(k.radius.md).fill(theme::log_well(k)).center_y().child(text(cmd.to_owned()).font(theme::mono(k.ty.caption())).color(k.c.text_base).wrap_anywhere().grow(1.0).shrink().min_w(0.0))
}

fn step_head(k: &Kit, icon: &'static rune::Icon, ink: rune::Color, prefix: &'static str, title: &str, badge: Option<(&str, rune::Color)>, desc: impl Into<String>) -> El {
    let t_row = row().gap(8.0).center_y().flex_wrap().child(text(title.to_owned()).key(format!("{prefix}-title")).font(k.ty.ui_medium).color(k.c.text_base)).children(badge.map(|(b, b_ink)| theme::pill(k, b, b_ink)));
    row().w_full().gap(12.0).items_start().child(theme::state_tile(k, icon, ink)).child(col().grow(1.0).shrink().gap(3.0).child(t_row).child(text(desc.into()).key(format!("{prefix}-desc")).font(k.ty.caption()).color(k.c.text_muted).wrap()))
}

fn step_primary_btn(k: &Kit, label: &str, icon: Option<&'static rune::Icon>, key: &'static str, f: impl Fn(&mut UiState) + 'static) -> El {
    let b = Button::new(label).variant(ButtonVariant::Contrast).control_size(ControlSize::Regular).on_press(f);
    let b = if let Some(ic) = icon { b.icon(ic) } else { b };
    b.build(k).press_scale(theme::motion::PRESS_SCALE).key(key)
}

fn step_copy_btn(k: &Kit, label: &str, key: &'static str, cmd: String) -> El {
    Button::new(label).variant(ButtonVariant::Outline).control_size(ControlSize::Regular).on_press(move |s: &mut UiState, tx: &mut Tx| { tx.copy(&cmd); s.toast("Copied to the clipboard"); }).build(k).press_scale(theme::motion::PRESS_SCALE).key(key)
}

fn step_recheck_btn(k: &Kit, variant: ButtonVariant) -> El {
    Button::new("Recheck").variant(variant).control_size(ControlSize::Regular).on_press(|s: &mut UiState| s.send(Command::Recheck)).build(k).press_scale(theme::motion::PRESS_SCALE).key("empty-setup-recheck")
}

fn step_substep(k: &Kit, dot_ink: rune::Color, label: &str, active: bool) -> El {
    let (ink, font) = if active { (k.c.text_base, k.ty.text_xsmall_medium) } else { (k.c.text_muted, k.ty.caption()) };
    row().w_full().gap(8.0).center_y().child(theme::dot(dot_ink)).child(text(label.to_owned()).font(font).color(ink).wrap().grow(1.0).shrink())
}

fn step_pending_row(k: &Kit, key: &'static str, label: &str) -> El {
    row().key(key).w_full().px(14.0).py(10.0).gap(10.0).center_y().radius(k.radius.lg).border(1.0, k.c.border_weak).child(theme::dot(k.c.text_faint)).child(text(label.to_owned()).font(k.ty.ui).color(k.c.text_faint).wrap().grow(1.0).shrink())
}

fn step_receipt_inner(k: &Kit, key: &'static str, icon: &'static rune::Icon, tile_ink: rune::Color, title: &str, detail: El, trailing: El) -> El {
    row()
        .key(key)
        .w_full()
        .min_w(0.0)
        .px(14.0)
        .py(7.0)
        .gap(10.0)
        .center_y()
        .child(theme::state_tile(k, icon, tile_ink))
        .child(text(title.to_owned()).font(k.ty.ui_medium).color(k.c.text_base).nowrap())
        .child(detail)
        .child(trailing)
}

fn step_receipt_row(k: &Kit, key: &'static str, icon: &'static rune::Icon, tile_ink: rune::Color, title: &str, detail: String, trailing: El) -> El {
    let detail_el = trunc::end(text(detail.clone()).font(theme::mono(k.ty.caption())).color(k.c.text_muted), detail).grow(1.0).shrink().min_w(0.0);
    theme::lifted_card(k).w_full().child(step_receipt_inner(k, key, icon, tile_ink, title, detail_el, trailing))
}

/// F-02: Render Step 1's verified CLI summary with the version and trailing "signed in" pinned
/// non-wrapping while the binary path shrinks via `trunc::middle`, so "signed in" is never cut.
fn step1_ready_detail(s: &UiState, k: &Kit, want: &str) -> El {
    let font = theme::mono(k.ty.caption());
    let Some(p) = s.probe(want) else {
        return text("ready").font(font).color(k.c.text_muted).nowrap().grow(1.0);
    };
    let ver = p.version.as_deref().map(str::trim).unwrap_or("");
    let full_path = p.path.as_ref().map(|x| x.display().to_string()).unwrap_or_default();
    let mut r = row().grow(1.0).shrink().min_w(0.0).gap(6.0).center_y();
    let sep = || text("·").font(font).color(k.c.text_faint).nowrap();
    if !ver.is_empty() {
        r = r.child(text(ver.to_owned()).font(font).color(k.c.text_muted).nowrap()).child(sep());
    }
    if !full_path.is_empty() {
        let shown = trunc::display_path(&full_path, &[], &trunc::home(s.harness.fixture));
        r = r.child(trunc::middle(text(shown).font(font).color(k.c.text_muted), full_path).shrink().min_w(0.0)).child(sep());
    }
    r.child(text("signed in").font(font).color(k.c.text_muted).nowrap())
}

fn live_wait_strip(s: &UiState, k: &Kit, words: &str) -> El {
    let mode = crate::dither::Field::at(crate::dither::Mode::Thinking);
    let frame = if s.reduced_motion.get() { mode.still_frame() } else { mode.frame() };
    let recheck = Button::new("Recheck").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(|s: &mut UiState| { s.onboarding.cli_step = crate::state::OnboardingCliStep::Default; s.send(Command::Recheck); }).build(k).press_scale(theme::motion::PRESS_SCALE).key("empty-setup-recheck");
    row().key("empty-setup-waiting").w_full().px(12.0).py(10.0).gap(10.0).center_y().radius(k.radius.md).fill(k.c.text_accent.alpha(if k.dark { 0.14 } else { 0.10 })).child(crate::dither::field(frame, k.c.text_faint, k.c.text_accent)).child(text(words.to_owned()).font(k.ty.caption()).color(k.c.text_base).wrap().grow(1.0).shrink()).child(recheck)
}

fn step1_receipt_inner(s: &UiState, k: &Kit, setup: &Option<PiSetupKind>) -> Option<El> {
    if !s.startup.probed { return None; }
    if setup.is_none() {
        let want = s.project_defaults().coordinator.provider;
        Some(step_receipt_inner(k, "empty-step-1", &theme::CHECK, k.c.success.icon, &format!("{want} CLI ready"), step1_ready_detail(s, k, &want), text("Verified").font(k.ty.text_xsmall).color(k.c.text_faint).nowrap()))
    } else if s.onboarding.cli_step == crate::state::OnboardingCliStep::DeferredOffline {
        let resume = Button::new("Resume setup").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(|s: &mut UiState| s.onboarding.cli_step = crate::state::OnboardingCliStep::Default).build(k).press_scale(theme::motion::PRESS_SCALE).key("empty-setup-resume");
        let detail = "Offline mode. Reconnect before sending messages.".to_owned();
        let detail_el = trunc::end(text(detail.clone()).font(theme::mono(k.ty.caption())).color(k.c.text_muted), detail).grow(1.0).shrink().min_w(0.0);
        Some(step_receipt_inner(k, "empty-step-1", &theme::WARN, k.c.warning.icon, "pi CLI deferred", detail_el, resume))
    } else {
        None
    }
}

fn render_onboarding_step1(s: &UiState, k: &Kit, setup: &Option<PiSetupKind>) -> El {
    if !s.startup.probed {
        let detail = if s.clock > 8.0 { "Still starting. Answer any macOS folder or volume permission prompt." } else { "Looking for pi and checking sign-in…" };
        let weave = crate::dither::field(crate::dither::Field::at(crate::dither::Mode::Thinking).still_frame(), k.c.text_faint, k.c.text_accent);
        return step_receipt_row(k, "empty-setup", &theme::TERMINAL, k.c.text_accent, "Checking setup", detail.to_owned(), weave);
    }
    if let Some(inner) = step1_receipt_inner(s, k, setup) {
        return theme::lifted_card(k).w_full().child(inner);
    }
    let Some(setup) = setup.as_ref() else { return col() };
    match setup {
        PiSetupKind::Missing => {
            let cmd = "brew install pi-coding-agent";
            let head = step_head(k, &theme::TERMINAL, k.c.warning.icon, "empty-setup", "1. Install and sign in to pi", Some(("Required", k.c.warning.icon)), "Loom runs projects through your own signed-in pi CLI. Install pi via Homebrew, then run pi once to sign in.");
            let substeps = col().w_full().gap(5.0).child(step_substep(k, k.c.warning.icon, "Step 1 of 2: Install pi with Homebrew", true)).child(step_substep(k, k.c.text_faint, "Step 2 of 2: Sign in to your provider", false));
            let footer = if s.onboarding.cli_step == crate::state::OnboardingCliStep::WaitingTerminal {
                live_wait_strip(s, k, "Waiting for Terminal… Loom rechecks automatically when you switch back.")
            } else {
                row().w_full().gap(8.0).center_y().flex_wrap().child(step_primary_btn(k, "Install pi in Terminal", Some(&theme::TERMINAL), "empty-setup-run", move |s| crate::cli_install::run_in_terminal(s, cmd))).child(step_copy_btn(k, "Copy command", "empty-setup-copy", cmd.to_owned())).child(spacer()).child(step_recheck_btn(k, ButtonVariant::Ghost))
            };
            theme::lifted_card(k).key("empty-setup").w_full().padding(16.0).gap(12.0).child(head).child(substeps).child(cmd_well(k, "empty-setup-cmd", cmd)).child(footer)
        }
        PiSetupKind::Auth { cmd, version, path, anthropic_auth } => {
            let cmd = *cmd;
            let ver = version.as_deref().filter(|v| !v.is_empty()).map_or_else(|| "pi".to_owned(), |v| format!("pi {v}"));
            let desc = if *anthropic_auth { format!("Loom found {ver} at {path}, but it is not signed in yet. Sign in to a provider in Terminal, then switch back to Loom.") } else { format!("Loom found {ver} at {path}, but it is not signed in yet. Run pi once in Terminal to sign in.") };
            let head = step_head(k, &theme::LOCK, k.c.warning.icon, "empty-setup", "1. Sign in to pi", Some(("Step 2 of 2", k.c.warning.icon)), desc);
            let substeps = col().w_full().gap(5.0).child(step_substep(k, k.c.success.icon, &format!("Step 1 of 2: Installed {ver}"), false)).child(step_substep(k, k.c.warning.icon, "Step 2 of 2: Complete sign-in in Terminal", true));
            let footer = if s.onboarding.cli_step == crate::state::OnboardingCliStep::WaitingTerminal {
                live_wait_strip(s, k, "Waiting for sign-in… switch back to Loom when done.")
            } else {
                row().w_full().gap(8.0).center_y().flex_wrap().child(step_primary_btn(k, "Sign in via Terminal", Some(&theme::TERMINAL), "empty-setup-run", move |s| crate::cli_install::run_in_terminal(s, cmd))).child(step_copy_btn(k, "Copy command", "empty-setup-copy", cmd.to_owned())).child(spacer()).child(step_recheck_btn(k, ButtonVariant::Ghost))
            };
            theme::lifted_card(k).key("empty-setup").w_full().padding(16.0).gap(12.0).child(head).child(substeps).child(cmd_well(k, "empty-setup-cmd", cmd)).child(footer)
        }
        PiSetupKind::Offline => {
            let head = step_head(k, &theme::WIFI_OFF, k.c.danger.icon, "empty-setup", "Offline · cannot reach package registry or provider", None, "Connect to the network or VPN, then retry. You can still set up a local project and add files while offline.");
            let offline_btn = Button::new("Create offline project anyway").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).on_press(|s: &mut UiState| { s.onboarding.cli_step = crate::state::OnboardingCliStep::DeferredOffline; s.toast("Continuing offline. You can reconnect pi anytime."); }).build(k).press_scale(theme::motion::PRESS_SCALE).key("empty-setup-offline");
            theme::lifted_card(k).key("empty-setup").w_full().padding(16.0).gap(12.0).child(head).child(row().w_full().gap(8.0).center_y().flex_wrap().child(step_primary_btn(k, "Retry connection", None, "empty-setup-recheck", |s| s.send(Command::Recheck))).child(offline_btn))
        }
        PiSetupKind::PermissionDenied => {
            let cmd = "brew install pi-coding-agent && pi";
            let head = step_head(k, &theme::LOCK, k.c.danger.icon, "empty-setup", "macOS permission declined", Some(("Blocked", k.c.danger.icon)), "Loom could not open Terminal or read your folder because macOS blocked access. Allow Loom under Privacy & Security, or copy the command manually.");
            theme::lifted_card(k).key("empty-setup").w_full().padding(16.0).gap(12.0).child(head).child(cmd_well(k, "empty-setup-cmd", cmd)).child(row().w_full().gap(8.0).center_y().flex_wrap().child(step_primary_btn(k, "Open Privacy settings", None, "empty-setup-privacy", crate::cli_install::open_privacy_settings)).child(step_copy_btn(k, "Copy command", "empty-setup-copy", cmd.to_owned())).child(spacer()).child(step_recheck_btn(k, ButtonVariant::Ghost)))
        }
        PiSetupKind::Broken { path, why } => {
            let provider = s.project_defaults().coordinator.provider;
            let desc = format!("Found {path} ({why}). Point Loom to a working binary under Loom Settings > Advanced, then recheck.");
            let head = step_head(k, &theme::WARN, k.c.danger.icon, "empty-setup", &format!("{provider} binary is not responding"), Some(("Error", k.c.danger.icon)), desc);
            let open_adv = step_primary_btn(k, "Open Advanced settings", None, "empty-setup-settings", |s| { s.open_loom_settings(); s.set_loom_tab(crate::state::LoomTab::Advanced); });
            theme::lifted_card(k).key("empty-setup").w_full().padding(16.0).gap(12.0).child(head).child(row().w_full().gap(8.0).center_y().child(open_adv).child(spacer()).child(step_recheck_btn(k, ButtonVariant::Outline)))
        }
    }
}

fn step2_is_done(s: &UiState) -> bool {
    use crate::cli_install::LoomctlStatus;
    s.onboarding.loomctl_skipped || !matches!(s.loomctl_status, Some(LoomctlStatus::NotInstalled { .. } | LoomctlStatus::Conflict { .. }))
}

fn step2_receipt_inner(s: &UiState, k: &Kit) -> Option<El> {
    use crate::cli_install::LoomctlStatus;
    let mono_c = theme::mono(k.ty.caption());
    let end_detail = |d: String| trunc::end(text(d.clone()).font(mono_c).color(k.c.text_muted), d).grow(1.0).shrink().min_w(0.0);
    if s.onboarding.loomctl_skipped {
        let btn = Button::new("Set up").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(|s: &mut UiState| s.onboarding.loomctl_skipped = false).build(k).press_scale(theme::motion::PRESS_SCALE).label("Set up loomctl in PATH").key("empty-loomctl-resume");
        return Some(step_receipt_inner(k, "empty-step-2", &theme::CHAIN, k.c.text_muted, "loomctl skipped", end_detail("Install anytime in Loom Settings > General".into()), btn));
    }
    match &s.loomctl_status {
        Some(LoomctlStatus::Installed { link, target }) => {
            let full = format!("{} → {}", link.display(), target.display());
            let shown = trunc::display_path(&link.display().to_string(), &[], &trunc::home(s.harness.fixture));
            let detail_el = trunc::middle(text(shown).font(mono_c).color(k.c.text_muted), full).grow(1.0).shrink().min_w(0.0);
            Some(step_receipt_inner(k, "empty-step-2", &theme::CHECK, k.c.success.icon, "loomctl in PATH", detail_el, text("Installed").font(k.ty.text_xsmall).color(k.c.text_faint).nowrap()))
        }
        Some(st @ (LoomctlStatus::SourceMissing | LoomctlStatus::NoWritableDir)) => Some(step_receipt_inner(k, "empty-step-2", &theme::CHAIN, k.c.text_muted, "loomctl optional", end_detail(st.summary()), text("Skipped").font(k.ty.text_xsmall).color(k.c.text_faint).nowrap())),
        None => Some(step_receipt_inner(k, "empty-step-2", &theme::CHAIN, k.c.text_muted, "loomctl optional", end_detail("Install anytime in Loom Settings > General".into()), text("Optional").font(k.ty.text_xsmall).color(k.c.text_faint).nowrap())),
        _ => None,
    }
}

fn render_onboarding_step2(s: &UiState, k: &Kit, step1_done: bool) -> El {
    use crate::cli_install::LoomctlStatus;
    if !step1_done {
        return step_pending_row(k, "empty-step-2-pending", "2. Install loomctl in PATH (optional · one click)");
    }
    if let Some(inner) = step2_receipt_inner(s, k) {
        return theme::lifted_card(k).w_full().child(inner);
    }
    match &s.loomctl_status {
        Some(LoomctlStatus::Conflict { existing, points_to }) => {
            let manual = crate::cli_install::loomctl_manual_cmd(s.harness.fixture);
            let note = match points_to {
                Some(t) => format!("{} already points to {}. Loom will never overwrite an existing tool.", existing.display(), t.display()),
                None => format!("{} already exists. Loom will never overwrite an existing tool.", existing.display()),
            };
            let head = step_head(k, &theme::WARN, k.c.warning.icon, "empty-loomctl", "2. Another loomctl is already installed", Some(("Conflict", k.c.warning.icon)), note);
            let keep = step_primary_btn(k, "Keep existing & continue", None, "empty-loomctl-skip", |s| { s.onboarding.loomctl_skipped = true; s.toast("Kept existing loomctl"); });
            theme::lifted_card(k).key("empty-step-2").w_full().padding(16.0).gap(12.0).child(head).child(cmd_well(k, "empty-loomctl-cmd", &manual)).child(row().w_full().gap(8.0).center_y().flex_wrap().child(keep).child(step_copy_btn(k, "Copy ~/.local/bin command", "empty-loomctl-copy", manual)))
        }
        Some(LoomctlStatus::NotInstalled { dest, fallback }) => {
            let desc = if *fallback { format!("/opt/homebrew/bin is not writable. Creates a symlink at {} so you and your agents can drive Loom from any terminal. Never overwrites existing tools.", dest.display()) } else { format!("Creates a symlink at {} so you and your agents can drive Loom from any terminal. Never overwrites existing tools.", dest.display()) };
            let head = step_head(k, &theme::CHAIN, k.c.text_accent, "empty-loomctl", "2. Install loomctl in PATH", Some(("Optional", k.c.text_muted)), desc);
            let install = step_primary_btn(k, "Install in PATH", None, "empty-loomctl-install", crate::cli_install::install_for_ui);
            let skip = Button::new("Skip for now").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).on_press(|s: &mut UiState| s.onboarding.loomctl_skipped = true).build(k).press_scale(theme::motion::PRESS_SCALE).key("empty-loomctl-skip");
            theme::lifted_card(k).key("empty-step-2").w_full().padding(16.0).gap(12.0).child(head).child(row().w_full().gap(8.0).center_y().child(install).child(skip))
        }
        _ => step_pending_row(k, "empty-step-2-pending", "2. Install loomctl in PATH (optional · one click)"),
    }
}

fn create_inline_project(s: &mut UiState) {
    let name = s.new_project.name.text.trim().to_owned();
    if name.is_empty() {
        s.new_project.error = "Give the project a name.".into();
        return;
    }
    let np = std::mem::replace(&mut s.new_project, crate::state::NewProject { explore: true, ..crate::state::NewProject::default() });
    let git_cache = std::mem::take(&mut s.onboarding.repo_git);
    let (mut repos, mut files) = (Vec::new(), np.files);
    for p in np.repos {
        if git_cache.get(&p).and_then(|b| b.as_ref()).is_some() { repos.push(p); } else if !files.contains(&p) { files.push(p); }
    }
    s.startup.create_phase = crate::state::CreatePhase::Creating;
    s.send(Command::CreateProject { name, goal: np.goal.text.trim().to_owned(), repos, files, explore: np.explore });
}

fn render_onboarding_step3(s: &UiState, k: &Kit, active: bool) -> El {
    if !active {
        return step_pending_row(k, "empty-step-3-pending", "3. Create your first project");
    }
    let np = &s.new_project;
    let head = step_head(k, &theme::FOLDER, k.c.text_accent, "empty-step-3", "3. Create your first project", None, "A project is one long-running Coordinator conversation with optional git repositories and readable library files.");
    let name = Field::new().label("Project name").control(TextInput::new(&np.name).label("Project name").placeholder("Checkout redesign").width(None).invalid(!np.error.is_empty()).on_edit(|s: &mut UiState| &mut s.new_project.name).on_change(|s: &mut UiState, _: &mut Tx| s.new_project.error.clear()).on_submit(|s: &mut UiState, _: &mut Tx| create_inline_project(s)).build(k).key("empty-np-name"));
    let name_field = if np.error.is_empty() { name } else { name.suffix(np.error.clone()) }.build(k);
    let goal_field = Field::new().label("What do you want to work on? (optional)").control(TextArea::new(&np.goal).label("Project goal").placeholder("One or two sentences the Coordinator keeps in mind for every thread.").width(None).auto_grow(2, 4).on_edit(|s: &mut UiState| &mut s.new_project.goal).build(k).key("empty-np-goal")).build(k);

    let pick = |label: &str, a11y: &str, key: &str, kind: u8| {
        Button::new(label)
            .variant(ButtonVariant::Outline)
            .control_size(ControlSize::Small)
            .icon(&theme::PLUS)
            .on_press(move |_: &mut UiState, tx: &mut Tx| match kind {
                0 => tx.open_folder(FileDialogOptions { title: "Add a repository".into(), ..Default::default() }, |s: &mut UiState, r, _| {
                    if let Ok(Some(p)) = r {
                        crate::cli_install::inspect_new_project_repo(s, &p);
                        if !s.new_project.repos.contains(&p) { s.new_project.repos.push(p); }
                    }
                }),
                1 => tx.open_files(FileDialogOptions { title: "Add files".into(), ..Default::default() }, |s: &mut UiState, r, _| { if let Ok(Some(ps)) = r { s.new_project.files.extend(ps); } }),
                _ => tx.open_folder(FileDialogOptions { title: "Add a folder".into(), ..Default::default() }, |s: &mut UiState, r, _| { if let Ok(Some(p)) = r { s.new_project.files.push(p); } }),
            })
            .build(k).label(a11y.to_owned()).press_scale(theme::motion::PRESS_SCALE).key(key.to_owned())
    };
    let mut context = col().w_full().gap(8.0).child(text("Repositories and files (optional)").font(theme::field_label(k)).color(k.c.text_base)).child(row().gap(6.0).flex_wrap().child(pick("Repository", "Add repository", "empty-np-add-repo", 0)).child(pick("Files", "Add files", "empty-np-add-files", 1)).child(pick("Folder", "Add folder", "empty-np-add-folder", 2)));
    let roots: Vec<trunc::Root> = np.repos.iter().map(|p| trunc::Root::new(p.display().to_string(), (np.repos.len() > 1).then(|| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()))).collect();
    let home = trunc::home(s.harness.fixture);
    let mut has_git = false;
    for (i, p) in np.repos.iter().enumerate() {
        let (full, shown) = (p.display().to_string(), trunc::display_path(&p.display().to_string(), &[], &home));
        let branch = s.onboarding.repo_git.get(p).and_then(|b| b.as_deref());
        let is_git = branch.is_some();
        has_git |= is_git;
        let kind_label = if is_git { "Repository" } else { "Folder" };
        let meta = match branch {
            Some(b) => text(b.to_owned()).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_accent).nowrap(),
            None => text("Not a git repo").font(k.ty.text_xsmall).color(k.c.text_faint).nowrap(),
        };
        let rm = theme::icon_button(k, &rune_kit::glyphs::CLOSE, format!("Remove repository {shown}")).row().on_press(move |s: &mut UiState| { let r = s.new_project.repos.remove(i); s.onboarding.repo_git.remove(&r); }).build().key(format!("empty-np-repo:{i}:rm"));
        context = context.child(row().key(format!("empty-np-repo:{i}")).w_full().min_w(0.0).h(34.0).pl(6.0).pr(1.0).gap(8.0).center_y().radius(k.radius.md).fill(if k.dark { k.c.layer_03 } else { k.c.layer_01 }).border(1.0, k.c.border_weak).role("group").label(format!("{kind_label}: {full}")).child(theme::pill(k, kind_label, k.c.text_muted)).child(trunc::middle(text(shown.clone()).key(format!("empty-np-repo:{i}:path")).font(k.ty.mono).color(k.c.text_base), full).grow(1.0).shrink()).child(meta).child(rm));
        if !is_git {
            context = context.child(row().key(format!("empty-np-repo:{i}:caution")).w_full().gap(6.0).center_y().child(rune::icon(&theme::WARN, 13.0).color(k.c.warning.icon).a11y_hidden()).child(text("Added as readable files. Code threads need a git repository for isolated worktrees.").font(k.ty.text_xsmall).color(k.c.text_muted).wrap().grow(1.0).shrink()));
        }
    }
    for (i, p) in np.files.iter().enumerate() {
        let (full, shown) = (p.display().to_string(), trunc::display_path(&p.display().to_string(), &roots, &home));
        let rm = theme::icon_button(k, &rune_kit::glyphs::CLOSE, format!("Remove file {shown}")).row().on_press(move |s: &mut UiState| drop(s.new_project.files.remove(i))).build().key(format!("empty-np-file:{i}:rm"));
        context = context.child(row().key(format!("empty-np-file:{i}")).w_full().min_w(0.0).h(34.0).pl(6.0).pr(1.0).gap(8.0).center_y().radius(k.radius.md).fill(if k.dark { k.c.layer_03 } else { k.c.layer_01 }).border(1.0, k.c.border_weak).role("group").label(format!("File: {full}")).child(theme::pill(k, "File", k.c.text_muted)).child(trunc::middle(text(shown.clone()).key(format!("empty-np-file:{i}:path")).font(k.ty.mono).color(k.c.text_base), full).grow(1.0).shrink()).child(rm));
    }
    if has_git {
        let helper = "Suggestions only. Nothing starts until you say so.";
        let explore = Checkbox::new(np.explore).label("Look at the repository and suggest starting threads").on_toggle(|s: &mut UiState| s.new_project.explore = !s.new_project.explore).build(k).key("empty-np-explore").description(helper);
        context = context.child(col().w_full().pt(2.0).gap(0.0).child(explore).child(text(helper).font(k.ty.caption()).color(k.c.text_muted).wrap().w_full().pl(28.0).a11y_hidden()));
    }
    let disclosure = text("Projects, threads, and memory stay on this Mac. Prompts and project text are sent to the model provider through your own signed-in CLI.").key("empty-np-disclosure").font(k.ty.text_xsmall).color(k.c.text_faint).wrap();
    let empty_name = np.name.text.trim().is_empty();
    let create_btn = Button::new("Create first project").variant(if empty_name { ButtonVariant::Outline } else { ButtonVariant::Contrast }).control_size(ControlSize::Regular).disabled(empty_name).help(if empty_name { "Enter a project name to create your first project" } else { "Create your first project" }).on_press(create_inline_project).build(k).press_scale(theme::motion::PRESS_SCALE).key("empty-new");
    theme::lifted_card(k).key("empty-step-3").w_full().padding(12.0).gap(8.0).child(head).child(name_field).child(goal_field).child(context).child(disclosure).child(row().w_full().center_y().child(spacer()).child(create_btn))
}

fn empty(s: &UiState, k: &Kit) -> El {
    let setup = classify_pi_setup(s);
    let step1_ready = s.startup.probed && setup.is_none();
    let step1_done = step1_ready || (s.startup.probed && s.onboarding.cli_step == crate::state::OnboardingCliStep::DeferredOffline);
    let step2_done = step1_done && step2_is_done(s);
    let done_count = usize::from(step1_ready) + usize::from(step2_done);
    let hero = col().key("empty-hero").w_full().items_center().gap(4.0).child(crate::dither::loom_illustration(104.0, 40.0, k.c.text_muted).key("empty-art")).child(theme::hero_heading(k, "Welcome to Loom")).child(text("One quiet conversation per project, with threads woven out of sight on this Mac.").font(k.ty.body).color(k.c.text_muted).wrap().max_w(360.0).align(rune::Align::Center));
    let progress = row().key("empty-progress").w_full().px(2.0).center_y().child(text("First-run setup").font(k.ty.caption()).color(k.c.text_faint)).child(spacer()).child(theme::tech(k, format!("{done_count} of 3 ready")).color(k.c.text_faint));
    let mut checklist = col().key("empty-checklist").w_full().max_w(560.0).gap(10.0).child(hero).child(progress);
    if !s.startup.probed {
        checklist = checklist.child(render_onboarding_step1(s, k, &setup));
    } else if let (Some(r1), Some(r2)) = (step1_receipt_inner(s, k, &setup), step2_receipt_inner(s, k)) {
        // F-04: Compact settled Steps 1–2 into one divided receipt card so Step 3 CTA and the
        // Interactive feature tour button both sit comfortably above the fold at 1280×800.
        let summary = theme::lifted_card(k).key("empty-steps-summary").w_full().child(r1).child(rune::hairline(k.c.border_weak)).child(r2);
        checklist = checklist.child(summary).child(theme::motion::appear(render_onboarding_step3(s, k, step2_done), theme::motion::CARD));
    } else {
        checklist = checklist
            .child(render_onboarding_step1(s, k, &setup))
            .child(theme::motion::appear(render_onboarding_step2(s, k, step1_done), theme::motion::CARD))
            .child(theme::motion::appear(render_onboarding_step3(s, k, step2_done), theme::motion::CARD));
    }
    let inner = col().w_full().items_center().gap(10.0).px(24.0).pt(12.0).pb(16.0).child(checklist).child(super::tour::start_button(k, "empty-tour"));
    let scroll = col().key("empty").w_full().h_full().min_h(0.0).scroll(ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).child(inner);
    k.scroll_bar(scroll)
}

fn welcome(s: &UiState, p: &Project, k: &Kit) -> El {
    let mut c = col().key("conv-welcome").w_full().gap(8.0).py(24.0);
    let threads = s.view().map(|v| v.threads.as_slice()).unwrap_or(&[]);
    let named_home = s.named_home.as_deref() == Some(p.slug.as_str());
    // The toolbar already names the project. The name shows here only for the first project ever
    // made: it materialises through a dither veil, once, and stays on that home.
    if named_home {
        let mut name = row().key("conv-welcome-name").child(theme::hero_heading(k, p.name.clone()));
        if let Some((_, start)) = s.materialize.as_ref().filter(|(slug, _)| *slug == p.slug) {
            let t = (((s.clock - start) / theme::motion::MATERIALIZE) as f32).clamp(0.0, 1.0);
            // Ease-out: the name is mostly there early and the last dots clear slowly.
            let cover = (1.0 - t).powi(2);
            name = name.child(crate::dither::veil(cover, k.c.bg_base, k.c.text_accent).key("conv-welcome-veil").pin(Some(-2.0), Some(-2.0), Some(-2.0), Some(-2.0)));
        }
        c = c.child(name);
    }
    if !p.goal.is_empty() {
        c = c.child(if threads.is_empty() && !named_home { theme::hero_heading(k, p.goal.clone()).key("conv-welcome-goal").wrap() } else { text(p.goal.clone()).key("conv-welcome-goal").font(k.ty.body).color(k.c.text_base).wrap() });
    }
    // Reactive Fresh Home Strand panel: loose ideation filaments that pull taut as you type your
    // first message into the composer (zero idle redraws).
    if threads.is_empty() {
        let tension = (s.draft.text.trim().chars().count() as f32 / 24.0).clamp(0.0, 1.0);
        c = c.child(crate::scope::fresh_home_scope(tension, k).mt(8.0));
    }
    // How Loom works, the first time. Once threads exist the queue says where they stand; this
    // line says it only while the queue is out of sight.
    if threads.is_empty() {
        c = c.child(how_it_works(k).mt(12.0));
    } else if !s.queue_visible() {
        c = c.child(standing(k, threads).mt(2.0));
    }
    let repo = p.repos.first().map(|r| r.name.as_str());
    let prompts = starter_prompts(!threads.is_empty(), &p.goal, repo);
    if !prompts.is_empty() {
        let heading = if threads.is_empty() { "Ways to start" } else { "Ask the coordinator" };
        let mut card = theme::lifted_card(k).key("conv-starters").mt(14.0).role("list").label(heading);
        card = card.child(row().w_full().px(14.0).pt(10.0).pb(4.0).child(text(heading).font(k.ty.text_xsmall_medium).color(k.c.text_faint)));
        for (i, (title, prompt)) in prompts.into_iter().enumerate() {
            let fill = prompt.clone();
            card = card.child(
                k.interactive(row().key(format!("conv-starter:{i}")).w_full().mx(4.0).px(10.0).py(7.0).gap(8.0).radius(k.radius.md).center_y().hover_group().role("button").label(title.clone()).help("Put this in the message box. Nothing is sent until you press Send.").focusable(true).child(trunc::end(text(title.clone()).font(k.ty.ui).color(k.c.text_base), title).grow(1.0).shrink()).child(rune::icon(&theme::CHEVRON, 12.0).color(k.c.text_faint).group_color(k.c.text_base).a11y_hidden()))
                    .press_scale(theme::motion::PRESS_SCALE)
                    .on_press(move |s: &mut UiState, tx: &mut Tx| {
                        s.draft = rune::TextEdit::new(fill.clone());
                        tx.focus("composer-input", false);
                    }),
            );
        }
        c = c.child(card.child(rune::el().h(6.0)));
    }
    if threads.is_empty() && !p.is_tour {
        c = c.child(row().w_full().mt(10.0).child(super::tour::start_button(k, "welcome-tour")));
    }
    c
}

/// The three steps of how a project runs, each a drawn icon over its words, centred in its third,
/// with a chevron halfway between: shown until the first thread.
fn how_it_works(k: &Kit) -> El {
    let step = |key: &str, icon: &'static rune::Icon, words: &str| {
        col().key(format!("conv-how:{key}")).grow(1.0).w(0.0).min_w(0.0).gap(8.0).items_center().child(rune::icon(icon, 16.0).color(k.c.text_muted).a11y_hidden()).child(text(words.to_owned()).font(k.ty.caption()).color(k.c.text_muted).wrap().align(rune::Align::Center).w_full())
    };
    let between = || col().w(14.0).child(rune::icon(&theme::CHEVRON, 14.0).color(k.c.text_faint).a11y_hidden());
    row()
        .key("conv-how")
        .w_full()
        .items_start()
        .role("list")
        .label("How Loom works: say what done looks like. The coordinator starts threads. You step in only when needed.")
        .child(step("say", &theme::ANNOTATE, "Say what done looks like"))
        .child(between())
        .child(step("threads", &theme::THREAD, "The coordinator starts threads"))
        .child(between())
        .child(step("asks", &theme::ASK, "You step in only when needed"))
}

/// "4 threads · 1 waiting on you · 1 failed · 2 working": counts in Tech, state words as the
/// app says them, only what is there.
fn standing(k: &Kit, threads: &[ThreadMeta]) -> El {
    let count = |f: &dyn Fn(DisplayState) -> bool| threads.iter().filter(|t| f(t.display_state())).count();
    let waiting = count(&|d| matches!(d, DisplayState::WaitingOnYou | DisplayState::ParkedOnLimit { manual: true }));
    let failed = count(&|d| d == DisplayState::Failed);
    let ready = count(&|d| d == DisplayState::ReadyForReview);
    let working = count(&|d| matches!(d, DisplayState::Working | DisplayState::Merging | DisplayState::Queued));
    let mut parts: Vec<(usize, &str, rune::Color)> = vec![(threads.len(), if threads.len() == 1 { "thread" } else { "threads" }, k.c.text_muted)];
    // "In progress" is the queue's own word for working, merging and queued together.
    for (n, words, ink) in [(waiting, "waiting on you", theme::state_color(k, DisplayState::WaitingOnYou)), (failed, "failed", theme::state_color(k, DisplayState::Failed)), (ready, "ready for review", theme::state_color(k, DisplayState::ReadyForReview)), (working, "in progress", k.c.text_accent)] {
        if n > 0 {
            parts.push((n, words, ink));
        }
    }
    let said = parts.iter().map(|(n, w, _)| format!("{n} {w}")).collect::<Vec<_>>().join(" · ");
    let mut r = row().key("conv-standing").gap(4.0).center_y().role("text").label(said);
    for (i, (n, words, ink)) in parts.into_iter().enumerate() {
        if i > 0 {
            r = r.child(theme::faint(k, "·").a11y_hidden());
        }
        r = r.child(theme::tech(k, loom_core::words::number(n)).color(ink).a11y_hidden()).child(text(words).font(k.ty.caption()).color(ink).a11y_hidden());
    }
    r
}

/// Ways to start a fresh conversation: a title and the message it puts in the composer. The goal
/// decides which show; its words never go into a prompt. When both goal and repository are blank,
/// falls back to general starters so Fresh Home is never a dead end.
pub fn starter_prompts(has_threads: bool, goal: &str, repo: Option<&str>) -> Vec<(String, String)> {
    let p = |t: &str, m: &str| (t.to_owned(), m.to_owned());
    if has_threads {
        return vec![
            p("Where do things stand?", "Where do things stand?"),
            p("What is waiting on me, and what does each thread need?", "What is waiting on me, and what does each thread need from me?"),
            p("Plan the next steps", "What should we do next? Suggest threads, but don't start any."),
        ];
    }
    let mut out = Vec::new();
    if !goal.trim().is_empty() {
        out.push(p("Break the goal into threads", "Break this goal into threads. Suggest them, but don't start any."));
        out.push(p("What should we decide before any work starts?", "What do we need to decide before any work starts?"));
    }
    if let Some(r) = repo.filter(|r| !r.trim().is_empty()) {
        out.push((format!("Read {r} and suggest next steps"), format!("Read {r} and suggest the next steps toward the goal.")));
        out.push((format!("Check that {r} builds and runs"), format!("Start a thread that checks {r} builds and runs, and reports what it finds.")));
    }
    if out.is_empty() {
        out.push(p("Plan a new feature or investigation", "Help me break down what I want to build into a short plan and suggested threads."));
        out.push(p("Explore a topic and write a brief", "Start a research thread to investigate a question and save a summary to the project library."));
        out.push(p("Draft project instructions", "Ask me three quick questions so we can set a clear goal for this project."));
    }
    out
}

fn is_catch_up(e: &ConvEntry) -> bool { matches!(&e.body, ConvBody::Coordinator { event, .. } if event == "catch_up") }

pub const AWAY_CAP: usize = 5;
pub const AWAY_FOLDED_HEIGHT: f32 = 32.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum AwayBucket { NeedsYou, Failed, Ready, Done }

#[derive(Clone, Debug)]
pub(crate) struct AwayItem { pub tid: String, pub bucket: AwayBucket, pub lead: &'static str, pub title: String, pub fact: String, pub seq: usize }

pub(crate) fn away_summary_data(s: &UiState, v: &crate::state::ProjectView, idx: usize) -> (Vec<AwayItem>, Option<i64>) {
    let e = &v.conv[idx];
    let (mut prev_ts, mut start) = (None, 0);
    for j in (0..idx).rev() {
        if matches!(v.conv[j].body, ConvBody::User { .. } | ConvBody::Local { .. } | ConvBody::Coordinator { .. }) {
            prev_ts = Some(v.conv[j].ts);
            start = j + 1;
            break;
        }
    }
    let away_secs = prev_ts.and_then(|pts| (pts > 0 && e.ts.saturating_sub(pts) >= 60).then_some(e.ts - pts));
    let mut by_tid: Vec<AwayItem> = Vec::new();
    for (seq, row) in v.conv[start..idx].iter().enumerate() {
        let Some(o) = outcome_of(row) else { continue };
        let (bucket, lead) = match o.status {
            OutcomeStatus::Waiting => (AwayBucket::NeedsYou, "Waiting on you"),
            OutcomeStatus::Parked => (AwayBucket::NeedsYou, "Parked on limit"),
            OutcomeStatus::Failed => (AwayBucket::Failed, "Failed"),
            OutcomeStatus::Ready => (AwayBucket::Ready, "Ready for review"),
            OutcomeStatus::Done => (AwayBucket::Done, "Done"),
            OutcomeStatus::Stopped => (AwayBucket::Done, "Stopped"),
        };
        let title = s.thread(&o.thread).map_or_else(|| if o.title.is_empty() { "A removed thread".to_owned() } else { o.title.clone() }, |t| t.title.clone());
        let item = AwayItem { tid: o.thread.clone(), bucket, lead, title, fact: o.text.clone(), seq };
        if let Some(slot) = by_tid.iter_mut().find(|x| x.tid == o.thread) { *slot = item; } else { by_tid.push(item); }
    }
    // Include active mid-turn blockers (permission/stall/autopilot) on the newest catch_up turn.
    if !v.conv[idx + 1..].iter().any(|x| matches!(x.body, ConvBody::User { .. } | ConvBody::Local { .. } | ConvBody::Coordinator { .. })) {
        let project_ap = s.project().is_some_and(|p| s.effective(p).autopilot);
        for (k_i, t) in v.threads.iter().enumerate() {
            if by_tid.iter().any(|x| x.tid == t.id) { continue; }
            let live = if super::model_deck::autopilot_needs_human(project_ap, t) {
                Some((AwayBucket::NeedsYou, "Auto-pilot paused", t.autopilot_state.reason.clone().unwrap_or_else(|| "Auto-pilot paused".into())))
            } else if let Some(st) = v.stalls.get(&t.id) {
                Some((AwayBucket::NeedsYou, st.label(), st.sentence().to_owned()))
            } else {
                match t.display_state() {
                    DisplayState::WaitingOnYou => Some((AwayBucket::NeedsYou, "Waiting on you", t.reason_words().into_owned())),
                    DisplayState::ParkedOnLimit { manual: true } => Some((AwayBucket::NeedsYou, "Parked on limit", t.reason().into_owned())),
                    DisplayState::Failed => Some((AwayBucket::Failed, "Failed", t.reason().into_owned())),
                    DisplayState::ReadyForReview
                    | DisplayState::ParkedOnLimit { manual: false }
                    | DisplayState::Working
                    | DisplayState::Queued
                    | DisplayState::Merging
                    | DisplayState::Stopped
                    | DisplayState::Done => None,
                }
            };
            if let Some((bucket, lead, fact)) = live {
                by_tid.push(AwayItem { tid: t.id.clone(), bucket, lead, title: t.title.clone(), fact, seq: v.conv.len() + k_i + 1 });
            }
        }
    }
    by_tid.sort_by(|a, b| a.bucket.cmp(&b.bucket).then_with(|| b.seq.cmp(&a.seq)));
    (by_tid, away_secs)
}

fn away_bucket_ink(k: &Kit, b: AwayBucket) -> rune::Color {
    match b {
        AwayBucket::NeedsYou => theme::state_color(k, DisplayState::WaitingOnYou),
        AwayBucket::Failed => theme::state_color(k, DisplayState::Failed),
        AwayBucket::Ready => theme::state_color(k, DisplayState::ReadyForReview),
        AwayBucket::Done => k.c.text_muted,
    }
}

fn away_summary_folded(k: &Kit, slug: &str, key: String, n: u64, clock: String, away_secs: Option<i64>, counts: [usize; 4]) -> El {
    let [n_needs, n_failed, n_ready, n_done] = counts;
    let dot_ink = if n_needs > 0 { away_bucket_ink(k, AwayBucket::NeedsYou) } else if n_failed > 0 { away_bucket_ink(k, AwayBucket::Failed) } else if n_ready > 0 { away_bucket_ink(k, AwayBucket::Ready) } else { k.c.text_faint };
    let mut parts = vec![away_secs.map_or(clock, loom_core::stall::format_duration)];
    for (c, lbl) in [(n_needs, "needs you"), (n_failed, "failed"), (n_ready, "ready"), (n_done, "done")] {
        if c > 0 { parts.push(format!("{} {lbl}", words::number(c))); }
    }
    let (summary, sl) = (parts.join(" · "), slug.to_owned());
    let show = Button::new("Show").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).help("Expand away summary").on_press(move |s: &mut UiState| s.set_away_folded(&sl, n, false)).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("away-summary:{n}:show"));
    let divider = theme::lifted_card(k).key(format!("away-summary:{n}")).h(AWAY_FOLDED_HEIGHT).px(12.0).justify_center().role("region").label(format!("Folded away summary · {summary}")).child(
        row().key(format!("away-summary:{n}:folded")).w_full().gap(8.0).center_y().child(theme::dot(dot_ink).a11y_hidden()).child(text("While you were away").font(k.ty.text_xsmall_medium).color(k.c.text_muted).nowrap()).child(trunc::end(theme::tech(k, summary.clone()), summary).grow(1.0).shrink().min_w(0.0)).child(show),
    );
    col().key(key).w_full().child(divider)
}

fn away_summary_rows(s: &UiState, k: &Kit, slug: &str, n: u64, items: &[AwayItem]) -> El {
    let expanded = s.away_expanded.contains(&(slug.to_owned(), n));
    let shown_len = if expanded { items.len() } else { items.len().min(AWAY_CAP) };
    let mut rows_col = col().key(format!("away-summary:{n}:rows")).w_full().gap(4.0).role("list").label("Away updates");
    for (i, item) in items[..shown_len].iter().enumerate() {
        let (ink, in_rail, tid_press) = (away_bucket_ink(k, item.bucket), super::queue::is_in_needs_you(s, &item.tid), item.tid.clone());
        let (cta, cta_ink) = if in_rail { ("Triage in rail →", k.c.text_accent) } else if item.bucket == AwayBucket::NeedsYou { ("Triaged ✓", k.c.text_faint) } else { ("Open thread →", k.c.text_faint) };
        let said_row = if item.fact.is_empty() { format!("{} · {} · {cta}", item.lead, item.title) } else { format!("{} · {} · {} · {cta}", item.lead, item.title, item.fact) };
        let mut r = row().key(format!("away-summary:{n}:row:{i}")).w_full().h(28.0).px(8.0).gap(8.0).center_y().radius(k.radius.md).role("button").label(said_row.clone()).help(trunc::thread_help(&said_row, &item.tid)).focusable(true).on_press(move |s: &mut UiState, tx: &mut Tx| {
            if super::queue::is_in_needs_you(s, &tid_press) { super::queue::focus_card(s, tx, &tid_press); } else { tx.instant(); s.open_thread(&tid_press); }
        }).child(theme::dot(ink).a11y_hidden()).child(text(item.lead).font(k.ty.text_xsmall_medium).color(ink).nowrap()).child(trunc::thread_title(text(item.title.clone()).font(k.ty.text_xsmall_medium).color(k.c.text_base), trunc::Mode::End(1), &item.title, &item.tid).shrink().min_w(0.0).max_w(theme::COLUMN * 0.38));
        r = if item.fact.is_empty() { r.child(spacer()) } else { r.child(trunc::end(text(item.fact.clone()).font(k.ty.text_xsmall).color(k.c.text_muted), item.fact.clone()).grow(1.0).shrink().min_w(0.0)) };
        rows_col = rows_col.child(k.interactive(r.child(text(cta).font(k.ty.text_xsmall_medium).color(cta_ink).nowrap())));
    }
    if items.len() > AWAY_CAP {
        let (lbl, exp_key) = (if expanded { "Show top 5 only".to_owned() } else { format!("+{} more updates", words::number(items.len() - shown_len)) }, (slug.to_owned(), n));
        let more_btn = Button::new(lbl).variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).help(if expanded { "Collapse back to the top 5 updates" } else { "Show all updates from while you were away" }).on_press(move |s: &mut UiState| { if !s.away_expanded.remove(&exp_key) { s.away_expanded.insert(exp_key.clone()); } }).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("away-summary:{n}:more"));
        rows_col = rows_col.child(row().w_full().pt(2.0).px(4.0).center_y().child(more_btn).child(spacer()).child(theme::tech(k, format!("{} total while away", words::number(items.len()))).nowrap()));
    }
    rows_col
}

/// Away Summary card for `ConvBody::Coordinator { event: "catch_up", .. }`.
#[expect(clippy::too_many_arguments, reason = "card renders from independent conversation, prose, and project inputs")]
fn away_summary_card(s: &UiState, k: &Kit, r: theme::Rhythm, slug: &str, v: &crate::state::ProjectView, idx: usize, weight: Weight, links: &crate::prose::Links, target: &super::openui::ActionTarget) -> El {
    let e = &v.conv[idx];
    let (n, key) = (e.n, format!("entry:{}", e.n));
    let (said, ui) = if let ConvBody::Coordinator { text, ui, .. } = &e.body { (text.as_str(), ui.as_slice()) } else { ("", &[][..]) };
    let (items, away_secs) = away_summary_data(s, v, idx);
    let clock = loom_core::clock::format_clock(e.ts);
    let meta = away_secs.map_or_else(|| clock.clone(), |secs| format!("Away {} · {clock}", loom_core::stall::format_duration(secs)));
    let cnt = |b: AwayBucket| items.iter().filter(|x| x.bucket == b).count();
    let (n_needs, n_failed, n_ready, n_done) = (cnt(AwayBucket::NeedsYou), cnt(AwayBucket::Failed), cnt(AwayBucket::Ready), cnt(AwayBucket::Done));
    if s.is_away_folded(slug, n) {
        return away_summary_folded(k, slug, key, n, clock, away_secs, [n_needs, n_failed, n_ready, n_done]);
    }
    let prose_el = (!said.trim().is_empty() || !ui.is_empty()).then(|| {
        let cards = s.genui_cards.snapshot(&crate::genui::entry_key_for(&target.scope_key(), &key), weight == Weight::Quiet);
        let prose = crate::prose::markdown_with_cards(k, &loom_core::model::with_card_text(said, ui), &key, Wrap::Anywhere, Body::Settled, weight, links, target, cards);
        col().w_full().pt(8.0).border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak).child(crate::prose::citable(prose, Target::Coordinator, key.clone()))
    });
    if items.is_empty() {
        let working = v.threads.iter().filter(|t| matches!(t.display_state(), DisplayState::Working | DisplayState::Merging | DisplayState::Queued)).count();
        let quiet_meta = if working > 0 { format!("{meta} · {} working", words::number(working)) } else { meta };
        let head = row().w_full().gap(10.0).center_y().child(theme::state_tile(k, &theme::CLOCK, k.c.text_muted).key(format!("away-summary:{n}:tile"))).child(
            col().grow(1.0).shrink().min_w(0.0).gap(1.0).child(text("All quiet while you were away").font(k.ty.ui_medium).color(k.c.text_base).nowrap()).child(trunc::end(theme::tech(k, quiet_meta.clone()).key(format!("away-summary:{n}:meta")), quiet_meta)),
        ).child(theme::tech(k, "Nothing needs you").nowrap());
        return col().key(key).w_full().child(theme::conv_card(k, r).key(format!("away-summary:{n}")).px(r.card_px).py(r.card_py).gap(8.0).role("region").label("All quiet while you were away").child(head).children(prose_el));
    }
    let (tile_icon, tile_ink) = if n_needs > 0 { (&theme::CLOCK, away_bucket_ink(k, AwayBucket::NeedsYou)) } else if n_failed > 0 { (&theme::WARN, away_bucket_ink(k, AwayBucket::Failed)) } else if n_ready > 0 { (&theme::CHECK, away_bucket_ink(k, AwayBucket::Ready)) } else { (&theme::CLOCK, k.c.text_muted) };
    let mut counts = row().key(format!("away-summary:{n}:counts")).w_full().gap(6.0).flex_wrap().center_y();
    let mut first_count = true;
    for (c, lbl, b) in [(n_needs, "needs you", AwayBucket::NeedsYou), (n_failed, "failed", AwayBucket::Failed), (n_ready, "ready for review", AwayBucket::Ready), (n_done, "done", AwayBucket::Done)] {
        if c == 0 { continue; }
        if !first_count { counts = counts.child(theme::faint(k, "·").a11y_hidden()); }
        first_count = false;
        let ink = away_bucket_ink(k, b);
        counts = counts.child(row().gap(4.0).center_y().child(theme::tech(k, words::number(c)).color(ink).nowrap()).child(text(lbl).font(k.ty.text_xsmall_medium).color(ink).nowrap()));
    }
    let sl_fold = slug.to_owned();
    let got_it = Button::new("Got it").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).help("Fold summary into a quiet divider").on_press(move |s: &mut UiState| s.set_away_folded(&sl_fold, n, true)).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("away-summary:{n}:fold"));
    let head = row().w_full().gap(10.0).items_start().child(theme::state_tile(k, tile_icon, tile_ink).key(format!("away-summary:{n}:tile"))).child(
        col().grow(1.0).shrink().min_w(0.0).gap(4.0).child(row().w_full().gap(8.0).flex_wrap().center_y().child(text("While you were away").font(k.ty.ui_medium).color(k.c.text_base).nowrap()).child(theme::tech(k, meta).key(format!("away-summary:{n}:meta")).nowrap())).child(counts),
    ).child(got_it);
    let rows_col = away_summary_rows(s, k, slug, n, &items);
    col().key(key).w_full().child(theme::conv_card(k, r).key(format!("away-summary:{n}")).px(r.card_px).py(r.card_py).gap(10.0).role("region").label("While you were away summary card").child(head).child(rows_col).children(prose_el))
}

/// What to call a coordinator reply that no message of the user's asked for (a thread report, a
/// catch-up, a schedule), or `None` for a reply to the user. An entry written before replies
/// recorded their event is a report when it follows another reply.
fn report_label(event: &str, after_reply: bool) -> Option<&'static str> {
    match event {
        "thread_reports" => Some("Thread report"),
        "catch_up" => Some("While you were away"),
        "schedule_fired" => Some("Scheduled"),
        "watcher_matched" => Some("Watcher"),
        "" if after_reply => Some("Update"),
        _ => None,
    }
}

/// The outcome line an entry is, if it is one.
fn outcome_of(e: &ConvEntry) -> Option<&Outcome> {
    if let ConvBody::Outcome(o) = &e.body { Some(o) } else { None }
}

/// The quiet header over a reply nobody typed a message for: what it is, when it came, and a
/// hairline, so replies stacked one after another read as separate updates.
fn report_head(k: &Kit, r: theme::Rhythm, e: &ConvEntry, label: &str) -> El {
    let when = loom_core::clock::format_clock(e.ts);
    row()
        .key(format!("report-head:{}", e.n))
        .w_full()
        .max_w(r.column)
        .pt(4.0)
        .gap(8.0)
        .center_y()
        .role("heading")
        .label(format!("{label} at {when}"))
        .child(text(label).font(k.ty.text_xsmall_medium).color(k.c.text_faint).nowrap())
        .child(theme::tech(k, when).a11y_hidden())
        .child(rune::el().h(1.0).grow(1.0).fill(k.c.border_weak).a11y_hidden())
}

const OUTCOME_FOLD_MIN: usize = 4;
const OUTCOMES_FOLD_PREFIX: &str = "outcomes-fold:";
fn is_settled_outcome(status: OutcomeStatus) -> bool { matches!(status, OutcomeStatus::Done) }
#[derive(Debug, PartialEq, Eq)]
enum OutcomeSegment<'a, T> { Single(&'a T), Folded(&'a [T]) }

fn segment_outcomes<T>(items: &[T], is_settled: impl Fn(&T) -> bool) -> Vec<OutcomeSegment<'_, T>> {
    let (mut out, mut i) = (Vec::with_capacity(items.len()), 0);
    while i < items.len() {
        if !is_settled(&items[i]) { out.push(OutcomeSegment::Single(&items[i])); i += 1; continue; }
        let mut j = i;
        while j < items.len() && is_settled(&items[j]) { j += 1; }
        if j - i >= OUTCOME_FOLD_MIN { out.push(OutcomeSegment::Folded(&items[i..j])); }
        else { out.extend(items[i..j].iter().map(OutcomeSegment::Single)); }
        i = j;
    }
    out
}

/// One outcome line as drawn: entry number, thread id, status, title, facts, and what it told whom.
type OutcomeShown = (u64, String, OutcomeStatus, String, String, Vec<(String, String)>);

fn shown_outcomes(s: &UiState, run: &[(u64, &Outcome)]) -> Vec<OutcomeShown> {
    let title_of = |tid: &str, fb: &str| s.thread(tid).map_or_else(|| if fb.is_empty() { "A removed thread".to_owned() } else { fb.to_owned() }, |t| t.title.clone());
    run.iter().map(|(n, o)| (*n, o.thread.clone(), o.status, title_of(&o.thread, &o.title), o.text.clone(), o.told.iter().map(|m| (title_of(&m.to, ""), m.text.clone())).collect())).collect()
}

/// A run of outcome lines as one list row, 4 pt apart: 4+ adjacent settled (`Done`/Merged) lines
/// fold into one compact `'N threads'` disclosure whose floating popover opens with zero CLS.
fn outcomes(s: &UiState, k: &Kit, r: theme::Rhythm, run: &[(u64, &Outcome)]) -> El {
    let (first, shown) = (run.first().map_or(0, |(n, _)| *n), shown_outcomes(s, run));
    let open_fold = s.open_menu.as_deref().and_then(|m| m.strip_prefix(OUTCOMES_FOLD_PREFIX)).and_then(|id| id.parse::<u64>().ok()).filter(|id| shown.iter().any(|(n, ..)| n == id));
    rune::memo(format!("outcomes:{first}"), (&shown, open_fold, k.dark, r.column.to_bits()), || {
        segment_outcomes(&shown, |(_, _, st, ..)| is_settled_outcome(*st)).into_iter().fold(col().key(format!("outcomes:{first}")).w_full().max_w(r.column).gap(4.0).role("list").label("Turn outcomes"), |c, seg| c.child(match seg {
            OutcomeSegment::Single((n, tid, st, title, facts, told)) => outcome_line(k, *n, tid, *st, title, facts, told),
            OutcomeSegment::Folded(group) => outcome_fold_trigger(k, group[0].0, group, open_fold == Some(group[0].0)),
        }))
    })
}

fn outcome_fold_summary(items: &[OutcomeShown]) -> (usize, String) {
    let mut seen: Vec<(&str, &str)> = Vec::new();
    for (_, tid, _, title, ..) in items { if !seen.iter().any(|(id, _)| *id == tid.as_str()) { seen.push((tid.as_str(), title.as_str())); } }
    let mut parts: Vec<String> = seen.iter().take(2).map(|(_, t)| (*t).to_owned()).collect(); if seen.len() > 2 { parts.push(format!("+{} more", words::number(seen.len() - 2))); }
    (seen.len(), parts.join(", "))
}

fn outcome_fold_trigger(k: &Kit, first_n: u64, items: &[OutcomeShown], open: bool) -> El {
    let ((distinct, preview), anchor_key) = (outcome_fold_summary(items), format!("{OUTCOMES_FOLD_PREFIX}{first_n}"));
    let (count_label, mk, mk_k, help) = (words::plural(distinct, "thread"), anchor_key.clone(), anchor_key.clone(), format!("{} {}", if open { "Hide" } else { "Show" }, words::plural(distinct, "settled thread")));
    let mut line = row().key(anchor_key.clone()).w_full().h(24.0).px(4.0).gap(6.0).center_y().radius(k.radius.sm).role("button").label(format!("Done · {count_label}")).help(help).has_popup(rune::HasPopup::Dialog).expanded(open).focusable(true)
        .on_press(move |s: &mut UiState| { s.open_menu = if s.open_menu.as_deref() == Some(mk.as_str()) { None } else { Some(mk.clone()) }; }).on_key(move |s: &mut UiState, ev: &rune::KeyEvent, _: &mut Tx| { if (matches!(ev.key, rune::Key::Enter) || matches!(&ev.key, rune::Key::Text(t) if t == " ")) && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt { s.open_menu = if s.open_menu.as_deref() == Some(mk_k.as_str()) { None } else { Some(mk_k.clone()) }; true } else { false } })
        .child(row().size(20.0, 20.0).center().child(theme::dot(k.c.text_muted)).a11y_hidden()).child(text("Done").font(k.ty.text_xsmall_medium).color(k.c.text_muted).nowrap()).child(theme::faint(k, "·").a11y_hidden())
        .child(text(count_label).key(format!("{anchor_key}:count")).font(k.ty.text_xsmall_medium).color(k.c.text_base).nowrap()).child(theme::faint(k, "·").a11y_hidden())
        .child(trunc::end(text(preview.clone()).key(format!("{anchor_key}:preview")).font(k.ty.text_xsmall).color(k.c.text_muted), preview).grow(1.0).shrink().min_w(0.0))
        .child(rune::icon(if open { &theme::CHEVRON_DOWN } else { &theme::CHEVRON }, 12.0).color(k.c.icon_muted).a11y_hidden());
    if open { line = line.fill(theme::selected_fill(k)); }
    col().key(format!("outcome-fold-slot:{first_n}")).w_full().child(k.interactive(line))
}

fn open_outcomes_popover(s: &UiState, k: &Kit, r: theme::Rhythm, v: &crate::state::ProjectView, rows: &[ConvRow]) -> Option<El> {
    let target_n: u64 = s.open_menu.as_deref()?.strip_prefix(OUTCOMES_FOLD_PREFIX)?.parse().ok()?;
    for row_spec in rows {
        let ConvRow::Outcomes { start, len, .. } = *row_spec else { continue };
        let run: Vec<(u64, &Outcome)> = v.conv[start..start + len].iter().filter_map(|e| outcome_of(e).map(|o| (e.n, o))).collect();
        let shown = shown_outcomes(s, &run);
        if let Some(OutcomeSegment::Folded(group)) = segment_outcomes(&shown, |(_, _, st, ..)| is_settled_outcome(*st)).into_iter().find(|seg| matches!(seg, OutcomeSegment::Folded(g) if g[0].0 == target_n)) {
            return Some(settled_outcomes_popover(k, r, target_n, group));
        }
    }
    None
}

fn settled_outcomes_popover(k: &Kit, r: theme::Rhythm, first_n: u64, items: &[OutcomeShown]) -> El {
    let (anchor_key, popover_key, pop_w, (distinct, _)) = (format!("{OUTCOMES_FOLD_PREFIX}{first_n}"), format!("outcomes-fold-popover:{first_n}"), r.column.min(460.0), outcome_fold_summary(items));
    let (ak_close, ak_esc) = (anchor_key.clone(), anchor_key.clone());
    let close_btn = theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Close").row().help("Close · Esc").on_press(move |s: &mut UiState, tx: &mut Tx| { s.open_menu = None; tx.focus(&ak_close, false); }).build().key(format!("{popover_key}:close")).my(-4.0).mr(-2.0);
    let head = row().w_full().px(12.0).pt(10.0).pb(8.0).gap(6.0).center_y().border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak)
        .child(theme::dot(k.c.text_muted).a11y_hidden()).child(text("Done").font(k.ty.ui_medium).color(k.c.text_base).nowrap()).child(theme::tech(k, words::plural(distinct, "thread")).key(format!("{popover_key}:count")).nowrap()).child(spacer()).child(close_btn);
    let list_col = items.iter().fold(col().key(format!("{popover_key}:list")).w_full().padding(6.0).gap(2.0).role("list").label("Settled threads"), |lc, (n, tid, status, title, raw_facts, told)| {
        let ((lead, ink), open) = (outcome_lead(k, *status), tid.clone());
        let (facts, said, help) = outcome_facts_and_help(lead, title, raw_facts, told);
        let mut ir = row().key(format!("outcome-popover:{n}")).w_full().h(28.0).px(8.0).gap(6.0).center_y().radius(k.radius.md).role("button").label(said).help(trunc::thread_help(&help, tid)).focusable(true)
            .on_press(move |s: &mut UiState, tx: &mut Tx| { s.open_menu = None; tx.instant(); s.open_thread(&open); })
            .child(theme::dot(ink).a11y_hidden()).child(trunc::end(text(title.clone()).key(format!("outcome-popover:{n}:title")).font(k.ty.text_xsmall_medium).color(k.c.text_base), title.clone()).shrink().min_w(0.0).max_w(pop_w * 0.55));
        if !facts.is_empty() { ir = ir.child(theme::faint(k, "·").a11y_hidden()).child(trunc::end(text(facts.clone()).key(format!("outcome-popover:{n}:facts")).font(k.ty.text_xsmall).color(k.c.text_muted), facts).grow(1.0).shrink().min_w(0.0)); }
        lc.child(k.interactive(ir))
    });
    let body = k.scroll_bar(col().key(format!("{popover_key}:scroll")).w_full().max_h(260.0).min_h(0.0).shrink().scroll(ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).child(list_col));
    let panel = col().key(popover_key).w(pop_w).radius(k.radius.lg).fill(k.c.surface_raised).border(1.0, k.c.border_strong).clip_rounded(k.radius.lg).role("dialog").label("Settled threads")
        .modal(true, |s: &mut UiState| s.open_menu = None).child(super::popover_hit_shield()).child(head).child(body).on_escape(move |s: &mut UiState, tx: &mut Tx| { s.open_menu = None; tx.focus(&ak_esc, true); })
        .on_any_press(move |_s: &mut UiState, _btn, p, tx| { if p.x < 0.0 || p.y < 0.0 || p.x > p.w || p.y > p.h { tx.elements_at(p.window_x, p.window_y, move |s: &mut UiState, stack, _| { if !stack.iter().any(|picked| picked.key().is_some_and(|key| key.starts_with(OUTCOMES_FOLD_PREFIX))) { s.open_menu = None; } }); } })
        .focus_return(anchor_key.clone()).anchored_fit(anchor_key, rune::Side::Bottom, rune::Align::Start, 4.0).anchored_in("main-pane").origin(0.0, 0.0);
    theme::motion::appear(k.elevate(panel, &k.elevation.floating), theme::motion::POPOVER)
}

fn outcome_lead(k: &Kit, status: OutcomeStatus) -> (&'static str, rune::Color) {
    match status {
        OutcomeStatus::Ready => ("Ready for review", theme::state_color(k, DisplayState::ReadyForReview)), OutcomeStatus::Failed => ("Failed", theme::state_color(k, DisplayState::Failed)),
        OutcomeStatus::Waiting => ("Waiting on you", k.c.text_base), OutcomeStatus::Parked => ("Parked on limit", k.c.text_muted),
        OutcomeStatus::Stopped => ("Stopped", k.c.text_muted), OutcomeStatus::Done => ("Done", k.c.text_muted),
    }
}

fn outcome_facts_and_help(lead: &str, title: &str, facts: &str, told: &[(String, String)]) -> (String, String, String) {
    let mut names: Vec<&str> = Vec::new();
    for (to, _) in told { if !names.contains(&to.as_str()) { names.push(to); } }
    let told_fact = match names.as_slice() { [] => String::new(), [one] => format!("told {one}"), [one, two] => format!("told {one} and {two}"), [one, rest @ ..] => format!("told {one} and {} more", rest.len()) };
    let facts = match (facts.is_empty(), told_fact.is_empty()) { (_, true) => facts.to_owned(), (true, false) => told_fact, (false, false) => format!("{facts} · {told_fact}") };
    let said = if facts.is_empty() { format!("{lead} · {title}") } else { format!("{lead} · {title} · {facts}") };
    let mut help = said.clone();
    for (to, words) in told { help.push_str(&format!("\nTold {to}: \u{201c}{}\u{201d}", words.split_whitespace().collect::<Vec<_>>().join(" "))); }
    (facts, said, help)
}

fn outcome_line(k: &Kit, n: u64, tid: &str, status: OutcomeStatus, title: &str, facts: &str, told: &[(String, String)]) -> El {
    let (r, (lead, ink)) = (theme::rhythm_from_kit(k), outcome_lead(k, status));
    let ((facts, said, help), open) = (outcome_facts_and_help(lead, title, facts, told), tid.to_owned());
    let mut line = row().key(format!("outcome:{n}")).w_full().h(24.0).px(4.0).gap(6.0).center_y().radius(k.radius.sm).role("button").label(said).help(trunc::thread_help(&help, tid)).focusable(true)
        .on_press(move |s: &mut UiState, tx: &mut Tx| { tx.instant(); s.open_thread(&open); })
        .child(row().size(20.0, 20.0).center().child(theme::dot(ink)).a11y_hidden())
        .child(text(lead).font(k.ty.text_xsmall_medium).color(ink).nowrap()).child(theme::faint(k, "·").a11y_hidden())
        .child(trunc::end(text(title.to_owned()).key(format!("outcome:{n}:title")).font(k.ty.text_xsmall_medium).color(k.c.text_base), title.to_owned()).shrink().min_w(0.0).max_w(r.column * 0.45));
    if !facts.is_empty() {
        line = line.child(theme::faint(k, "·").a11y_hidden()).child(trunc::end(text(facts.clone()).key(format!("outcome:{n}:facts")).font(k.ty.text_xsmall).color(k.c.text_muted), facts).grow(1.0).shrink().min_w(0.0));
    }
    col().key(format!("outcome-slot:{n}")).w_full().child(k.interactive(line))
}

/// An answered thread question, kept as one muted line (the card itself leaves the queue): the
/// thread and what was picked, one press from the thread.
fn receipt(s: &UiState, k: &Kit, key: String, n: u64, (tid, picked, asked): (&str, &str, &str)) -> El {
    let title = s.thread(tid).map_or_else(|| tid.to_owned(), |t| t.title.clone());
    let pick = picked.split_whitespace().collect::<Vec<_>>().join(" ");
    let said = if asked.is_empty() { format!("Answered {title}: {pick}") } else { format!("Answered {title}: {asked} {pick}") };
    let open = tid.to_owned();
    let line = row()
        .key(format!("receipt:{n}"))
        .w_full()
        .px(6.0)
        .py(4.0)
        .gap(8.0)
        .center_y()
        .radius(k.radius.sm)
        .role("button")
        .label(said.clone())
        .help(said)
        .focusable(true)
        .on_press(move |s: &mut UiState, tx: &mut Tx| {
            tx.instant();
            s.open_thread(&open);
        })
        .child(rune::icon(&rune_kit::glyphs::CHECK, 14.0).color(k.c.icon_muted).a11y_hidden())
        .child(text("Answered").font(k.ty.text_xsmall).color(k.c.text_faint).nowrap())
        .child(trunc::end(text(title.clone()).font(k.ty.text_xsmall_medium).color(k.c.text_muted), title).shrink().min_w(0.0))
        .child(text("·").font(k.ty.text_xsmall).color(k.c.text_faint).a11y_hidden())
        .child(trunc::end(text(pick.clone()).font(k.ty.text_xsmall).color(k.c.text_muted).key(format!("receipt:{n}:pick")), pick).grow(1.0).shrink().min_w(0.0));
    col().key(key).w_full().child(k.interactive(line))
}

/// Safeguards the coordinator added directly to a thread (`add_safeguards`): one compact receipt
/// row with an inline Undo button (no accept card).
fn safeguards_receipt(s: &UiState, k: &Kit, slug: &str, key: String, n: u64, e: &SuggestionCard) -> El {
    let tid = e.thread.clone().unwrap_or_default();
    let title = s.thread(&tid).map(|t| t.title.clone()).unwrap_or_else(|| tid.clone());
    let undone = e.status == CardStatus::Undone;
    let count = words::plural(e.items.len(), "safeguard");
    let detail = if e.items.is_empty() {
        e.text.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        e.items.iter().map(|i| i.title.as_str()).collect::<Vec<_>>().join("; ")
    };
    let lead = if undone { format!("Removed {count} from") } else { format!("Added {count} to") };
    let open = tid.clone();
    let help = trunc::thread_help(&format!("{lead} {title}: {detail}"), &tid);
    let mut left = row()
        .key(format!("safeguards-receipt:{n}:open"))
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .px(6.0)
        .py(4.0)
        .gap(6.0)
        .center_y()
        .radius(k.radius.sm)
        .role("button")
        .label(format!("{lead} {title}"))
        .help(help)
        .focusable(true)
        .on_press(move |s: &mut UiState, tx: &mut Tx| {
            tx.instant();
            s.open_thread(&open);
        })
        .child(rune::icon(&rune_kit::glyphs::CHECK, 14.0).color(if undone { k.c.icon_muted } else { k.c.success.icon }).a11y_hidden())
        .child(text(lead).font(k.ty.text_xsmall).color(k.c.text_faint).nowrap())
        .child(trunc::end(text(title.clone()).font(k.ty.text_xsmall_medium).color(k.c.text_muted), title.clone()).shrink().min_w(0.0))
        .child(text("·").font(k.ty.text_xsmall).color(k.c.text_faint).a11y_hidden());
    if undone {
        left = left.child(text("Undone").font(k.ty.text_xsmall).color(k.c.text_faint).nowrap().key(format!("safeguards-receipt:{n}:undone")));
    } else {
        left = left.child(trunc::end(text(detail.clone()).font(k.ty.text_xsmall).color(k.c.text_muted).key(format!("safeguards-receipt:{n}:text")), detail.clone()).grow(1.0).shrink().min_w(0.0));
    }
    let mut line = row().key(format!("safeguards-receipt:{n}")).w_full().gap(8.0).center_y().child(k.interactive(left));
    if !undone {
        let sl = slug.to_owned();
        let undo_label = format!("Undo adding {count} to {title}: {detail}");
        line = line.child(
            Button::new("Undo")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .help("Remove the safeguards the coordinator added")
                .on_press(move |s: &mut UiState| s.send(Command::UndoSafeguards { slug: sl.clone(), entry: n }))
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .label(undo_label)
                .key(format!("safeguards-receipt:{n}:undo")),
        );
    }
    col().key(key).w_full().child(line)
}

/// A historical `check_suggestions` entry decoded from an older `conversation.jsonl`: rendered
/// as a quiet closed line with no interactive card.
fn legacy_check_suggestions(s: &UiState, k: &Kit, key: String, e: &SuggestionCard) -> El {
    let tid = e.thread.clone().unwrap_or_default();
    let title = s.thread(&tid).map(|t| t.title.clone()).unwrap_or(tid);
    let count = words::plural(e.items.len(), "check");
    let outcome = match e.status {
        CardStatus::Accepted => "added",
        CardStatus::Dismissed => "dismissed",
        CardStatus::Open | CardStatus::Applied | CardStatus::Replaced | CardStatus::Started | CardStatus::Undone => "closed",
    };
    let line = format!("Earlier check suggestions for {title} · {count} ({outcome})");
    row().key(key).w_full().px(6.0).py(2.0).child(text(line).font(k.ty.text_xsmall).color(k.c.text_faint).wrap().grow(1.0).shrink().min_w(0.0))
}

/// Whether the entry at `i` offers Send again: a system line for a message Loom did not finish,
/// with no later user message of the same words (sent again, or typed again).
pub fn send_again_offered(conv: &[ConvEntry], i: usize) -> bool {
    let ConvBody::System { interrupted: Some(asked), .. } = &conv[i].body else { return false };
    let asked = asked.trim();
    !asked.is_empty() && !conv[i + 1..].iter().any(|later| matches!(&later.body, ConvBody::User { text, .. } | ConvBody::Local { text } if text.trim() == asked))
}

#[expect(clippy::too_many_arguments, reason = "each argument is an independent input; a parameter type comes with the type cuts")]
fn entry(s: &UiState, k: &Kit, slug: &str, e: &ConvEntry, weight: Weight, again: bool, io_pb: f32, bubble_inner_w: f32, links: &crate::prose::Links, target: &super::openui::ActionTarget) -> El {
    let r = theme::rhythm_from_kit(k);
    let key = format!("entry:{}", e.n);
    let n = e.n;
    match &e.body {
        ConvBody::User { text: said, attachments } => user_bubble(s, k, (key, conv_bubble_key(slug, n)), said, attachments, false, (io_pb, bubble_inner_w)),
        ConvBody::Local { text: said } => user_bubble(s, k, (key, conv_bubble_key(slug, n)), said, &[], true, (io_pb, bubble_inner_w)),
        ConvBody::Coordinator { text: said, event, ui, .. } => {
            let cards = s.genui_cards.snapshot(&crate::genui::entry_key_for(&target.scope_key(), &key), weight == Weight::Quiet);
            let prose = crate::prose::markdown_with_cards(k, &loom_core::model::with_card_text(said, ui), &key, Wrap::Anywhere, Body::Settled, weight, links, target, cards);
            let tip = if event == "project_query_done" { "Reply to this cross-project answer (read-only follow-up, depth 1)" } else { "Quote this message in the composer" };
            let right_inset = if said.trim_end().ends_with("```") { 68.0 } else { 0.0 };
            let rbtn = k.interactive(text("Reply").key(format!("{key}:reply")).min_h(24.0).px(6.0).py(3.0).radius(k.radius.sm).fill(k.c.layer_01).font(k.ty.text_xsmall_medium).color(k.c.text_muted).role("button").label(format!("Reply to entry {n}")).help(tip).focusable(true)
                .on_press(move |s: &mut UiState, tx: &mut Tx| { s.reply_to_conv_entry(n); tx.focus("composer-input", false); })).press_scale(theme::motion::PRESS_SCALE).group_opacity(0.0, 1.0).pin(None, None, Some(right_inset), Some(0.0));
            col().key(key.clone()).w_full().gap(2.0).hover_group().child(crate::prose::citable(prose, Target::Coordinator, key.clone())).child(rbtn)
        }
        ConvBody::ThreadCard { text: title, thread, asked } => thread_card(s, k, r, key, thread, title, asked),
        ConvBody::DecisionReceipt { text: picked, thread, asked } => receipt(s, k, key, n, (thread, picked, asked)),
        ConvBody::SafeguardsReceipt(c) => safeguards_receipt(s, k, slug, key, n, c),
        ConvBody::Suggestions(c) => suggestions(s, k, r, slug, key, n, c),
        ConvBody::CheckSuggestions(c) => legacy_check_suggestions(s, k, key, c),
        ConvBody::Proposal { text: content, status } => proposal(k, r, slug, key, n, content, *status),
        ConvBody::RoutingProposal { category, evidence, text: summary, rule_line, status, .. } => {
            routing_proposal(k, r, slug, key, n, category, evidence, summary, rule_line, *status)
        }
        ConvBody::RouteChoice { text: said, route, .. } => route_choice(s, k, slug, key, n, said, route.as_ref()),
        ConvBody::RemoteOp { op_id, text } => remote_op_card(s, k, slug, key, n, op_id, text),
        ConvBody::ProjectQuery { query_id, text } => project_query_card(s, k, slug, key, n, query_id, text),
        // System lines ("Saved to memory: …") wrap within the column at every width. A message
        // Loom did not finish carries Send again, which sends its words as a new message.
        ConvBody::System { text: said, interrupted: Some(asked), .. } if again => {
            let words = asked.trim().to_owned();
            let send = Button::new("Send again")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Regular)
                .help("Send the message Loom did not finish to the coordinator again, as a new message")
                .on_press(move |s: &mut UiState| s.send_again(&words))
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key(format!("{key}:send-again"));
            row().key(key).w_full().gap(10.0).center_y().child(text(said.clone()).font(k.ty.caption()).color(k.c.text_faint).wrap_anywhere().grow(1.0).shrink().min_w(0.0)).child(send)
        }
        ConvBody::System { memory_diff: Some(diff), .. } => memory_diff_disclosure(s, k, slug, n, key, diff),
        ConvBody::System { text: said, memory_diff: None, .. } => {
            if let Some(diff) = legacy_memory_diff(said) {
                return memory_diff_disclosure(s, k, slug, n, key, &diff);
            }
            let line = e.text().replace("Undo it in Settings > Memory.", "Undo it in Project Settings › General › Memory.");
            row().key(key).w_full().child(text(line).font(k.ty.caption()).color(k.c.text_faint).wrap_anywhere().grow(1.0).shrink().min_w(0.0))
        }
        ConvBody::Outcome(_) | ConvBody::Unknown(_) => {
            let line = e.text().replace("Undo it in Settings > Memory.", "Undo it in Project Settings › General › Memory.");
            row().key(key).w_full().child(text(line).font(k.ty.caption()).color(k.c.text_faint).wrap_anywhere().grow(1.0).shrink().min_w(0.0))
        }
    }
}

/// Line threshold above which user message bubbles auto-collapse with an inline Show more toggle.
pub(crate) const USER_BUBBLE_COLLAPSE_LINES: usize = 10;

pub(crate) fn conv_bubble_key(slug: &str, entry_n: u64) -> String {
    format!("conv:{slug}:entry:{entry_n}")
}

pub(crate) fn thread_bubble_key(slug: &str, tid: &str, item_n: u64) -> String {
    format!("thread:{slug}:{tid}:item:{item_n}")
}

pub(crate) fn memory_diff_key(slug: &str, entry_n: u64) -> String {
    format!("mem:{slug}:entry:{entry_n}")
}

/// Inner text width available inside a user message bubble at pane width `centre_w`.
pub(crate) fn user_bubble_inner_w(r: theme::Rhythm, centre_w: f32) -> f32 {
    let col_w = (centre_w - 2.0 * r.gutter).max(0.0).min(r.column);
    let bubble_w = (col_w - theme::BUBBLE_INSET).min(r.bubble_max_w);
    (bubble_w - 2.0 * r.bubble_px).max(80.0)
}

/// True when rendered (mention-substituted) `shown` text exceeds `max_lines` either by explicit
/// line breaks or by wrapped layout inside the bubble's actual inner text width `inner_w`.
pub(crate) fn user_message_exceeds_lines(k: &Kit, shown: &str, inner_w: f32, max_lines: usize) -> bool {
    if shown.lines().count() > max_lines {
        return true;
    }
    let (_, h) = rune::text::measure(shown, &[], k.ty.body, Some(inner_w));
    h > k.ty.body.line_height * (max_lines as f32 + 0.35)
}

/// Shared user message bubble used by both Coordinator and Thread transcripts. Messages over
/// [`USER_BUBBLE_COLLAPSE_LINES`] auto-collapse with an inline Show more / Show less toggle
/// anchored via `Tx::keep_on_screen` so toggling causes zero layout shift. Rune's `max_lines`
/// clips visual layout only, so native ⌘A/⌘C selection copies the full rendered message while
/// partial selections stay exact.
pub(crate) fn user_bubble_box(s: &UiState, k: &Kit, r: theme::Rhythm, key: &str, state_key: String, words: &str, inner_w: f32) -> El {
    let mut collapsible = false;
    let expanded_in_state = s.expanded_user_bubbles.contains(&state_key);
    let body = super::mention::linked(s, k, words, |shown| {
        collapsible = user_message_exceeds_lines(k, &shown, inner_w, USER_BUBBLE_COLLAPSE_LINES);
        let expanded = !collapsible || expanded_in_state;
        let el = text(shown).font(k.ty.body).color(k.c.text_base).wrap_anywhere().selectable(true).selection_color(k.selection());
        if expanded { el } else { trunc::cut_plain(el, trunc::Mode::End(USER_BUBBLE_COLLAPSE_LINES)) }
    });
    let expanded = !collapsible || expanded_in_state;
    let mut bubble = col()
        .key(format!("{key}:bubble"))
        .shrink()
        .max_w(r.bubble_max_w)
        .px(r.bubble_px)
        .py(r.bubble_py)
        .gap(if collapsible { 8.0 } else { 0.0 })
        .radius(r.card_radius)
        .fill(k.c.layer_02)
        .child(body);
    if collapsible {
        let anchor = format!("{key}:toggle");
        let sk = state_key;
        let label = if expanded { "Show less" } else { "Show more" };
        let a11y_label = if expanded { "Show less of your message" } else { "Show more of your message" };
        let help = if expanded { "Collapse message to 10 lines" } else { "Expand full message" };
        let toggle = k.interactive(
            row()
                .key(format!("{key}:toggle"))
                .px(4.0)
                .py(2.0)
                .radius(k.radius.sm)
                .center_y()
                .role("button")
                .expanded(expanded)
                .focusable(true)
                .label(a11y_label)
                .help(help)
                .child(text(label).font(k.ty.text_xsmall_medium).color(k.c.text_accent).nowrap())
                .on_press(move |s: &mut UiState, tx: &mut Tx| {
                    tx.keep_on_screen(anchor.clone());
                    if !s.expanded_user_bubbles.remove(&sk) {
                        s.expanded_user_bubbles.insert(sk.clone());
                    }
                }),
        );
        bubble = bubble.child(
            row()
                .w_full()
                .pt(6.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
                .child(toggle),
        );
    }
    bubble
}

/// Upgrade legacy static `"Saved to memory: <title>"` system notes into a structured [`MemoryDiff`]
/// without fabricating added lines that were never recorded.
fn legacy_memory_diff(raw: &str) -> Option<loom_core::model::MemoryDiff> {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("Saved to memory:") {
        let title = rest.trim();
        return Some(loom_core::model::MemoryDiff { file: String::new(), title: title.to_owned(), added: Vec::new(), removed: Vec::new() });
    }
    if trimmed == "Saved to memory." {
        return Some(loom_core::model::MemoryDiff { file: String::new(), title: String::new(), added: Vec::new(), removed: Vec::new() });
    }
    None
}

/// Quiet collapsible "Updated project memory" disclosure (collapsed by default) showing added and
/// removed memory lines on a recessed neutral well, anchored via `Tx::keep_on_screen`.
fn memory_diff_disclosure(s: &UiState, k: &Kit, slug: &str, n: u64, key: String, diff: &loom_core::model::MemoryDiff) -> El {
    let state_key = memory_diff_key(slug, n);
    let open = s.expanded_memory_diffs.contains(&state_key);
    let counts = match (diff.added.len(), diff.removed.len()) {
        (0, 0) => String::new(),
        (a, 0) => format!(" (+{a})"),
        (0, r) => format!(" (−{r})"),
        (a, r) => format!(" (+{a} −{r})"),
    };
    let summary = if diff.title.is_empty() {
        format!("Updated project memory{counts}")
    } else {
        format!("Updated project memory · {}{counts}", diff.title)
    };
    let anchor = format!("{key}:toggle");
    let sk = state_key.clone();
    let chevron = if open { &theme::CHEVRON_DOWN } else { &theme::CHEVRON };
    let head = k.interactive(
        row()
            .key(format!("{key}:toggle"))
            .px(4.0)
            .py(2.0)
            .gap(6.0)
            .center_y()
            .radius(k.radius.sm)
            .role("button")
            .expanded(open)
            .focusable(true)
            .label(summary.clone())
            .help(if open { "Hide project memory diff" } else { "Show project memory diff" })
            .child(rune::icon(chevron, 11.0).color(k.c.text_faint).a11y_hidden())
            .child(text(summary).font(k.ty.caption()).color(k.c.text_faint).wrap_anywhere().shrink().min_w(0.0))
            .on_press(move |s: &mut UiState, tx: &mut Tx| {
                tx.keep_on_screen(anchor.clone());
                if !s.expanded_memory_diffs.remove(&sk) {
                    s.expanded_memory_diffs.insert(sk.clone());
                }
            }),
    );
    let mut wrap = col().key(key.clone()).w_full().gap(6.0).child(head);
    if open {
        wrap = wrap.child(memory_diff_well(k, &key, diff));
    }
    wrap
}

fn memory_diff_well(k: &Kit, key: &str, diff: &loom_core::model::MemoryDiff) -> El {
    let mut well = col()
        .key(format!("{key}:diff"))
        .w_full()
        .px(10.0)
        .py(8.0)
        .gap(3.0)
        .radius(k.radius.md)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_weak);
    let meta = match (diff.file.is_empty(), diff.title.is_empty()) {
        (false, false) => Some(format!("{} · {}", diff.file, diff.title)),
        (false, true) => Some(diff.file.clone()),
        (true, false) => Some(diff.title.clone()),
        (true, true) => None,
    };
    if let Some(meta_text) = meta {
        well = well.child(text(meta_text).font(k.ty.text_xsmall).color(k.c.text_faint).wrap_anywhere());
    }
    let line_alpha = if k.dark { 0.09 } else { 0.07 };
    if diff.removed.is_empty() && diff.added.is_empty() {
        well = well.child(text("No line changes recorded.").font(k.ty.text_xsmall).color(k.c.text_faint));
    }
    for line in &diff.removed {
        well = well.child(
            row()
                .w_full()
                .px(6.0)
                .py(1.0)
                .radius(k.radius.xs)
                .fill(k.c.danger.icon.alpha(line_alpha))
                .child(text(format!("− {line}")).font(k.ty.mono).color(k.c.danger.icon).wrap_anywhere().selectable(true).selection_color(k.selection()).grow(1.0).shrink().min_w(0.0)),
        );
    }
    for line in &diff.added {
        well = well.child(
            row()
                .w_full()
                .px(6.0)
                .py(1.0)
                .radius(k.radius.xs)
                .fill(k.c.success.icon.alpha(line_alpha))
                .child(text(format!("+ {line}")).font(k.ty.mono).color(k.c.success.icon).wrap_anywhere().selectable(true).selection_color(k.selection()).grow(1.0).shrink().min_w(0.0)),
        );
    }
    well
}

/// A message the user sent, as a bubble with its attached images as tiles under it. `local`: drawn
/// at once while it is sent, a step quieter, with one Faint word.
fn user_bubble(s: &UiState, k: &Kit, (key, state_key): (String, String), said: &str, attachments: &[String], local: bool, (pb, bubble_inner_w): (f32, f32)) -> El {
    let r = theme::rhythm_from_kit(k);
    // Attached images show as tiles under the bubble; their paths leave the text.
    let (words, images) = crate::images::message_images(said, attachments);
    let bubble = (!words.trim().is_empty()).then(|| user_bubble_box(s, k, r, &key, state_key, &words, bubble_inner_w));
    let tiles = super::viewer::message_tiles(s, k, &key, &images);
    if local {
        let bubble = bubble.map(|b| b.opacity(super::thread::PENDING_OPACITY));
        return col().key(key.clone()).w_full().pl(theme::BUBBLE_INSET).pb(pb).items_end().gap(6.0).children(bubble).children(tiles).child(theme::faint(k, "Sending…").key(format!("{key}:sending")));
    }
    col().key(key).w_full().pl(theme::BUBBLE_INSET).pb(pb).items_end().gap(6.0).children(bubble).children(tiles)
}

/// A started thread, shown inline as a dispatch record (R3.10): what was started and what it
/// was asked, one press from the thread itself. The card stays static: its live state lives in
/// the right rail (`super::queue`) and the composer Strand, never here. It is named by the
/// thread's title as it is now; the id is in the title's tooltip.
fn thread_card(s: &UiState, k: &Kit, r: theme::Rhythm, key: String, tid: &str, title: &str, asked: &str) -> El {
    let asked = asked_of(s, tid, asked);
    let open = tid.to_owned();
    let title = s.thread(tid).map_or_else(|| title.to_owned(), |t| t.title.clone());
    let def = s.project().map_or_else(|| s.project_defaults().threads.effort, |p| s.effective(p).threads.effort).trim().to_ascii_lowercase();
    let effort_pill = s.thread(tid).map(|t| t.effort.trim().to_ascii_lowercase()).filter(|e| !e.is_empty() && *e != def).map(|eff| {
        let label = if eff == "off" { "Effort off".to_owned() } else { format!("{} effort", super::model_deck::effort_short(&eff)) };
        let help = if def.is_empty() { format!("{} reasoning effort", super::model_deck::effort_spoken(&eff)) } else { format!("{} effort (project default: {})", super::model_deck::effort_spoken(&eff), super::model_deck::effort_spoken(&def)) };
        theme::meta_badge(k, None, text(label).font(k.ty.text_xsmall_medium).color(k.c.text_muted).nowrap()).key(format!("thread-card:{tid}:effort")).help(help)
    });
    let title_el = trunc::thread_title(text(title.clone()).key(format!("thread-card:{tid}:title")).font(k.ty.ui_medium).color(k.c.text_base), trunc::Mode::End(1), &title, tid);
    let mut lines = col().grow(1.0).shrink().min_w(0.0).gap(2.0).child(match effort_pill { Some(pill) => row().w_full().gap(8.0).center_y().child(title_el.grow(1.0).shrink().min_w(0.0)).child(pill), None => title_el });
    if let Some(a) = asked {
        lines = lines.child(trunc::cut_plain(theme::faint(k, trunc::cap_words(&a, 180)).key(format!("thread-card:{tid}:asked")), trunc::Mode::End(1)));
    }
    let card = k.interactive(
        theme::conv_card(k, r)
            .key(format!("thread-card:{tid}"))
            .role("button")
            .label(format!("Open thread {title}"))
            .focusable(true)
            // No press scale: a full-column card moves too far; the hover and press fill are the feedback.
            .on_press(move |s: &mut UiState, tx: &mut Tx| {
                // Thread switching never animates.
                tx.instant();
                s.open_thread(&open);
            })
            .child(row().w_full().px(r.card_px).py(r.card_py).gap(10.0).center_y().child(rune::icon(&theme::THREAD, 16.0).color(k.c.icon_muted)).child(lines)),
    );
    col().key(key).w_full().child(card)
}

/// What a thread was asked: the request recorded on its card, or (for a card written before
/// cards carried it) the first message in its transcript when that is loaded.
fn asked_of(s: &UiState, tid: &str, asked: &str) -> Option<String> {
    if !asked.trim().is_empty() {
        return Some(asked.trim().to_owned());
    }
    s.view().and_then(|v| v.transcripts.get(tid)).and_then(|items| items.iter().find(|i| matches!(i.body, Item::User { .. }))).map(|i| i.text().trim().to_owned()).filter(|t| !t.is_empty())
}

fn suggestions_item_row(s: &UiState, k: &Kit, slug: &str, n: u64, i: usize, item: &loom_core::model::Suggestion) -> El {
    let sl = slug.to_owned();
    let trailing = match &item.started {
        Some(tid) => theme::pill(k, "Started", k.c.text_muted).key(format!("suggest:{n}:started:{i}")).help(trunc::thread_help(&s.thread(tid).map_or_else(|| item.title.clone(), |t| t.title.clone()), tid)),
        None => theme::icon_button(k, &theme::ARROW, format!("Start: {}", item.title))
            .row()
            .variant(IconButtonVariant::Ghost)
            .on_press(move |s: &mut UiState| s.send(Command::StartSuggestion { slug: sl.clone(), entry: n, index: Some(i) }))
            .build()
            .key(format!("suggest:{n}:start:{i}")),
    };
    row()
        .w_full()
        .px(14.0)
        .py(8.0)
        .gap(10.0)
        .center_y()
        .transition(rune::Transition::opacity())
        .transition_motion(theme::motion::ease_out(theme::motion::CARD), theme::motion::ease_out(theme::motion::CARD * theme::motion::EXIT_RATIO))
        .enter_delay(theme::motion::stagger(i))
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
        .child(col().grow(1.0).shrink().gap(2.0).child(text(item.title.clone()).font(k.ty.ui).color(k.c.text_base).wrap()).child(trunc::cut_plain(theme::faint(k, trunc::cap_words(&item.prompt, 360)).key(format!("suggest:{n}:prompt:{i}")), trunc::Mode::End(3))))
        .child(theme::pill(k, item.repo.clone().unwrap_or_else(|| "Research".into()), k.c.text_muted).key(format!("suggest:{n}:where:{i}")))
        .child(trailing)
}

fn suggestions_header(k: &Kit, slug: &str, n: u64, status: CardStatus, pending: usize) -> El {
    let mut head = row().w_full().px(14.0).pt(12.0).pb(6.0).gap(8.0).center_y().child(text("Suggested threads").font(k.ty.ui_medium).color(k.c.text_base)).child(spacer());
    if status == CardStatus::Open && pending > 0 {
        let sl = slug.to_owned();
        head = head.child(
            Button::new("Dismiss").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular)
                .help("Dismiss these optional suggestions")
                .on_press(move |s: &mut UiState| s.send(Command::DismissCard { slug: sl.clone(), entry: n }))
                .build(k).press_scale(crate::theme::motion::PRESS_SCALE).label(format!("Dismiss suggestions {n}")).key(format!("suggest:{n}:dismiss")),
        );
    }
    if pending > 1 {
        let sl = slug.to_owned();
        head = head.child(Button::new("Start all").variant(ButtonVariant::Submit).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| s.send(Command::StartSuggestion { slug: sl.clone(), entry: n, index: None })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("suggest:{n}:start-all")));
    }
    head
}

fn suggestions(s: &UiState, k: &Kit, r: theme::Rhythm, slug: &str, key: String, n: u64, e: &SuggestionCard) -> El {
    let pending = e.items.iter().filter(|i| i.started.is_none()).count();
    if e.status == CardStatus::Dismissed {
        let said = format!("Suggestions dismissed · {}", words::plural(e.items.len(), "thread"));
        return col().key(key).w_full().child(row().key(format!("suggest:{n}:dismissed")).w_full().px(6.0).py(4.0).child(theme::faint(k, said)));
    }
    let replaced = e.status == CardStatus::Replaced;
    let open_key = format!("{slug}:{n}");
    if replaced && !s.replaced_open.contains(&open_key) {
        let said = format!("Replaced by newer suggestions · {}", words::plural(e.items.len(), "thread"));
        let line = row().key(format!("suggest:{n}:replaced")).w_full().px(6.0).py(4.0).gap(8.0).center_y().radius(k.radius.sm).role("button").label(said.clone()).help("Show the replaced suggestions").expanded(false).focusable(true)
            .on_press(move |s: &mut UiState| { s.replaced_open.insert(open_key.clone()); })
            .child(rune::icon(&theme::CHEVRON, 12.0).color(k.c.icon_muted).a11y_hidden())
            .child(trunc::end(theme::faint(k, said.clone()), said).grow(1.0).shrink().min_w(0.0));
        return col().key(key).w_full().child(k.interactive(line));
    }
    let mut card = theme::conv_card(k, r).key(key).child(suggestions_header(k, slug, n, e.status, pending));
    if let Some(tid) = e.thread.as_deref() {
        let title = s.thread(tid).map_or_else(|| e.text.trim_start_matches("Suggested by ").to_owned(), |t| t.title.clone());
        let line = format!("Suggested by {title}");
        card = card.child(row().w_full().px(14.0).pb(4.0).child(trunc::thread_title(theme::faint(k, line).key(format!("suggest:{n}:source")), trunc::Mode::End(1), &title, tid)));
    } else if !e.text.is_empty() {
        card = card.child(row().w_full().px(14.0).pb(4.0).child(theme::faint(k, format!("Not started automatically: {}.", e.text)).wrap()));
    }
    if replaced {
        let close = open_key;
        let note = row().key(format!("suggest:{n}:replaced")).w_full().px(14.0).pb(4.0).gap(6.0).center_y().role("button").label("Replaced by newer suggestions").help("Fold the replaced suggestions").expanded(true).focusable(true)
            .on_press(move |s: &mut UiState| { s.replaced_open.remove(&close); })
            .child(rune::icon(&theme::CHEVRON_DOWN, 12.0).color(k.c.icon_muted).a11y_hidden())
            .child(theme::faint(k, "Replaced by newer suggestions.").wrap());
        card = card.child(note);
    }
    for (i, item) in e.items.iter().enumerate() {
        card = card.child(suggestions_item_row(s, k, slug, n, i, item));
    }
    card
}

/// The coordinator may only *propose* new instructions; the user applies or dismisses them.
fn proposal(k: &Kit, r: theme::Rhythm, slug: &str, key: String, n: u64, content: &str, status: CardStatus) -> El {
    let body = crate::prose::markdown_with(k, content, &format!("proposal:{n}:body"), Wrap::Anywhere, Body::Settled, Weight::Quiet, &crate::prose::Links::default(), &super::openui::ActionTarget::ReadOnly);
    let mut card = theme::conv_card(k, r).key(key).child(row().w_full().px(r.card_px).pt(r.card_py).child(text("Proposed project instructions").font(k.ty.ui_medium).color(k.c.text_base))).child(
        col().w_full().px(r.card_px).py(8.0).child(col().w_full().max_h(220.0).min_h(0.0).scroll(ScrollSpec::default()).child(body)),
    );
    let footer = match status {
        CardStatus::Open => {
            let (a, d) = (slug.to_owned(), slug.to_owned());
            row().w_full().px(14.0).pb(12.0).gap(8.0).flex_wrap().center_y().justify_end()
                .child(Button::new("Dismiss").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| s.send(Command::ApplyProposal { slug: d.clone(), entry: n, apply: false })).build(k).label(format!("Dismiss proposal {n}")).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("proposal:{n}:dismiss")))
                .child(Button::new("Apply").variant(ButtonVariant::Contrast).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| s.send(Command::ApplyProposal { slug: a.clone(), entry: n, apply: true })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("proposal:{n}:apply")))
        }
        CardStatus::Applied => row().w_full().px(14.0).pb(12.0).child(theme::faint(k, "Applied")),
        CardStatus::Accepted | CardStatus::Dismissed | CardStatus::Replaced | CardStatus::Started | CardStatus::Undone => {
            row().w_full().px(14.0).pb(12.0).child(theme::faint(k, "Dismissed"))
        }
    };
    card = card.child(footer);
    card
}

fn routing_proposal_footer(k: &Kit, slug: &str, n: u64, status: CardStatus) -> El {
    match status {
        CardStatus::Open => {
            let (a, d) = (slug.to_owned(), slug.to_owned());
            row().w_full().px(14.0).pb(12.0).gap(8.0).flex_wrap().center_y().justify_end()
                .child(Button::new("Dismiss").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).help("Dismiss this routing proposal for 30 days")
                    .on_press(move |s: &mut UiState| s.send(Command::ApplyProposal { slug: d.clone(), entry: n, apply: false }))
                    .build(k).label(format!("Dismiss routing proposal {n}")).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("routing-proposal:{n}:dismiss")))
                .child(Button::new("Apply").variant(ButtonVariant::Contrast).control_size(ControlSize::Regular).help("Append this rule to routing/rules.md")
                    .on_press(move |s: &mut UiState| s.send(Command::ApplyProposal { slug: a.clone(), entry: n, apply: true }))
                    .build(k).label(format!("Apply routing proposal {n}")).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("routing-proposal:{n}:apply")))
        }
        CardStatus::Applied => {
            let u = slug.to_owned();
            row().w_full().px(14.0).pb(12.0).gap(8.0).center_y()
                .child(theme::faint(k, "Applied to routing/rules.md")).child(spacer())
                .child(Button::new("Undo").variant(ButtonVariant::Ghost).control_size(ControlSize::Small)
                    .on_press(move |s: &mut UiState| s.send(Command::Routing { slug: u.clone(), op: loom_core::routing::RoutingOp::UndoProposal { entry: n } }))
                    .build(k).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("routing-proposal:{n}:undo")))
        }
        CardStatus::Undone => row().w_full().px(14.0).pb(12.0).child(theme::faint(k, "Undone")),
        CardStatus::Accepted | CardStatus::Dismissed | CardStatus::Replaced | CardStatus::Started => row().w_full().px(14.0).pb(12.0).child(theme::faint(k, "Dismissed · 30d cooldown")),
    }
}

/// Calm local-routing proposal card (effort calibration or new-model adoption); applies to
/// `projects/<slug>/routing/rules.md` with `HistoryBatch` Undo or dismisses with a 30-day cooldown.
#[expect(clippy::too_many_arguments, reason = "mirrors proposal() with routing-specific card fields")]
fn routing_proposal(k: &Kit, r: theme::Rhythm, slug: &str, key: String, n: u64, kind: &str, evidence: &str, summary: &str, rule_line: &str, status: CardStatus) -> El {
    let badge_ink = if kind.eq_ignore_ascii_case("Model adoption") { k.c.success.icon } else { theme::state_color(k, DisplayState::Working) };
    let head = row().w_full().px(14.0).pt(12.0).gap(8.0).center_y()
        .child(text("Proposed routing rule").font(k.ty.ui_medium).color(k.c.text_base)).child(spacer())
        .children((!kind.is_empty()).then(|| theme::pill(k, kind.to_owned(), badge_ink)))
        .children((!evidence.is_empty()).then(|| text(evidence.to_owned()).font(k.ty.mono).color(k.c.text_faint)));
    let body = col().w_full().px(14.0).py(8.0).gap(8.0)
        .child(text(summary.to_owned()).font(k.ty.text_xsmall).color(k.c.text_muted).wrap())
        .children((!rule_line.is_empty()).then(|| col().w_full().padding(10.0).radius(k.radius.md).fill(k.c.layer_01).border(1.0, k.c.border_weak).child(text(rule_line.to_owned()).font(k.ty.mono).color(k.c.text_base).wrap())));
    theme::conv_card(k, r).key(key).child(head).child(body).child(routing_proposal_footer(k, slug, n, status))
}

/// True once a remote-op card has settled because its PR/branch merged (F07).
fn remote_op_settled_merged(s: &UiState, op: &loom_core::remote::RemoteOpRecord) -> bool {
    use loom_core::pr::PrState;
    use loom_core::remote::{RemoteOpKind, RemoteOpStatus};
    match op.status {
        RemoteOpStatus::Done => matches!(op.op, RemoteOpKind::MergePr | RemoteOpKind::Land),
        RemoteOpStatus::Stale => {
            op.thread.as_deref().and_then(|tid| s.thread(tid)).is_some_and(|t| t.git.landed || t.pr.as_ref().is_some_and(|p| p.state == PrState::Merged))
                || op.result.as_deref().is_some_and(|r| r.starts_with("Merged PR #") || r.starts_with("Merged "))
        }
        RemoteOpStatus::Open | RemoteOpStatus::Running | RemoteOpStatus::Dismissed | RemoteOpStatus::Replaced | RemoteOpStatus::Failed | RemoteOpStatus::Uncertain => false,
    }
}

fn remote_op_pills(k: &Kit, n: u64, op: &loom_core::remote::RemoteOpRecord, settled_merged: bool) -> Option<El> {
    use loom_core::pr::PrState;
    use loom_core::remote::{PushRelation, RemoteOpKind, RemoteOpStatus};
    let is_live = matches!(op.status, RemoteOpStatus::Open | RemoteOpStatus::Running);
    let mut pills = row().key(format!("remote-op:{n}:pills")).gap(6.0).center_y();
    let mut has_pills = false;
    let mut items: Vec<(String, rune::Color)> = Vec::new();
    if op.relation == Some(PushRelation::Rewrite) { items.push(("Force push".into(), k.c.danger.icon)); }
    if op.op == RemoteOpKind::Push && op.sign_and_ready { items.push(("PR only · won't merge".into(), theme::state_color(k, DisplayState::Working))); }
    if is_live && matches!(op.op, RemoteOpKind::MergePr | RemoteOpKind::Land) { items.push(("Irreversible".into(), k.c.warning.icon)); }
    if let Some(p) = &op.pr {
        let state = if settled_merged { PrState::Merged } else { p.state };
        let (lbl, ink) = match state {
            PrState::Draft => (format!("PR #{} draft", p.number), k.c.warning.icon),
            PrState::Open => (format!("PR #{} open", p.number), k.c.success.icon),
            PrState::Merged => (format!("PR #{} merged", p.number), k.c.success.icon),
            PrState::Closed => (format!("PR #{} closed", p.number), k.c.text_muted),
        };
        items.push((lbl, ink));
        if is_live && op.op == RemoteOpKind::MergePr && state == PrState::Open {
            if !p.failing_checks.is_empty() { items.push(("CI failing".into(), k.c.danger.icon)); }
            else if p.review.as_deref() == Some("Changes requested") { items.push(("Changes requested".into(), k.c.warning.icon)); }
            else if !p.pending_checks.is_empty() { items.push((format!("CI {}/{}", p.passed_checks, p.ci_total()), theme::state_color(k, DisplayState::Working))); }
            else if p.ci_total() > 0 && p.review.as_deref() == Some("Approved") { items.push((format!("CI {}/{} · Approved", p.passed_checks, p.ci_total()), k.c.success.icon)); }
            else if p.ci_total() > 0 { items.push((format!("CI {}/{}", p.passed_checks, p.ci_total()), k.c.success.icon)); }
            else if p.review.as_deref() == Some("Approved") { items.push(("Approved".into(), k.c.success.icon)); }
        }
    }
    for (lbl, ink) in items { pills = pills.child(theme::pill(k, &lbl, ink)); has_pills = true; }
    has_pills.then_some(pills)
}

fn remote_op_well(k: &Kit, n: u64, op: &loom_core::remote::RemoteOpRecord, two_step: bool) -> El {
    use loom_core::pr::PrState;
    use loom_core::remote::{PushRelation, RemoteOpKind};
    let sign_push = op.op == RemoteOpKind::Push && op.sign_and_ready;
    let is_rewrite = op.relation == Some(PushRelation::Rewrite);
    let mut well = col()
        .w_full()
        .padding(10.0)
        .gap(4.0)
        .radius(k.radius.md)
        .fill(k.c.layer_02.alpha(0.55))
        .border(1.0, k.c.border_weak)
        .child(theme::faint(k, format!("Repository: {} ({})", op.repo, op.base)).wrap());
    if let Some(branch) = &op.branch {
        let head_short = op.head.as_deref().map(|h| &h[..h.len().min(7)]).unwrap_or("—");
        let sign_note = if sign_push && op.unsigned_commits > 0 {
            format!(" · {} to sign", loom_core::words::plural(op.unsigned_commits, "commit"))
        } else if op.op == RemoteOpKind::MergePr && op.unsigned_commits == 0 {
            " (already signed)".to_owned()
        } else {
            String::new()
        };
        well = well.child(theme::tech(k, format!("Branch: {branch} @ {head_short}{sign_note}")).wrap_anywhere());
    }
    if sign_push && op.unsettled_safeguards.is_empty() && op.blocker.is_none() {
        let action_note = match &op.pr {
            Some(p) if p.state == PrState::Draft => format!("✓ Safeguards verified · Marks PR #{} ready for review", p.number),
            Some(p) if p.state == PrState::Open => format!("✓ Safeguards verified · Updates PR #{} without merging", p.number),
            _ => "✓ Safeguards verified · Opens PR as Ready for review".to_owned(),
        };
        well = well.child(text(action_note).font(k.ty.small).color(k.c.success.icon).wrap());
    }
    if op.op == RemoteOpKind::Land && two_step && op.blocker.is_none() && op.status == loom_core::remote::RemoteOpStatus::Open {
        well = well.child(text("Note: This project uses Sign & push PR. Approving this card will sign, push, and merge in one step.").font(k.ty.small).color(k.c.warning.icon).wrap());
    }
    if let Some(sync) = &op.sync {
        let l = &sync.local_oid[..sync.local_oid.len().min(7)];
        let r = &sync.remote_oid[..sync.remote_oid.len().min(7)];
        well = well.child(theme::tech(k, format!("Fast-forward: {} ({l} → {r})", loom_core::words::plural(sync.to_pull, "commit"))).wrap());
    }
    if is_rewrite {
        well = well.child(text(format!("Rewrites branch on origin with lease ({} replaced).", loom_core::words::plural(op.dropped_total, "commit"))).font(k.ty.small).color(k.c.danger.icon).wrap());
    }
    if let Some(why) = &op.blocker {
        well = well.child(text(why.clone()).key(format!("remote-op:{n}:blocked")).font(k.ty.small).color(k.c.warning.icon).wrap());
    }
    well
}

fn remote_op_open_footer(s: &UiState, k: &Kit, slug: &str, n: u64, op: &loom_core::remote::RemoteOpRecord, two_step: bool) -> El {
    use loom_core::pr::PrState;
    use loom_core::remote::{PushRelation, RemoteOpKind};
    let sign_push = op.op == RemoteOpKind::Push && op.sign_and_ready;
    let is_rewrite = op.relation == Some(PushRelation::Rewrite);
    let is_draft = op.pr.as_ref().is_some_and(|p| p.state == PrState::Draft);
    let is_unsettled = (matches!(op.op, RemoteOpKind::MergePr | RemoteOpKind::Land) || sign_push) && !op.unsettled_safeguards.is_empty();
    let (sl_d, id_d) = (slug.to_owned(), op.id.clone());
    let (sl_a, id_a) = (slug.to_owned(), op.id.clone());
    let primary_label = match op.op {
        RemoteOpKind::Push if sign_push => "Sign & push PR".to_owned(),
        RemoteOpKind::Push if is_rewrite => "Force push".to_owned(),
        RemoteOpKind::Push => "Push".to_owned(),
        RemoteOpKind::MergePr => match &op.pr { Some(p) => format!("Merge PR #{}", p.number), None => "Merge PR".to_owned() },
        RemoteOpKind::Land => "Land".to_owned(),
        RemoteOpKind::SyncBase => format!("Update {}", op.base),
    };
    let thread_live = op.thread.as_deref().is_none_or(|tid| {
        s.thread(tid).is_some_and(|t| t.state.kind() != StateKind::Resolved && !t.git.landed && !t.pr.as_ref().is_some_and(|p| matches!(p.state, PrState::Merged | PrState::Closed)))
    });
    let can = op.can_approve() && thread_live;
    let thread_done = op.thread.as_deref().and_then(|tid| s.thread(tid)).is_some_and(|t| t.state.kind() == StateKind::ReadyForReview);
    let offer_mark_ready = matches!(op.op, RemoteOpKind::MergePr | RemoteOpKind::Land) && is_draft && !is_unsettled && thread_done;
    let land_caution = op.op == RemoteOpKind::Land && two_step;
    let danger_rewrite = is_rewrite && !sign_push;
    let (label, is_primary_fill, is_danger_fill, disabled, help, btn_key, mark_ready_tid) = if offer_mark_ready && let Some(tid) = &op.thread {
        ("Mark ready".to_owned(), true, false, false, "Mark this draft pull request ready for review on GitHub", format!("remote-op:{n}:mark-ready"), Some(tid.clone()))
    } else {
        (primary_label, can && !danger_rewrite && !land_caution, can && danger_rewrite, !can, "Approve and execute this pinned remote operation", format!("remote-op:{n}:approve"), None)
    };
    let variant = if is_danger_fill { ButtonVariant::Danger } else if is_primary_fill { ButtonVariant::Contrast } else { ButtonVariant::Outline };
    let dismiss_btn = Button::new("Dismiss")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .on_press(move |s: &mut UiState| s.press_respond_remote(&sl_d, &id_d, false))
        .build(k)
        .label(format!("Dismiss remote action {n}"))
        .press_scale(theme::motion::PRESS_SCALE)
        .key(format!("remote-op:{n}:dismiss"));
    let approve_btn = Button::new(label)
        .variant(variant)
        .control_size(ControlSize::Regular)
        .disabled(disabled)
        .help(help)
        .on_press(move |s: &mut UiState| {
            if let Some(ref tid) = mark_ready_tid { s.press_mark_pr_ready(&sl_a, tid); } else { s.press_respond_remote(&sl_a, &id_a, true); }
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(btn_key);
    row().w_full().px(14.0).pb(12.0).gap(8.0).flex_wrap().center_y().child(theme::faint(k, "Nothing runs until you approve.").wrap().grow(1.0).shrink().min_w(0.0)).child(dismiss_btn).child(approve_btn)
}

/// Gated Coordinator remote-write confirmation card (`push`, `merge_pr`, `land`, `sync_base`).
/// Enforces hard safeguard gating (no bypass), Draft PR refusal, and exact OID pin display.
fn remote_op_card(s: &UiState, k: &Kit, slug: &str, key: String, n: u64, op_id: &str, fallback: &str) -> El {
    let r = theme::rhythm_from_kit(k);
    use loom_core::pr::PrState;
    use loom_core::remote::{PushRelation, RemoteOpKind, RemoteOpStatus};
    let Some(op) = s.views.get(slug).and_then(|v| v.remote_ops.iter().find(|o| o.id == op_id)) else {
        return row().key(key).w_full().child(theme::faint(k, fallback.to_owned()).wrap());
    };
    let target = op.thread_title.as_deref().unwrap_or(&op.repo);
    let two_step = s.project().is_some_and(|p| s.effective(p).pr_landing_mode == PrLandingMode::SignAndPushPr);
    let sign_push = op.op == RemoteOpKind::Push && op.sign_and_ready;
    let heading = match op.op {
        RemoteOpKind::Push if sign_push => format!("Sign & push PR · {target}"),
        RemoteOpKind::Push => format!("Push · {target}"),
        RemoteOpKind::MergePr => match &op.pr { Some(p) => format!("Merge PR #{} · {target}", p.number), None => format!("Merge PR · {target}") },
        RemoteOpKind::Land => format!("Land · {target}"),
        RemoteOpKind::SyncBase => format!("Sync {} · {}", op.base, op.repo),
    };
    let is_rewrite = op.relation == Some(PushRelation::Rewrite);
    let is_draft = op.pr.as_ref().is_some_and(|p| p.state == PrState::Draft);
    let is_unsettled = (matches!(op.op, RemoteOpKind::MergePr | RemoteOpKind::Land) || sign_push) && !op.unsettled_safeguards.is_empty();
    let settled_merged = remote_op_settled_merged(s, op);
    let tile_ink = match op.status {
        _ if settled_merged => k.c.success.icon,
        RemoteOpStatus::Done => k.c.success.icon,
        RemoteOpStatus::Failed => k.c.danger.icon,
        RemoteOpStatus::Stale | RemoteOpStatus::Uncertain => k.c.warning.icon,
        RemoteOpStatus::Open | RemoteOpStatus::Running | RemoteOpStatus::Dismissed | RemoteOpStatus::Replaced => {
            if is_unsettled || (is_draft && !sign_push) || op.blocker.is_some() { k.c.warning.icon }
            else if is_rewrite && !sign_push { k.c.danger.icon }
            else if op.op == RemoteOpKind::MergePr && op.pr.as_ref().is_some_and(|p| p.is_ready_to_merge()) { k.c.success.icon }
            else { theme::state_color(k, DisplayState::Working) }
        }
    };
    let title_text = text(heading.clone()).key(format!("remote-op:{n}:title")).font(k.ty.ui_medium).color(k.c.text_base);
    let title_el = match op.thread.as_deref() {
        Some(tid) => trunc::thread_title(title_text, trunc::Mode::End(1), &heading, tid),
        None => trunc::end(title_text, heading.clone()),
    }.grow(1.0).shrink().min_w(0.0);
    let head_row = row().key(format!("remote-op:{n}:head")).w_full().min_w(0.0).gap(8.0).center_y().child(title_el).children(remote_op_pills(k, n, op, settled_merged));
    let body = col().key(format!("remote-op:{n}")).role("group").label(heading).w_full().px(14.0).pt(12.0).pb(8.0).gap(8.0)
        .child(row().w_full().gap(10.0).items_start().child(theme::state_tile(k, &theme::BRANCH, tile_ink)).child(col().grow(1.0).shrink().min_w(0.0).gap(2.0).child(head_row).children(op.reason.as_ref().map(|r| theme::faint(k, format!("Coordinator: {r}")).wrap()))))
        .child(remote_op_well(k, n, op, two_step));
    let receipt = |msg: String, ink: rune::Color| row().w_full().px(14.0).pb(12.0).child(text(msg).key(format!("remote-op:{n}:receipt")).font(k.ty.caption()).color(ink).wrap());
    let footer = match op.status {
        _ if settled_merged => receipt(op.result.clone().unwrap_or_else(|| "Merged.".into()), k.c.success.icon),
        RemoteOpStatus::Open => remote_op_open_footer(s, k, slug, n, op, two_step),
        RemoteOpStatus::Running => row().w_full().px(14.0).pb(12.0).child(theme::faint(k, "Running remote operation…")),
        RemoteOpStatus::Done => receipt(op.result.clone().unwrap_or_else(|| "Completed.".into()), k.c.success.icon),
        RemoteOpStatus::Dismissed => row().w_full().px(14.0).pb(12.0).child(theme::faint(k, "Dismissed")),
        RemoteOpStatus::Replaced => row().w_full().px(14.0).pb(12.0).child(theme::faint(k, "Replaced by a newer preview")),
        RemoteOpStatus::Stale | RemoteOpStatus::Failed | RemoteOpStatus::Uncertain => receipt(op.result.clone().unwrap_or_else(|| "Branch moved since preview.".into()), k.c.warning.icon),
    };
    theme::conv_card(k, r).key(key).child(body).child(footer)
}

fn format_pq_duration(ms: Option<u64>) -> Option<String> {
    let ms = ms?;
    Some(if ms < 1_000 { format!("{ms}ms") } else { format!("{:.1}s", ms as f64 / 1000.0) })
}

fn pq_kv_row(k: &Kit, label: &str, value: String) -> El {
    row()
        .w_full()
        .gap(8.0)
        .items_start()
        .child(text(label.to_owned()).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_faint).w(68.0).nowrap())
        .child(text(value).font(k.ty.text_xsmall).color(k.c.text_muted).wrap_anywhere().grow(1.0).shrink().min_w(0.0))
}

fn reply_btn(k: &Kit, key: String, n: u64, target: crate::state::CoordReplyTarget) -> El {
    let a11y = format!("Reply to {} ({n})", target.target_name);
    let tip = format!("Reply to {} (read-only follow-up, depth 1)", target.target_name);
    k.interactive(row().key(key).min_h(24.0).px(8.0).center_y().radius(k.radius.sm).role("button").label(a11y).help(tip).focusable(true)
        .on_press(move |s: &mut UiState, tx: &mut Tx| { s.start_coord_reply(target.clone()); tx.focus("composer-input", false); })
        .child(text("Reply").font(k.ty.text_xsmall_medium).color(k.c.text_muted))).press_scale(theme::motion::PRESS_SCALE).group_opacity(0.0, 1.0)
}

fn pq_thread_pills(s: &UiState, k: &Kit, n: u64, refs: &[RemoteThreadRef], proj_name: &str) -> Option<El> {
    if refs.is_empty() { return None; }
    let mut bar = row().key(format!("pq:{n}:threads")).w_full().pl(6.0).gap(6.0).flex_wrap().center_y();
    for (i, r) in refs.iter().enumerate() {
        let live = s.views.get(&r.project_slug).and_then(|v| v.threads.iter().find(|t| t.id == r.thread_id));
        let title = live.map_or_else(|| r.title.clone(), |t| t.title.clone());
        let ink = live.map_or(k.c.text_accent, |t| theme::state_color(k, DisplayState::of(&t.state)));
        let (pslug, tid) = (r.project_slug.clone(), r.thread_id.clone());
        let pill = row().key(format!("pq:{n}:thread:{i}")).min_h(24.0).px(9.0).gap(6.0).center_y().radius(10.0)
            .fill(k.c.layer_01).border(1.0, k.c.border_weak).role("button")
            .label(format!("Open {title} in {proj_name}")).help(format!("Switch to {proj_name} and open {title}")).focusable(true)
            .on_press(move |s: &mut UiState, tx: &mut Tx| { tx.instant(); s.open_remote_thread(&pslug, &tid); })
            .child(theme::dot(ink))
            .child(trunc::end(text(title.clone()).font(k.ty.text_xsmall_medium).color(k.c.text_base), title).max_w(280.0))
            .child(text(format!("· {proj_name}")).font(k.ty.text_xsmall).color(k.c.text_faint).nowrap());
        bar = bar.child(k.interactive(pill).press_scale(theme::motion::PRESS_SCALE));
    }
    Some(bar)
}

struct PqReceiptSpec<'a> {
    n: u64, qid: &'a str, open: bool, row_key: String, lead: El, title: String,
    question: String, meta: Option<String>, reply: Option<crate::state::CoordReplyTarget>, threads: Option<El>, detail: El,
}

fn pq_receipt_line(k: &Kit, sp: PqReceiptSpec<'_>) -> El {
    let qid_toggle = sp.qid.to_owned();
    let row_key_pin = sp.row_key.clone();
    let a11y_label = format!("{} · {}", sp.title, sp.question);
    let mut trigger = row()
        .key(sp.row_key).min_h(24.0).px(6.0).py(2.0).gap(6.0).center_y().radius(k.radius.sm)
        .role("button").label(a11y_label)
        .help(if sp.open { "Collapse cross-project receipt" } else { "Expand cross-project receipt" })
        .expanded(sp.open).focusable(true)
        .on_press(move |s: &mut UiState, tx: &mut Tx| {
            tx.keep_on_screen(&row_key_pin);
            if !s.project_query_open.remove(&qid_toggle) { s.project_query_open.insert(qid_toggle.clone()); }
        })
        .child(sp.lead)
        .child(text(sp.title).font(k.ty.text_xsmall_medium).color(k.c.text_muted).nowrap())
        .child(text("·").font(k.ty.text_xsmall).color(k.c.text_faint).nowrap().a11y_hidden())
        .child(trunc::end(text(format!("“{}”", sp.question)).font(k.ty.text_xsmall).color(k.c.text_faint), sp.question).grow(1.0).shrink().min_w(0.0));
    if let Some(m) = sp.meta { trigger = trigger.child(theme::tech(k, m).nowrap()); }
    trigger = trigger.child(rune::icon(if sp.open { &theme::CHEVRON_DOWN } else { &theme::CHEVRON }, 12.0).color(k.c.icon_muted).a11y_hidden());
    let head = row().w_full().gap(4.0).center_y().hover_group()
        .child(k.interactive(trigger).grow(1.0).shrink().min_w(0.0))
        .children(sp.reply.map(|rt| reply_btn(k, format!("pq:{}:reply", sp.n), sp.n, rt)));
    let mut out = col().w_full().gap(6.0).child(head).children(sp.threads);
    if sp.open {
        out = out.child(col().key(format!("pq:{}:detail", sp.n)).w_full().px(12.0).py(10.0).gap(6.0).radius(k.radius.md).fill(theme::rail(k)).border(1.0, k.c.border_weak).child(sp.detail));
    }
    out
}

fn pq_incoming_receipt(s: &UiState, k: &Kit, key: String, n: u64, q: &ProjectQueryRecord, open: bool) -> El {
    let mut meta = "read-only".to_owned();
    if let Some(d) = format_pq_duration(q.duration_ms) { meta.push_str(&format!(" · {d}")); }
    let mut det = col().w_full().gap(5.0).child(pq_kv_row(k, "Question", q.question.clone()));
    if let Some(ans) = &q.answer { det = det.child(pq_kv_row(k, "Replied", ans.clone())); }
    let read_str = if q.sources.is_empty() { "Context only (no files modified)".to_owned() } else { format!("{} (no files modified)", q.sources.join(", ")) };
    det = det.child(pq_kv_row(k, "Read", read_str)).child(pq_kv_row(k, "Notice", format!("Did not set {}'s unread dot or wake its Coordinator.", q.to_name)));
    let lead = row().gap(5.0).center_y().child(text("←").font(k.ty.text_xsmall).color(k.c.text_faint).a11y_hidden()).child(crate::icons::icon(k, &q.from_icon, 16.0));
    let reply = Some(crate::state::CoordReplyTarget { target_slug: Some(q.from_slug.clone()), target_name: q.from_name.clone(), target_icon: q.from_icon.clone(), reply_to: Some(q.id.clone()), quote: q.question.clone() });
    let threads = pq_thread_pills(s, k, n, &q.referenced_threads, &q.to_name);
    col().key(key).w_full().child(pq_receipt_line(k, PqReceiptSpec { n, qid: &q.id, open, row_key: format!("pq:{n}:incoming"), lead, title: format!("{} asked", q.from_name), question: q.question.clone(), meta: Some(meta), reply, threads, detail: det }))
}

fn pq_pending_card(s: &UiState, k: &Kit, r: theme::Rhythm, slug: &str, key: String, n: u64, q: &ProjectQueryRecord) -> El {
    use loom_core::model::ProjectQueryAction;
    let ink = theme::state_color(k, DisplayState::WaitingOnYou);
    let (lead_verb, sub_text, btn_label, note_text) = match &q.action {
        None => (
            if q.ask_every_time { "Send message to" } else { "Send first message to" },
            format!("Read-only lookup · {}'s plan, memory, library & repos (no files changed)", q.to_name), "Send message",
            format!("Billed to {} · max depth 1 · you can turn messaging off in Project Settings.", q.from_name),
        ),
        Some(ProjectQueryAction::SpawnThread { repo, kind, .. }) => (
            "Start thread in",
            format!("Cross-project write · starts a {} thread in {}{}", match kind.as_deref() { Some("code") => "new code", Some("research") => "new research", _ => "new" }, q.to_name, repo.as_deref().map(|r| format!(" ({r})")).unwrap_or_default()),
            "Start thread", format!("Requires explicit confirmation every time · respects {} › Project Settings › Workflow.", q.to_name),
        ),
        Some(ProjectQueryAction::OpenThreadInProject { .. }) => (
            "Open thread in", format!("Cross-project navigation · opens existing thread in {} (no files changed)", q.to_name),
            "Open thread", format!("Requires explicit confirmation · respects {} › Project Settings › Workflow.", q.to_name),
        ),
    };
    let checked = q.action.is_none() && !q.ask_every_time && s.project_query_trust.contains(&q.id);
    let title_row = row().w_full().gap(6.0).flex_wrap().center_y()
        .child(text(lead_verb).font(k.ty.ui_medium).color(k.c.text_base))
        .child(crate::icons::icon(k, &q.to_icon, 20.0))
        .child(text(format!("{}?", q.to_name)).key(format!("pq:{n}:target")).font(k.ty.ui_medium).color(k.c.text_base))
        .child(theme::pill(k, "Waiting on you", ink));
    let sub = text(sub_text).font(k.ty.text_xsmall).color(k.c.text_muted).wrap();
    let head = row().w_full().gap(12.0).items_start().child(theme::state_tile(k, &theme::EXCHANGE, ink).key(format!("pq:{n}:tile"))).child(col().grow(1.0).shrink().min_w(0.0).gap(2.0).child(title_row).child(sub));
    let q_style = rune::TextStyle { size: 12.5, line_height: 18.5, ..k.ty.text_xsmall };
    let mut quote = col().key(format!("pq:{n}:quote")).w_full().px(12.0).py(10.0).gap(4.0).radius(k.radius.md).fill(theme::rail(k)).border(1.0, k.c.border_weak);
    match &q.action {
        None => { quote = quote.child(text(q.question.clone()).key(format!("pq:{n}:quote-text")).font(q_style).color(k.c.text_base).wrap_anywhere()); }
        Some(ProjectQueryAction::SpawnThread { title, prompt, .. }) => {
            quote = quote.child(text(title.clone()).font(k.ty.ui_medium).color(k.c.text_base).wrap()).child(text(prompt.clone()).key(format!("pq:{n}:quote-text")).font(q_style).color(k.c.text_muted).wrap_anywhere());
        }
        Some(ProjectQueryAction::OpenThreadInProject { title, .. }) => {
            quote = quote.child(text(title.clone()).key(format!("pq:{n}:quote-text")).font(k.ty.ui_medium).color(k.c.text_base).wrap());
            if !q.question.is_empty() && q.question != *title { quote = quote.child(text(q.question.clone()).font(q_style).color(k.c.text_muted).wrap_anywhere()); }
        }
    }
    let scope_note = text(note_text).font(k.ty.caption()).color(k.c.text_faint).wrap();
    let ((sl_a, id_a), (sl_c, id_c), is_act) = ((slug.to_owned(), q.id.clone()), (slug.to_owned(), q.id.clone()), q.action.is_some());
    let send_btn = Button::new(btn_label).variant(ButtonVariant::Contrast).control_size(ControlSize::Regular)
        .on_press(move |s: &mut UiState| { let trust = !is_act && s.project_query_trust.contains(&id_a); s.press_respond_project_query(&sl_a, &id_a, Some(trust)); })
        .build(k).label(format!("{btn_label} in {}", q.to_name)).press_scale(theme::motion::PRESS_SCALE).key(format!("pq:{n}:send"));
    let cancel_btn = Button::new("Cancel").variant(ButtonVariant::Outline).control_size(ControlSize::Regular)
        .on_press(move |s: &mut UiState| s.press_respond_project_query(&sl_c, &id_c, None))
        .build(k).label(format!("Cancel action for {}", q.to_name)).press_scale(theme::motion::PRESS_SCALE).key(format!("pq:{n}:cancel"));
    let mut actions = row().w_full().gap(8.0).flex_wrap().center_y().child(send_btn).child(cancel_btn);
    if q.action.is_none() && !q.ask_every_time {
        let id_t = q.id.clone();
        let chk = Checkbox::new(checked).label(format!("Always allow {} → {}", q.from_name, q.to_name))
            .on_toggle(move |s: &mut UiState| { if !s.project_query_trust.remove(&id_t) { s.project_query_trust.insert(id_t.clone()); } })
            .build(k).key(format!("pq:{n}:trust"));
        actions = actions.child(spacer()).child(chk);
    }
    theme::conv_card(k, r).key(key).child(col().key(format!("pq:{n}")).role("group").label(format!("{lead_verb} {}?", q.to_name)).w_full().px(14.0).py(12.0).gap(10.0).child(head).child(quote).child(scope_note).child(actions))
}

fn pq_done_receipt(s: &UiState, k: &Kit, key: String, n: u64, q: &ProjectQueryRecord, open: bool) -> El {
    use loom_core::model::ProjectQueryAction;
    let lead = row().gap(5.0).center_y().child(rune::icon(&rune_kit::glyphs::CHECK, 14.0).color(k.c.success.icon).a11y_hidden()).child(crate::icons::icon(k, &q.to_icon, 16.0));
    if let Some(act) = &q.action {
        let (title, preview, mut det, jump) = match act {
            ProjectQueryAction::SpawnThread { title, prompt, spawned_tid, .. } => (format!("Started thread in {}", q.to_name), title.clone(), col().w_full().gap(5.0).child(pq_kv_row(k, "Thread", title.clone())).child(pq_kv_row(k, "Prompt", prompt.clone())), spawned_tid.clone()),
            ProjectQueryAction::OpenThreadInProject { tid, title } => (format!("Opened in {}", q.to_name), title.clone(), col().w_full().gap(5.0).child(pq_kv_row(k, "Thread", title.clone())).child(pq_kv_row(k, "Reason", q.question.clone())), Some(tid.clone())),
        };
        if let Some(tid) = jump {
            let (tsl, ttid) = (q.to_slug.clone(), tid);
            det = det.child(row().w_full().pt(2.0).child(Button::new(format!("Open in {}", q.to_name)).variant(ButtonVariant::Outline).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| { s.select_project(&tsl); s.open_thread(&ttid); }).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("pq:{n}:open-thread"))));
        }
        return col().key(key).w_full().child(pq_receipt_line(k, PqReceiptSpec { n, qid: &q.id, open, row_key: format!("pq:{n}:receipt"), lead, title, question: preview, meta: None, reply: None, threads: None, detail: det }));
    }
    let mut det = col().w_full().gap(5.0).child(pq_kv_row(k, "Sent", q.question.clone()));
    if let Some(ans) = &q.answer { det = det.child(pq_kv_row(k, "Answer", ans.clone())); }
    if !q.sources.is_empty() { det = det.child(pq_kv_row(k, "Sources", q.sources.join(", "))); }
    let usage = match (q.total_tokens, q.cost_usd) {
        (Some(tok), Some(cost)) => Some(format!("{tok} tok · ${cost:.3} (billed to {})", q.from_name)),
        (Some(tok), None) => Some(format!("{tok} tok (billed to {})", q.from_name)),
        (None, Some(cost)) => Some(format!("${cost:.3} (billed to {})", q.from_name)),
        (None, None) => None,
    };
    if let Some(u) = usage { det = det.child(pq_kv_row(k, "Usage", u)); }
    let quote = q.answer.clone().unwrap_or_else(|| q.question.clone());
    let reply = Some(crate::state::CoordReplyTarget { target_slug: Some(q.to_slug.clone()), target_name: q.to_name.clone(), target_icon: q.to_icon.clone(), reply_to: Some(q.id.clone()), quote });
    let threads = pq_thread_pills(s, k, n, &q.referenced_threads, &q.to_name);
    col().key(key).w_full().child(pq_receipt_line(k, PqReceiptSpec { n, qid: &q.id, open, row_key: format!("pq:{n}:receipt"), lead, title: format!("Asked {}", q.to_name), question: q.question.clone(), meta: format_pq_duration(q.duration_ms), reply, threads, detail: det }))
}

fn pq_blocked_card(s: &UiState, k: &Kit, r: theme::Rhythm, key: String, n: u64, q: &ProjectQueryRecord) -> El {
    let reason = q.error.clone().unwrap_or_else(|| format!("Cross-project messaging is turned off for {}.", q.to_name));
    let mut body = col().key(format!("pq:{n}:blocked")).role("group").label(format!("Cross-project messaging blocked for {}", q.to_name)).w_full().px(14.0).py(12.0).gap(10.0)
        .child(row().w_full().gap(12.0).items_start().child(theme::state_tile(k, &theme::EXCHANGE, k.c.danger.icon)).child(col().grow(1.0).shrink().min_w(0.0).gap(2.0).child(text(format!("Cross-project messaging is turned off for {}", q.to_name)).font(k.ty.ui_medium).color(k.c.text_base).wrap()).child(text(reason).font(k.ty.text_xsmall).color(k.c.text_muted).wrap())));
    if !q.to_slug.is_empty() && s.projects.iter().any(|p| p.slug == q.to_slug) {
        let tsl = q.to_slug.clone();
        body = body.child(row().w_full().child(Button::new(format!("Open {} Settings", q.to_name)).variant(ButtonVariant::Outline).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| s.open_project_workflow_settings(&tsl)).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("pq:{n}:open-settings"))));
    }
    theme::conv_card(k, r).key(key).child(body)
}

/// Cross-project Coordinator query surface (Card B, static in-flight row, 24 pt receipts, Blocked).
fn project_query_card(s: &UiState, k: &Kit, slug: &str, key: String, n: u64, query_id: &str, fallback: &str) -> El {
    let r = theme::rhythm_from_kit(k);
    let Some(q) = s.views.get(slug).and_then(|v| v.project_queries.iter().find(|x| x.id == query_id)) else {
        return row().key(key).w_full().child(theme::faint(k, fallback.to_owned()).wrap());
    };
    let open = s.project_query_open.contains(&q.id);
    if q.direction == ProjectQueryDirection::Incoming { return pq_incoming_receipt(s, k, key, n, q, open); }
    match q.status {
        ProjectQueryStatus::Pending => pq_pending_card(s, k, r, slug, key, n, q),
        ProjectQueryStatus::Running => theme::conv_card(k, r).key(key).child(
            row().key(format!("pq:{n}:inflight")).w_full().px(12.0).py(8.0).gap(8.0).center_y()
                .child(theme::dot(k.c.text_accent)).child(crate::icons::icon(k, &q.to_icon, 20.0))
                .child(text(format!("Waiting on {}", q.to_name)).font(k.ty.text_xsmall_medium).color(k.c.text_base).nowrap())
                .child(trunc::end(text(format!("“{}”", q.question)).font(k.ty.text_xsmall).color(k.c.text_faint), q.question.clone()).grow(1.0).shrink().min_w(0.0)),
        ),
        ProjectQueryStatus::Done => pq_done_receipt(s, k, key, n, q, open),
        ProjectQueryStatus::Cancelled => {
            let (lead, msg) = if q.started { ("Stopped", format!("Stopped mid-lookup for {} (“{}”)", q.to_name, q.question)) } else {
                match &q.action {
                    None => ("Cancelled", format!("Did not message {} (“{}”)", q.to_name, q.question)),
                    Some(loom_core::model::ProjectQueryAction::SpawnThread { title, .. }) => ("Cancelled", format!("Did not start thread in {} (“{title}”)", q.to_name)),
                    Some(loom_core::model::ProjectQueryAction::OpenThreadInProject { title, .. }) => ("Cancelled", format!("Did not open thread in {} (“{title}”)", q.to_name)),
                }
            };
            col().key(key).w_full().child(row().key(format!("pq:{n}:cancelled")).w_full().min_h(24.0).px(6.0).py(2.0).gap(6.0).center_y()
                .child(rune::icon(&rune_kit::glyphs::CLOSE, 12.0).color(k.c.icon_muted).a11y_hidden())
                .child(text(lead).font(k.ty.text_xsmall_medium).color(k.c.text_muted).nowrap())
                .child(text("·").font(k.ty.text_xsmall).color(k.c.text_faint).nowrap().a11y_hidden())
                .child(trunc::end(text(msg.clone()).font(k.ty.text_xsmall).color(k.c.text_faint), msg).grow(1.0).shrink().min_w(0.0)))
        }
        ProjectQueryStatus::Failed => {
            let err = q.error.clone().unwrap_or_else(|| if q.action.is_some() { "Action failed.".into() } else { "Lookup failed.".into() });
            let (title, k_lbl, k_val, meta) = match &q.action {
                None => (format!("Could not ask {}", q.to_name), "Sent", q.question.clone(), format_pq_duration(q.duration_ms)),
                Some(loom_core::model::ProjectQueryAction::SpawnThread { title, .. }) => (format!("Could not start thread in {}", q.to_name), "Thread", title.clone(), None),
                Some(loom_core::model::ProjectQueryAction::OpenThreadInProject { title, .. }) => (format!("Could not open thread in {}", q.to_name), "Thread", title.clone(), None),
            };
            let det = col().w_full().gap(5.0).child(pq_kv_row(k, k_lbl, k_val)).child(pq_kv_row(k, "Error", err.clone()));
            let reply = q.action.is_none().then(|| crate::state::CoordReplyTarget { target_slug: Some(q.to_slug.clone()), target_name: q.to_name.clone(), target_icon: q.to_icon.clone(), reply_to: Some(q.id.clone()), quote: q.question.clone() });
            col().key(key).w_full().child(pq_receipt_line(k, PqReceiptSpec { n, qid: &q.id, open, row_key: format!("pq:{n}:failed"), lead: rune::icon(&rune_kit::glyphs::CLOSE, 14.0).color(k.c.danger.icon).a11y_hidden(), title, question: err, meta, reply, threads: None, detail: det }))
        }
        ProjectQueryStatus::Blocked => pq_blocked_card(s, k, r, key, n, q),
    }
}

/// The manual chooser (amendment A4): shown when the coordinator's routing failed, with the
/// user's text intact, so the product stays usable.
fn route_choice(s: &UiState, k: &Kit, slug: &str, key: String, n: u64, said: &str, route: Option<&Route>) -> El {
    let r = theme::rhythm_from_kit(k);
    let mut card = theme::conv_card(k, r).key(key).child(
        col().w_full().px(r.card_px).pt(r.card_py).gap(6.0).child(text("Routing needs you").font(k.ty.ui_medium).color(k.c.text_base)).child(theme::faint(k, "The coordinator could not route this message. Choose where it goes:").wrap()).child(
            col().w_full().px(10.0).py(8.0).radius(k.radius.md).fill(k.c.layer_02).child(text(said.to_owned()).font(k.ty.text_xsmall).color(k.c.text_base).wrap_anywhere()),
        ),
    );
    if let Some(route) = route {
        let done = match route {
            Route::AnswerHere => "Asked the coordinator to answer here".to_owned(),
            Route::NewThread => "Started a new thread".to_owned(),
            Route::Existing(tid) => format!("Sent to {}", s.thread(tid).map_or(tid.as_str(), |t| t.title.as_str())),
        };
        return card.child(row().w_full().px(14.0).py(10.0).child(trunc::end(theme::faint(k, done.clone()).key(format!("route:{n}:done")), done)));
    }
    let (a, b) = (slug.to_owned(), slug.to_owned());
    let picking = s.route_pick == Some(n);
    let mut buttons = row().w_full().px(14.0).py(10.0).gap(8.0).flex_wrap().center_y()
        .child(Button::new("Answer here").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| s.send(Command::RouteChoice { slug: a.clone(), entry: n, choice: Route::AnswerHere })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("route:{n}:answer")))
        .child(Button::new("New thread").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| s.send(Command::RouteChoice { slug: b.clone(), entry: n, choice: Route::NewThread })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("route:{n}:new")));
    let open: Vec<&ThreadMeta> = s.view().map(|v| v.threads.iter().filter(|t| t.state.kind() != StateKind::Resolved).collect()).unwrap_or_default();
    if !open.is_empty() {
        buttons = buttons.child(Button::new("Existing thread…").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).expanded(picking).on_press(move |s: &mut UiState| s.route_pick = if s.route_pick == Some(n) { None } else { Some(n) }).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("route:{n}:existing")));
    }
    card = card.child(buttons);
    if picking {
        for t in open {
            let (sl, tid) = (slug.to_owned(), t.id.clone());
            card = card.child(
                k.interactive(row().w_full().px(14.0).py(7.0).gap(8.0).center_y().border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak).role("button").label(format!("Send to {}", t.title)).focusable(true).child(theme::dot(theme::state_color(k, t.display_state()))).child(trunc::thread_title(text(t.title.clone()).font(k.ty.ui).color(k.c.text_base), trunc::Mode::End(1), &t.title, &t.id).grow(1.0).shrink()))
                    .on_press(move |s: &mut UiState| {
                        s.route_pick = None;
                        s.send(Command::RouteChoice { slug: sl.clone(), entry: n, choice: Route::Existing(tid.clone()) });
                    })
                    .key(format!("route:{n}:thread:{}", t.id)),
            );
        }
    }
    card
}

fn composer_input_area(s: &UiState, k: &Kit, p: &Project, mode: loom_core::hub::SendMode, paused: bool) -> El {
    let a11y = super::slash::combobox(s, crate::compose::Target::Coordinator).or_else(|| super::mention::combobox(s, crate::compose::Target::Coordinator));
    let placeholder = if paused { "Resume the project to send messages" } else if p.goal.trim().is_empty() { "What should this project get done? Your first message becomes its goal." } else { "Ask, or describe work to hand off…" };
    let draft = super::viewer::covered_draft(s, &s.draft);
    crate::listbox::plain_composer_area(k, &draft, "Message", placeholder, paused, 1, 8, super::mention::draft_spans(s, k, &s.draft), a11y.as_ref(), |f| {
        f.on_edit(|s: &mut UiState| &mut s.draft)
            .pill_style(super::mention::chip_style(s, k))
            .pill_copy_text(super::mention::chip_copy)
            .on_input_paste(|s: &mut UiState, content: &rune::ClipboardContent, _: &mut Tx| crate::compose::take_paste(s, crate::compose::Target::Coordinator, content))
            .on_submit(move |s: &mut UiState, _: &mut Tx| s.submit(mode))
            .on_input_change(|s: &mut UiState, _: &mut Tx| {
                super::slash::edited(s, crate::compose::Target::Coordinator);
                super::mention::edited(s, crate::compose::Target::Coordinator);
                s.note_composer_edit(crate::compose::Target::Coordinator);
            })
            .on_input_key(|s: &mut UiState, ev: &rune::KeyEvent, tx: &mut Tx| {
                super::slash::key(s, crate::compose::Target::Coordinator, ev, tx)
                    || super::mention::key(s, crate::compose::Target::Coordinator, ev, tx)
                    || (ev.key == rune::Key::Escape && s.coord_reply.is_some() && { s.clear_coord_reply(); true })
                    || match crate::compose::send_mode(ev, crate::compose::Target::Coordinator) {
                        Some(mode) => { s.submit(mode); true }
                        None if crate::compose::is_stash_key(ev) && !crate::layers::has_blocking_modal(s) => { s.toggle_draft_stash(crate::compose::Target::Coordinator); true }
                        None => false,
                    }
            })
    })
    .key("composer-input")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DraftMode { Normal, BtwBare, BtwReady, Better }

fn draft_mode(s: &UiState) -> DraftMode {
    if !s.conv_notes.is_empty() || !s.draft_images.is_empty() { return DraftMode::Normal; }
    let expanded = crate::compose::with_pastes(&s.draft.text, &s.draft_pastes);
    match crate::state::parse_btw_input(&expanded) {
        Some(Some(_)) => DraftMode::BtwReady,
        Some(None) => DraftMode::BtwBare,
        None if crate::state::parse_better_input(&expanded).is_some() => DraftMode::Better,
        None => DraftMode::Normal,
    }
}



fn composer_reply_bar(k: &Kit, rep: &crate::state::CoordReplyTarget) -> El {
    let who = if rep.target_slug.is_some() { format!("Reply to {}", rep.target_name) } else { "Replying to Coordinator".into() };
    let clear = theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Cancel reply").row().on_press(|s: &mut UiState| s.clear_coord_reply()).build().key("composer-reply-clear");
    row().key("composer-reply").w_full().px(10.0).py(4.0).gap(8.0).center_y().radius(k.radius.md).fill(theme::rail(k)).border(1.0, k.c.border_weak)
        .child(text(who).font(k.ty.text_xsmall_medium).color(k.c.text_accent).nowrap())
        .child(trunc::end(text(format!("“{}”", rep.quote)).font(k.ty.text_xsmall).color(k.c.text_muted), rep.quote.clone()).grow(1.0).shrink().min_w(0.0))
        .child(clear)
}

fn composer_header_row(k: &Kit, status_line: Option<String>, mode: DraftMode, proj_name: &str, reply: Option<&crate::state::CoordReplyTarget>) -> El {
    let remote = (mode == DraftMode::Normal).then_some(reply).flatten().filter(|r| r.target_slug.is_some());
    let pill = match (mode, remote) {
        (DraftMode::BtwBare | DraftMode::BtwReady, _) => theme::target_pill(k, &theme::ASK, "Side question", k.c.text_base, theme::log_well(k)).border(1.0, k.c.border_strong).border_dash(3.0, 2.0).key("composer-target"),
        (DraftMode::Better, _) => theme::target_pill(k, &theme::IMPROVE, "Improve prompt", k.c.text_base, theme::log_well(k)).border(1.0, k.c.border_strong).border_dash(3.0, 2.0).key("composer-target"),
        (_, Some(r)) => theme::target_pill(k, &theme::EXCHANGE, format!("Reply to {}", r.target_name), k.c.text_base, theme::log_well(k)).border(1.0, k.c.border_strong).border_dash(3.0, 2.0).key("composer-target"),
        (DraftMode::Normal, None) => theme::target_pill(k, &theme::HUB, "Coordinator", k.c.text_base, k.c.layer_03).key("composer-target"),
    };
    let mut header = row().key("composer-header").w_full().h(20.0).gap(8.0).center_y().child(pill);
    if remote.is_some() {
        let hint = format!("Read-only follow-up · depth 1 · billed to {proj_name}");
        return header.child(trunc::end(text(hint.clone()).key("composer-reply-hint").font(k.ty.text_xsmall).color(k.c.text_faint), hint).grow(1.0).shrink().min_w(0.0));
    }
    if matches!(mode, DraftMode::BtwBare | DraftMode::BtwReady) {
        let hint = "Read-only · runs in parallel · not saved to conversation";
        return header.child(trunc::end(text(hint).key("composer-btw-hint").font(k.ty.text_xsmall).color(k.c.text_faint), hint).grow(1.0).shrink().min_w(0.0));
    }
    if mode == DraftMode::Better {
        let hint = "Read-only · runs in parallel · lands in composer before sending";
        return header.child(trunc::end(text(hint).key("composer-improve-hint").font(k.ty.text_xsmall).color(k.c.text_faint), hint).grow(1.0).shrink().min_w(0.0));
    }
    if let Some(line) = status_line {
        header = header.child(
            theme::motion::appear(
                row()
                    .key("coordinator-status")
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .gap(7.0)
                    .center_y()
                    .role("status")
                    .label(line.clone())
                    .child(theme::dot(k.c.text_accent))
                    .child(trunc::end(text(line.clone()).font(k.ty.text_xsmall).color(k.c.text_muted), line).grow(1.0).shrink().min_w(0.0)),
                theme::motion::POPOVER,
            )
            .grow(1.0)
            .shrink()
            .min_w(0.0),
        );
    }
    header
}

fn composer_queue_list(s: &UiState, k: &Kit, slug: &str, held: &[loom_core::model::HeldMessage]) -> El {
    let mut q = col()
        .key("composer-queue")
        .w_full()
        .gap(4.0)
        .role("list")
        .label("Queued messages")
        .transition(rune::Transition::opacity())
        .transition_motion(theme::motion::ease_out(theme::motion::POPOVER), theme::motion::ease_out(theme::motion::POPOVER * theme::motion::EXIT_RATIO));
    for h in held {
        let (sl, id) = (slug.to_owned(), h.id);
        let body = s.view().map_or_else(|| h.text.clone(), |v| super::mention::with_titles(&v.threads, &h.text));
        let remove = theme::icon_button(k, &rune_kit::glyphs::CLOSE, format!("Remove queued message {id}"))
            .help("Remove queued message")
            .row()
            .on_press(move |s: &mut UiState| s.send(Command::RemoveQueued { slug: sl.clone(), target: loom_core::model::Target::Coordinator, id }))
            .build()
            .key(format!("cqueue:{id}:remove"));
        q = q.child(theme::motion::appear(queued_row(k, &body, format!("cqueue:{id}"), None, remove), theme::motion::POPOVER));
    }
    q
}

fn composer_send_control(s: &UiState, mode: DraftMode, busy: bool, blocked: Option<String>) -> (crate::compose::SendControl, bool, SendOwner) {
    match mode {
        DraftMode::Better => {
            let ctl = crate::compose::improve_send(blocked);
            let can_send = ctl.blocked.is_none();
            (ctl, can_send, SendOwner::Btw)
        }
        DraftMode::Normal => {
            let ctl = crate::compose::coordinator_send(busy, blocked);
            let can_send = (!s.draft.text.trim().is_empty() || !s.draft_images.is_empty() || !s.draft_pastes.is_empty() || !s.conv_notes.is_empty()) && ctl.blocked.is_none();
            (ctl, can_send, SendOwner::Coordinator)
        }
        DraftMode::BtwBare => (crate::compose::coordinator_btw_send(false, blocked), false, SendOwner::Btw),
        DraftMode::BtwReady => {
            let ctl = crate::compose::coordinator_btw_send(true, blocked);
            let can_send = ctl.blocked.is_none();
            (ctl, can_send, SendOwner::Btw)
        }
    }
}

#[expect(clippy::too_many_arguments, reason = "composer receives density rhythm and layout bounds")]
fn composer(s: &UiState, cx: &Cx<UiState>, k: &Kit, r: theme::Rhythm, p: &Project, busy: bool, activity: &crate::strip::Model, centre_w: f32, layer: &mut Vec<El>) -> El {
    let paused = p.status != ProjectStatus::Active;
    let draft_mode = draft_mode(s);
    let dashed_mode = draft_mode != DraftMode::Normal || s.coord_reply.as_ref().is_some_and(|r| r.target_slug.is_some());
    let (ctl, can_send, owner) = composer_send_control(s, draft_mode, busy, crate::compose::blocked(paused));
    let mode = ctl.mode;
    let send = send_button(k, r, &ctl, can_send, owner, "composer-send", move |s: &mut UiState| s.submit(mode));
    let improve_btn = super::improve::improve_button(s, k, crate::compose::Target::Coordinator, paused);
    let stop = busy.then(|| {
        let slug = p.slug.clone();
        theme::icon_button(k, &theme::STOP, "Stop the coordinator's turn").variant(IconButtonVariant::Neutral).control_size(r.composer_btn_size).on_press(move |s: &mut UiState| s.send(Command::StopCoordinator { slug: slug.clone() })).build().key("composer-stop")
    });
    let stash_btn = crate::compose::stash_restore_button(s, k, crate::compose::Target::Coordinator);
    let composer_w = (centre_w - 2.0 * r.gutter).clamp(240.0, r.column);
    let trailing_w = 104.0 + r.composer_btn_h + if stop.is_some() { r.composer_btn_h } else { 0.0 } + if stash_btn.is_some() { 96.0 } else { 0.0 };
    let deck_controls = super::model_deck::coordinator_controls(s, cx, k, p, (composer_w - trailing_w).max(160.0), layer);
    let scope_bar = crate::scope::coordinator_bar(s, k, busy);
    let actions = row()
        .key("composer-actions").w_full().pl(if deck_controls.is_empty() { theme::CARD_PAD } else { theme::CARD_PAD - theme::TRIGGER_PAD_X }).pr(theme::CARD_PAD).pt(4.0).pb(8.0).gap(4.0).center_y()
        .children(deck_controls).child(spacer()).children(stash_btn).child(improve_btn).children(stop).child(send);
    let mut composer = col()
        .key("composer").w_full().fill(k.c.layer_01).border(1.0, if dashed_mode { k.c.border_strong } else { k.c.border_base }).radius(r.card_radius).clip_rounded(r.card_radius).pt(r.composer_pt)
        .on_layout(|s: &mut UiState, r: [f32; 4]| s.composer_w = r[2])
        .on_drop_files(move |s: &mut UiState, files: &[std::path::PathBuf], _: &mut Tx| { if !paused { crate::compose::take_files(s, crate::compose::Target::Coordinator, files); } })
        .children(super::viewer::composer_tiles(s, k, crate::compose::Target::Coordinator))
        .children(crate::compose::paste_chips(s, k, crate::compose::Target::Coordinator))
        .child(composer_input_area(s, k, p, mode, paused))
        .child(actions)
        .child(rune::col().w_full().px(1.0).pb(1.0).child(scope_bar));
    if dashed_mode { composer = composer.border_dash(4.0, 3.0); }
    let held = s.view().map(|v| v.held.as_slice()).unwrap_or(&[]);
    let mut out = col();
    if !held.is_empty() { out = out.child(composer_queue_list(s, k, &p.slug, held)); }
    if let Some(btw) = s.view().and_then(|v| v.btw.as_ref()) {
        out = out.child(theme::motion::appear(btw_card(s, k, p, btw), theme::motion::CARD));
    }
    if let Some(slip) = s.improve_slip(crate::compose::Target::Coordinator) {
        out = out.child(theme::motion::appear(super::improve::depth_slip(s, k, crate::compose::Target::Coordinator, slip), theme::motion::CARD));
    }

    out.children(crate::prose::note_chips(s, k, &Target::Coordinator, "conv-notes"))
        .children(s.coord_reply.as_ref().map(|r| composer_reply_bar(k, r)))
        .child(composer_header_row(k, activity.coordinator_status(), draft_mode, &p.name, s.coord_reply.as_ref()))
        .child(k.elevate(composer, &k.elevation.raised))
}

fn dismiss_btw_to_composer(s: &mut UiState, tx: &mut Tx) {
    tx.instant();
    s.dismiss_btw();
    tx.focus(crate::compose::Target::Coordinator.input(), false);
}

fn btw_head_controls(k: &Kit, btw: &crate::state::BtwCard) -> El {
    let esc_hint = row().key("btw-esc-hint").px(5.0).h(18.0).center_y().radius(2.0).border(1.0, k.c.border_base).a11y_hidden().child(text("Esc").font(theme::mono(k.ty.text_xsmall)).color(k.c.text_muted).nowrap());
    let fold_icon = if btw.folded { &theme::CHEVRON_DOWN } else { &theme::MINUS };
    let fold_label = if btw.folded { "Expand side question" } else { "Fold side question" };
    let fold_btn = theme::icon_button(k, fold_icon, fold_label).row().on_press(|s: &mut UiState| s.toggle_btw_fold()).build().key("btw-fold");
    let close_label = if btw.busy { "Cancel and dismiss side question (Esc)" } else { "Dismiss side question (Esc)" };
    let close_btn = theme::icon_button(k, &rune_kit::glyphs::CLOSE, close_label).row().on_press(dismiss_btw_to_composer).build().key(if btw.folded { "btw-dismiss" } else { "btw-close" });
    row().key("btw-head-actions").gap(4.0).center_y().child(esc_hint).child(fold_btn).child(close_btn)
}

fn btw_actions(k: &Kit, btw: &crate::state::BtwCard) -> El {
    let retry_btn = btw.error.is_some().then(|| {
        Button::new("Retry").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).help("Retry this side question").on_press(|s: &mut UiState| s.retry_btw()).build(k).press_scale(theme::motion::PRESS_SCALE).key("btw-retry")
    });
    let answer_copy = btw.answer.clone();
    let copy_btn = Button::new("Copy").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).disabled(btw.busy || btw.error.is_some() || answer_copy.trim().is_empty()).help("Copy the side-question answer to the clipboard").on_press(move |s: &mut UiState, tx: &mut Tx| { tx.copy(&answer_copy); s.toast("Copied answer"); }).build(k).press_scale(theme::motion::PRESS_SCALE).key("btw-copy");
    let move_btn = Button::new("Move to composer").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).help("Move this question into the Coordinator composer").on_press(|s: &mut UiState, tx: &mut Tx| { s.move_btw_to_composer(); tx.focus(crate::compose::Target::Coordinator.input(), false); }).build(k).press_scale(theme::motion::PRESS_SCALE).key("btw-move");
    let dismiss_btn = Button::new(if btw.busy { "Cancel" } else { "Dismiss" }).variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).help(if btw.busy { "Cancel and dismiss this side question (Esc)" } else { "Dismiss this side question (Esc)" }).on_press(dismiss_btw_to_composer).build(k).press_scale(theme::motion::PRESS_SCALE).key("btw-dismiss");
    row().key("btw-actions").w_full().pt(2.0).gap(4.0).center_y().justify_end().children(retry_btn).child(copy_btn).child(move_btn).child(dismiss_btn)
}

/// Ephemeral, dismissible `/btw` read-only side-question slip docked above the Coordinator composer
/// (Off-the-Record Slip: flat `theme::log_well` plane + 1 pt dashed `border_strong`, no Raised shadow).
fn btw_card(s: &UiState, k: &Kit, p: &Project, btw: &crate::state::BtwCard) -> El {
    let tag_ink = if btw.error.is_some() { k.c.danger.icon } else if btw.busy { k.c.text_accent } else { k.c.text_muted };
    let slip = col().key("btw-card").w_full().radius(k.radius.lg).clip_rounded(k.radius.lg).fill(theme::log_well(k)).border(1.0, k.c.border_strong).border_dash(4.0, 3.0).px(theme::CARD_PAD).py(10.0).role("region").label("Side question");
    if btw.folded {
        let q = trunc::end(text(btw.question.clone()).key("btw-question").font(k.ty.small).color(k.c.text_muted), btw.question.clone()).grow(1.0).shrink().min_w(0.0);
        return slip.child(row().key("btw-header").w_full().gap(8.0).center_y().child(theme::pill(k, "/btw", tag_ink).key("btw-pill")).child(q).child(btw_head_controls(k, btw)));
    }
    let status_text = if btw.error.is_some() { "Failed · read-only" } else if btw.busy { "Answering in parallel · read-only" } else { "Read-only · not saved to conversation" };
    let head = row().key("btw-header").w_full().gap(8.0).center_y().child(theme::pill(k, "/btw", tag_ink).key("btw-pill")).child(trunc::end(text(status_text).font(k.ty.text_xsmall).color(k.c.text_muted), status_text).grow(1.0).shrink().min_w(0.0)).child(btw_head_controls(k, btw));
    let q_row = row().key("btw-question-row").w_full().gap(7.0).items_start().child(text("›").font(theme::mono(k.ty.text_xsmall)).color(k.c.text_muted).a11y_hidden()).child(text(btw.question.clone()).key("btw-question").font(k.ty.ui_medium).color(k.c.text_muted).wrap_anywhere().grow(1.0).shrink().min_w(0.0));
    let divider = rune::el().key("btw-divider").w_full().h(1.0).fill(k.c.border_weak).a11y_hidden();
    let body = if let Some(err) = &btw.error {
        row().key("btw-error-row").w_full().gap(6.0).items_start().child(rune::icon(&theme::WARN, 14.0).color(k.c.danger.icon).a11y_hidden()).child(text(err.clone()).key("btw-error").font(k.ty.caption()).color(k.c.danger.icon).wrap().grow(1.0).shrink().min_w(0.0))
    } else if !btw.answer.trim().is_empty() {
        let links = crate::prose::Links::project(s, &p.slug);
        let target = super::openui::ActionTarget::Coordinator { slug: p.slug.clone() };
        let cards = s.genui_cards.snapshot(&crate::genui::entry_key_for(&target.scope_key(), "btw-answer"), false);
        let prose = crate::prose::markdown_with_cards(k, &btw.answer, "btw-answer", Wrap::Anywhere, Body::Settled, Weight::Normal, &links, &target, cards);
        col().key("btw-answer-scroll").w_full().max_h(220.0).min_h(0.0).scroll(ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).child(prose)
    } else {
        col().key("btw-busy").w_full().gap(6.0).child(crate::scope::btw_bar(s, k)).child(text("Checking project context…").key("btw-loading").font(k.ty.caption()).color(k.c.text_muted))
    };
    slip.gap(8.0).child(head).child(q_row).child(divider).child(body).child(btw_actions(k, btw))
}

/// Whose composer a send control belongs to.
#[derive(Clone, Copy)]
pub enum SendOwner {
    Coordinator,
    Thread,
    Btw,
}

/// A composer's send control: the word for what Enter does now, the send icon, and the tooltip
/// that says what Enter and the modifiers do (or why nothing can be sent).
///
/// The Coordinator's Send is the Ink-filled `Contrast`; a thread's is the indigo `Submit`
/// (`theme::primary_pass`), and `/btw` side questions use `Outline`, so the three modes never look alike.
pub fn send_button(k: &Kit, r: theme::Rhythm, ctl: &crate::compose::SendControl, enabled: bool, owner: SendOwner, key: &str, press: impl Fn(&mut UiState) + 'static) -> El {
    // Disabled Send and `/btw` Ask aside use Outline so they never draw a solid slab competing with filled buttons.
    let variant = match (enabled, owner) {
        (false, _) | (true, SendOwner::Btw) => ButtonVariant::Outline,
        (true, SendOwner::Coordinator) => ButtonVariant::Contrast,
        (true, SendOwner::Thread) => ButtonVariant::Submit,
    };
    Button::new(ctl.label).variant(variant).control_size(r.composer_btn_size).icon(&theme::SEND).disabled(!enabled).help(ctl.tooltip.clone()).on_press(press).build(k).press_scale(theme::motion::PRESS_SCALE).key(key.to_owned())
}

/// One queued message in a composer's queue: the word "Queued", the text, and its controls.
pub fn queued_row(k: &Kit, body: &str, key: String, send_now: Option<El>, remove: El) -> El {
    let text_key = format!("{key}:text");
    // Each Remove names its message, so a screen reader can tell the rows apart; the tooltip
    // still says "Remove queued message".
    let flat = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = if flat.chars().count() > 40 { format!("{}…", flat.chars().take(40).collect::<String>().trim_end()) } else { flat };
    let remove = remove.label(format!("Remove queued message: {short}"));
    row()
        .key(key)
        .w_full()
        .h(30.0)
        .pl(theme::CARD_PAD)
        .pr(6.0)
        .gap(8.0)
        .center_y()
        .radius(k.radius.md)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_weak)
        .role("listitem")
        .child(text("Queued").font(k.ty.text_xsmall_medium).color(k.c.text_muted).nowrap())
        .child(trunc::end(text(body.replace('\n', " ")).key(text_key).font(k.ty.small).color(k.c.text_base), body.to_owned()).grow(1.0).shrink())
        .children(send_now)
        .child(remove)
}

#[cfg(test)]
mod tests {
    use super::{ConvRow, OutcomeSegment, OutcomeShown, UiState, collect_conv_rows, is_settled_outcome, outcome_fold_summary, segment_outcomes, starter_prompts};
    use loom_core::model::{ConvBody, ConvEntry, LibItem, Outcome, OutcomeStatus};

    #[test]
    fn outcome_fold_summary_counts_distinct_threads_and_deduplicates_preview() {
        let mk = |n: u64, tid: &str, title: &str| -> OutcomeShown { (n, tid.into(), OutcomeStatus::Done, title.into(), String::new(), Vec::new()) };
        let same = [mk(1, "t-1", "Fix X"), mk(2, "t-1", "Fix X"), mk(3, "t-1", "Fix X"), mk(4, "t-1", "Fix X")];
        assert_eq!(outcome_fold_summary(&same), (1, "Fix X".into()));
        let two = [mk(1, "t-1", "Fix X"), mk(2, "t-1", "Fix X"), mk(3, "t-2", "Fix Y"), mk(4, "t-2", "Fix Y")];
        assert_eq!(outcome_fold_summary(&two), (2, "Fix X, Fix Y".into()));
        let four = [mk(1, "t-1", "A"), mk(2, "t-2", "B"), mk(3, "t-3", "C"), mk(4, "t-4", "D"), mk(5, "t-1", "A")];
        assert_eq!(outcome_fold_summary(&four), (4, "A, B, +2 more".into()));
    }

    #[test]
    fn outcome_folding_folds_four_plus_adjacent_done_and_keeps_urgent_visible() {
        let three = [OutcomeStatus::Done, OutcomeStatus::Done, OutcomeStatus::Done];
        assert!(segment_outcomes(&three, |s| is_settled_outcome(*s)).iter().all(|seg| matches!(seg, OutcomeSegment::Single(_))), "3 adjacent Done stay unfolded");

        let run = [
            OutcomeStatus::Done,
            OutcomeStatus::Done,
            OutcomeStatus::Done,
            OutcomeStatus::Done,
            OutcomeStatus::Failed,
            OutcomeStatus::Done,
            OutcomeStatus::Done,
            OutcomeStatus::Done,
            OutcomeStatus::Waiting,
            OutcomeStatus::Done,
            OutcomeStatus::Done,
            OutcomeStatus::Done,
            OutcomeStatus::Done,
            OutcomeStatus::Done,
            OutcomeStatus::Ready,
        ];
        let segs = segment_outcomes(&run, |s| is_settled_outcome(*s));
        assert_eq!(segs.len(), 8);
        assert!(matches!(segs[0], OutcomeSegment::Folded(g) if g.len() == 4));
        assert_eq!(segs[1], OutcomeSegment::Single(&OutcomeStatus::Failed));
        assert_eq!(segs[2], OutcomeSegment::Single(&OutcomeStatus::Done));
        assert_eq!(segs[3], OutcomeSegment::Single(&OutcomeStatus::Done));
        assert_eq!(segs[4], OutcomeSegment::Single(&OutcomeStatus::Done));
        assert_eq!(segs[5], OutcomeSegment::Single(&OutcomeStatus::Waiting));
        assert!(matches!(segs[6], OutcomeSegment::Folded(g) if g.len() == 5));
        assert_eq!(segs[7], OutcomeSegment::Single(&OutcomeStatus::Ready));
    }

    #[test]
    fn starter_prompts_follow_what_the_project_has_and_never_quote_the_goal() {
        let titles = |v: Vec<(String, String)>| v.into_iter().map(|(t, _)| t).collect::<Vec<_>>();
        assert_eq!(titles(starter_prompts(true, "Ship it", Some("api"))), ["Where do things stand?", "What is waiting on me, and what does each thread need?", "Plan the next steps"]);
        let blank = starter_prompts(false, "", None);
        assert!(blank.len() >= 2, "blank goal and repo still provide fallback starters: {blank:?}");
        assert!(blank.iter().all(|(t, m)| !t.trim().is_empty() && !m.trim().is_empty()));
        assert_eq!(starter_prompts(false, "Ship the checkout", None).len(), 2);
        let repo_only = starter_prompts(false, "  ", Some("api"));
        assert_eq!(repo_only.len(), 2);
        assert!(repo_only.iter().all(|(t, m)| t.contains("api") && m.contains("api")));
        let all = starter_prompts(false, "Ship the checkout", Some("api"));
        assert_eq!(all.len(), 4);
        assert!(all.iter().all(|(t, m)| !t.contains("Ship the checkout") && !m.contains("Ship the checkout")), "the goal decides which, it is never quoted");
        assert!(all[0].1.contains("don't start any"), "suggest, never start");
    }

    #[test]
    fn artifact_preview_anchors_once_at_latest_outcome_or_catch_up() {
        let s = UiState::blank();
        let mut v = crate::state::ProjectView {
            conv: vec![
                ConvEntry { n: 1, ts: 10, body: ConvBody::ThreadCard { text: "Proto".into(), thread: "t-0001".into(), asked: "Build mockup".into() } },
                ConvEntry { n: 2, ts: 20, body: ConvBody::Outcome(Outcome { text: "4m".into(), thread: "t-0001".into(), title: "Proto".into(), status: OutcomeStatus::Ready, told: Vec::new() }) },
                ConvEntry { n: 3, ts: 30, body: ConvBody::Outcome(Outcome { text: "2m".into(), thread: "t-0001".into(), title: "Proto".into(), status: OutcomeStatus::Done, told: Vec::new() }) },
                ConvEntry { n: 4, ts: 40, body: ConvBody::Outcome(Outcome { text: "1m".into(), thread: "t-0002".into(), title: "Away".into(), status: OutcomeStatus::Ready, told: Vec::new() }) },
                ConvEntry { n: 5, ts: 50, body: ConvBody::Coordinator { text: "Summary".into(), turn: 1, event: "catch_up".into(), ui: Vec::new() } },
            ],
            ..Default::default()
        };
        // No previewable artifacts -> zero ArtifactPreview rows.
        assert!(!collect_conv_rows(&s, &v).iter().any(|r| matches!(r, ConvRow::ArtifactPreview { .. })));

        v.library = vec![
            LibItem { id: "a1".into(), path: "artifacts/t-0001/overview.html".into(), origin: "thread".into(), thread: Some("t-0001".into()), size: 2048, sha256: "aaa".into(), added: 30, versions: Vec::new() },
            LibItem { id: "a2".into(), path: "artifacts/t-0002/mockup.png".into(), origin: "thread".into(), thread: Some("t-0002".into()), size: 4096, sha256: "bbb".into(), added: 40, versions: Vec::new() },
        ];
        let rows = collect_conv_rows(&s, &v);
        let previews: Vec<(usize, u64)> = rows.iter().filter_map(|r| if let ConvRow::ArtifactPreview { conv_idx, n } = *r { Some((conv_idx, n)) } else { None }).collect();
        assert_eq!(previews, vec![(2, 3), (3, 4)], "each thread emits one preview card anchored at its latest outcome (absorbed into catch_up)");
    }
}
