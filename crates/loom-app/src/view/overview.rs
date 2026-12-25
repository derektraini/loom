//! The Overview sheet: Plan | Files, a modal opened from the queue's footer.
//! Opening a thread from Plan or Files closes it.

use crate::state::{OverviewTab, ProjectView, Screen, UiState};
use crate::theme;
use crate::trunc;
use loom_core::hub::{Command, FrictionOp};
use loom_core::model::FrictionEntry;
use rune::{Align, El, ScrollSpec, Side, Transition, col, el, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, SegmentedControl};

/// The panel's body height: the 50 pt header plus this is the 560 pt every tab shares, so the
/// panel does not jump when the tab changes. A short window shrinks it; the Dialog keeps its
/// 16 pt margin.
const BODY_H: f32 = 510.0;

/// Key for the Overview header's Tooling notes Floating popover (`UiState::open_menu`).
pub const FRICTION_MENU: &str = "overview-friction-popover";

fn overview_head(k: &Kit, p: &loom_core::model::Project, v: &ProjectView, friction_open: bool) -> El {
    let mark = row().key("overview-icon").size(24.0, 24.0).center().role("image").label(format!("{} icon: {}", p.name, crate::icons::spoken(&p.icon))).child(crate::icons::icon(k, &p.icon, 24.0));
    let close = theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Close")
        .on_press(|s: &mut UiState| {
            if s.open_menu.as_deref() == Some(FRICTION_MENU) {
                s.open_menu = None;
            }
            s.overview_open = false;
        })
        .build()
        .key("close");
    let friction = (!v.friction.is_empty()).then(|| friction_trigger(k, v.friction.len(), friction_open));
    row()
        .key("overview-head")
        .w_full()
        .px(SHEET_PAD)
        .pt(SHEET_PAD)
        .pb(10.0)
        .gap(10.0)
        .center_y()
        .child(mark)
        .child(trunc::end(text(p.name.clone()).font(theme::serif_style(k, 20.0, 24.0, -0.35)).color(k.c.text_base), p.name.clone()).grow(1.0).shrink())
        .children(friction)
        .child(close)
}

fn overview_tabs(s: &UiState, k: &Kit, v: &ProjectView, slug: &str) -> El {
    let n = super::context::total_count(s, slug, v);
    let files_label = if n > 0 { format!("Files {}", loom_core::words::number(n)) } else { "Files".to_owned() };
    let sched_n = v.schedules.jobs.len();
    let sched_label = if sched_n > 0 { format!("Scheduled {}", loom_core::words::number(sched_n)) } else { "Scheduled".to_owned() };
    let seg_k = theme::segmented_kit(k);
    SegmentedControl::new(&["Plan".to_owned(), files_label, sched_label], Some(s.tab as usize))
        .label("Overview")
        .fit()
        .as_tabs()
        .scrolls(false)
        .on_pick(|s: &mut UiState, i, tx| {
            tx.instant();
            s.set_overview_tab(OverviewTab::ALL[i.min(OverviewTab::ALL.len() - 1)]);
        })
        .build(&seg_k)
        .key("overview-tabs")
}

/// The Overview sheet, pushed into the layer when `s.overview_open`: a modal dialog with three
/// clean tabs: Plan | Files | Scheduled. Escape, the close button and a click outside close it.
pub fn sheet(s: &UiState, k: &Kit, layer: &mut Vec<El>) {
    if !s.overview_open {
        return;
    }
    let (Some(v), Some(p)) = (s.view(), s.project()) else { return };
    let tabs = overview_tabs(s, k, v, &p.slug);
    let content = match s.tab {
        OverviewTab::Plan => super::plan::tab(s, k, v),
        OverviewTab::Context => super::context::tab(s, k, v),
        OverviewTab::Scheduled => super::scheduled::tab(s, k, v, &p.slug),
    };
    let friction_open = s.open_menu.as_deref() == Some(FRICTION_MENU) && !v.friction.is_empty();
    let head = overview_head(k, p, v, friction_open);
    let body = col()
        .key("overview")
        .w_full()
        .h(BODY_H)
        .shrink()
        .min_h(0.0)
        .child(row().w_full().px(SHEET_PAD).pb(10.0).center_y().child(tabs))
        .child(rune::hairline(k.c.border_weak))
        .child(col().w_full().grow(1.0).min_h(0.0).pt(10.0).child(content));
    let panel = col()
        .key("overview-dialog")
        .w_full()
        .max_w(640.0)
        .shrink()
        .min_h(0.0)
        .radius(theme::PANE_RADIUS)
        .fill(k.c.bg_base)
        .border(1.0, k.c.border_strong)
        .clip_rounded(theme::PANE_RADIUS)
        .role("dialog")
        .label(p.name.clone())
        .modal_tx(true, |s: &mut UiState, _| {
            if s.open_menu.as_deref() == Some(FRICTION_MENU) {
                s.open_menu = None;
            }
            s.overview_open = false;
        })
        .modal_scope("app-surface")
        .child(head)
        .child(body);
    let scrim = el().key("overview-scrim").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(k.c.scrim).a11y_hidden();
    let wrap = col().w_full().h_full().padding(16.0).center().child(k.elevate(panel, &k.elevation.overlay));
    layer.push(
        el().key("overview-layer")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .child(scrim)
            .child(wrap)
            .transition(Transition::opacity())
            .transition_motion(theme::motion::ease_out(theme::motion::POPOVER), theme::motion::ease_out(theme::motion::POPOVER * theme::motion::EXIT_RATIO)),
    );
    if friction_open {
        layer.push(friction_popover(s, k, v, &p.slug));
    }
}

/// 24 pt interactive header trigger (`Tooling notes <N> ▾`), hidden at 0 notes.
fn friction_trigger(k: &Kit, count: usize, open: bool) -> El {
    let ink = if open { k.c.text_base } else { k.c.text_muted };
    let fill = if open { k.c.surface_raised } else { k.c.hover };
    let spoken = format!("Tooling notes, {}", loom_core::words::plural(count, "note"));
    k.interactive(
        row()
            .key("overview-friction")
            .h(24.0)
            .px(8.0)
            .gap(5.0)
            .center_y()
            .radius(k.radius.md)
            .fill(fill)
            .role("button")
            .label(spoken)
            .has_popup(rune::HasPopup::Dialog)
            .expanded(open)
            .help(if open {
                "Hide tooling notes"
            } else {
                "Inspect, ask Coordinator, or dismiss tooling notes reported by threads"
            })
            .focusable(true)
            .child(text("Tooling notes").font(k.ty.text_xsmall_medium).color(ink).nowrap())
            .child(theme::tech(k, loom_core::words::number(count)).color(ink).nowrap())
            .child(rune::icon(&theme::CHEVRON_DOWN, 11.0).color(ink.alpha(0.75)).a11y_hidden()),
    )
    .on_press(|s: &mut UiState| {
        s.open_menu = if s.open_menu.as_deref() == Some(FRICTION_MENU) { None } else { Some(FRICTION_MENU.to_owned()) };
    })
}

fn friction_popover_header(k: &Kit, v: &ProjectView, slug: &str) -> El {
    let count = v.friction.len();
    let slug_all = slug.to_owned();
    let entries_all = v.friction.clone();
    let dismiss_all = Button::new("Dismiss all")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .help("Dismiss all tooling notes (can be undone)")
        .on_press(move |s: &mut UiState| {
            let n = entries_all.len();
            s.open_menu = None;
            s.send(Command::Friction { slug: slug_all.clone(), op: FrictionOp::DismissAll });
            s.toast_undo(
                format!("Dismissed {}", loom_core::words::plural(n, "tooling note")),
                Command::Friction { slug: slug_all.clone(), op: FrictionOp::Restore(entries_all.clone()) },
            );
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("overview-friction-dismiss-all");
    row()
        .w_full()
        .gap(10.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(text("Tooling notes").font(k.ty.ui_medium).color(k.c.text_base))
                        .child(theme::tech(k, loom_core::words::number(count)).color(k.c.text_faint).nowrap()),
                )
                .child(
                    text("Command, test, or sandbox snags reported by threads.")
                        .key("overview-friction-explainer")
                        .font(k.ty.text_xsmall)
                        .color(k.c.text_muted)
                        .wrap()
                        .w_full(),
                ),
        )
        .child(dismiss_all)
}

/// Floating popover anchored below `overview-friction` (HasPopup::Dialog). First Esc closes the
/// popover while keeping Overview open; second Esc closes Overview.
fn friction_popover(s: &UiState, k: &Kit, v: &ProjectView, slug: &str) -> El {
    let header = friction_popover_header(k, v, slug);
    let now = s.now();
    let mut list = col().key("overview-friction-list").w_full().gap(8.0).role("list").label("Tooling notes");
    for (idx, entry) in v.friction.iter().rev().enumerate() {
        list = list.child(friction_card(s, k, v, slug, idx, entry, now));
    }
    let scroll = k.scroll_bar(
        col()
            .w_full()
            .max_h(360.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .scroll_edge_fade(theme::SCROLL_FADE)
            .child(list),
    );
    let panel = col()
        .key(FRICTION_MENU)
        .w(452.0)
        .max_h(458.0)
        .padding(12.0)
        .gap(10.0)
        .radius(k.radius.lg)
        .fill(k.c.surface_raised)
        .border(1.0, k.c.border_strong)
        .clip_rounded(k.radius.lg)
        .role("dialog")
        .label("Tooling notes")
        .modal(true, |s: &mut UiState| s.open_menu = None)
        .modal_scope("app-surface")
        .focus_return("overview-friction")
        .anchored_fit("overview-friction", Side::Bottom, Align::End, 6.0)
        .origin(1.0, 0.0)
        .child(header)
        .child(rune::hairline(k.c.border_weak))
        .child(scroll);
    theme::motion::appear(k.elevate(panel, &k.elevation.floating), theme::motion::POPOVER)
}

fn friction_evidence(s: &UiState, k: &Kit, idx: usize, entry: &FrictionEntry) -> Option<El> {
    if entry.evidence.trim().is_empty() {
        return None;
    }
    let ev_key = friction_expand_key(entry);
    let expanded = s.expanded_friction.contains(&ev_key);
    let mono_sm = theme::mono(k.ty.text_xsmall);
    let ev_text = if expanded {
        text(entry.evidence.clone()).font(mono_sm).color(k.c.text_base).wrap_anywhere().w_full().min_w(0.0)
    } else {
        trunc::end(text(format!("Evidence: {}", entry.evidence)).font(mono_sm).color(k.c.text_muted), entry.evidence.clone())
            .w_full()
            .min_w(0.0)
    };
    Some(
        k.interactive(
            row()
                .key(format!("overview-friction-evidence:{idx}"))
                .w_full()
                .min_w(0.0)
                .px(8.0)
                .py(5.0)
                .radius(k.radius.sm)
                .fill(k.c.bg_base)
                .role("button")
                .label(if expanded { "Collapse evidence" } else { "Expand evidence" })
                .expanded(expanded)
                .help(if expanded { "Click to collapse evidence" } else { "Click to expand full evidence" })
                .focusable(true)
                .child(ev_text),
        )
        .on_press(move |s: &mut UiState| {
            if !s.expanded_friction.remove(&ev_key) {
                s.expanded_friction.insert(ev_key.clone());
            }
        }),
    )
}

fn remove_local_friction(s: &mut UiState, slug: &str, entry: &FrictionEntry) {
    s.expanded_friction.remove(&friction_expand_key(entry));
    if let Some(view) = s.views.get_mut(slug)
        && let Some(pos) = view.friction.iter().position(|e| e == entry)
    {
        view.friction.remove(pos);
    }
}

fn match_friction_fix(s: &UiState, v: &ProjectView, slug: &str, entry: &FrictionEntry) -> Option<loom_core::diagnostics::DiagnosticFix> {
    let proj = s.projects.iter().find(|p| p.slug == slug)?;
    let reporting_thread = v.threads.iter().find(|t| t.id == entry.thread);
    let reg = loom_core::principles::PrinciplesRegistry {
        version: 1,
        entries: v.principles.iter().map(|pv| pv.entry.clone()).collect(),
        ..Default::default()
    };
    let pitfalls = v.memory_files.iter().find(|(name, _)| name == "pitfalls.md").map(|(_, b)| b.as_str()).unwrap_or("");
    loom_core::diagnostics::match_friction_entry(proj, reporting_thread, entry, &v.instructions, &reg, pitfalls)
}

fn friction_fix_preview(k: &Kit, idx: usize, fix: Option<&loom_core::diagnostics::DiagnosticFix>) -> Option<El> {
    let fix = fix?;
    let (key, loc, body) = match &fix.target {
        loom_core::diagnostics::FixTarget::SetupCmd { repo, command } => (
            format!("overview-friction-setup-preview:{idx}"),
            format!("Repo: {repo} › setup_cmd"),
            format!("+ {}", command.trim()),
        ),
        loom_core::diagnostics::FixTarget::MemoryPitfall { title, content, paths } => (
            format!("overview-friction-pitfall-preview:{idx}"),
            fix.patch_location.clone(),
            loom_core::diagnostics::format_pitfall_preview(title, content, paths),
        ),
        loom_core::diagnostics::FixTarget::InstructionsAppend { .. }
        | loom_core::diagnostics::FixTarget::LinkPrinciple { .. } => return None,
    };
    Some(
        col()
            .key(key)
            .w_full()
            .min_w(0.0)
            .px(8.0)
            .py(5.0)
            .gap(2.0)
            .radius(k.radius.sm)
            .fill(theme::log_well(k))
            .child(text(loc).font(k.ty.small).color(k.c.text_faint).wrap_anywhere().w_full().min_w(0.0))
            .child(text(body).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_base).wrap_anywhere().w_full().min_w(0.0)),
    )
}

fn friction_fix_button(k: &Kit, v: &ProjectView, slug: &str, idx: usize, entry: &FrictionEntry, fix: Option<loom_core::diagnostics::DiagnosticFix>) -> Option<El> {
    let remaining = v.friction.len();
    let fix = fix?;
    let (label, help) = match &fix.target {
        loom_core::diagnostics::FixTarget::SetupCmd { repo, .. } => ("Add to setup_cmd", format!("Append command to {repo} setup_cmd (idempotent, reversible via Undo)")),
        loom_core::diagnostics::FixTarget::InstructionsAppend { .. } => ("Add instruction", format!("{} (idempotent, reversible via Undo)", fix.patch_preview)),
        loom_core::diagnostics::FixTarget::MemoryPitfall { .. } => ("Save pitfall", "Save full pitfall to memory/pitfalls.md (idempotent, reversible via Undo)".to_owned()),
        loom_core::diagnostics::FixTarget::LinkPrinciple { rel_path, .. } => (
            if rel_path.eq_ignore_ascii_case("DESIGN.md") { "Link DESIGN.md" } else { "Link principle" },
            format!("{} (idempotent, reversible via Undo)", fix.patch_preview),
        ),
    };
    let (sl, en) = (slug.to_owned(), entry.clone());
    Some(
        Button::new(label)
            .variant(theme::SECONDARY_BUTTON)
            .control_size(ControlSize::Regular)
            .help(help)
            .on_press(move |s: &mut UiState| {
                if remaining <= 1 { s.open_menu = None; }
                remove_local_friction(s, &sl, &en);
                s.send(Command::Diagnostic {
                    slug: sl.clone(),
                    op: loom_core::diagnostics::DiagnosticOp::Apply { tid: None, fix: Box::new(fix.clone()), resume: false, friction_entry: Some(en.clone()) },
                });
            })
            .build(k)
            .press_scale(theme::motion::PRESS_SCALE)
            .key(format!("overview-friction-fix:{idx}")),
    )
}

fn friction_actions(k: &Kit, slug: &str, idx: usize, entry: &FrictionEntry, title: &str, remaining: usize, apply_btn: Option<El>) -> El {
    let prompt = coordinator_prompt(entry, title);
    let (ask_slug, ask_entry) = (slug.to_owned(), entry.clone());
    let ask_btn = Button::new("Ask Coordinator")
        .variant(if apply_btn.is_some() { ButtonVariant::Ghost } else { theme::SECONDARY_BUTTON })
        .control_size(ControlSize::Regular)
        .help("Dismiss this note and pre-fill the Coordinator composer")
        .on_press(move |s: &mut UiState, tx: &mut rune::Tx| {
            s.open_menu = None;
            s.overview_open = false;
            s.open_thread = None;
            s.screen = Screen::Main;
            remove_local_friction(s, &ask_slug, &ask_entry);
            s.send(Command::Friction { slug: ask_slug.clone(), op: FrictionOp::Dismiss(ask_entry.clone()) });
            let restore = Command::Friction { slug: ask_slug.clone(), op: FrictionOp::Restore(vec![ask_entry.clone()]) };
            let (label, stash) = match s.take_and_prefill_coordinator_draft(prompt.clone()) {
                Some(stash) => ("Replaced Coordinator draft & dismissed tooling note", stash),
                None => ("Moved tooling note to Coordinator", crate::compose::DraftStash::default()),
            };
            s.toast_combined_undo(label, restore, crate::state::LocalUndo::RestoreCoordinatorDraft(Box::new(stash)));
            tx.focus("composer-input", false);
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(format!("overview-friction-ask:{idx}"));
    let (dismiss_slug, dismiss_entry) = (slug.to_owned(), entry.clone());
    let dismiss_btn = Button::new("Dismiss")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .help("Dismiss this note (can be undone)")
        .on_press(move |s: &mut UiState| {
            if remaining <= 1 { s.open_menu = None; }
            remove_local_friction(s, &dismiss_slug, &dismiss_entry);
            s.send(Command::Friction { slug: dismiss_slug.clone(), op: FrictionOp::Dismiss(dismiss_entry.clone()) });
            s.toast_undo("Dismissed 1 tooling note", Command::Friction { slug: dismiss_slug.clone(), op: FrictionOp::Restore(vec![dismiss_entry.clone()]) });
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(format!("overview-friction-dismiss:{idx}"));
    row().key(format!("overview-friction-actions:{idx}")).w_full().gap(8.0).flex_wrap().center_y().children(apply_btn).child(ask_btn).child(spacer()).child(dismiss_btn)
}

fn friction_card(s: &UiState, k: &Kit, v: &ProjectView, slug: &str, idx: usize, entry: &FrictionEntry, now: i64) -> El {
    let thread_meta = v.threads.iter().find(|t| t.id == entry.thread);
    let title = thread_meta.map(|t| t.title.trim()).filter(|t| !t.is_empty()).unwrap_or("Archived thread").to_owned();
    let tid = entry.thread.clone();
    let title_text = trunc::thread_title(
        text(title.clone())
            .key(format!("overview-friction-thread:{idx}"))
            .font(k.ty.text_xsmall_medium)
            .color(if thread_meta.is_some() { k.c.text_accent } else { k.c.text_muted }),
        trunc::Mode::End(1),
        &title,
        &tid,
    );
    let thread_el = if thread_meta.is_some() {
        k.interactive(
            row()
                .shrink()
                .min_w(0.0)
                .radius(k.radius.xs)
                .role("button")
                .label(format!("Open thread {title}"))
                .focusable(true)
                .child(title_text.shrink().min_w(0.0)),
        )
        .on_press(move |s: &mut UiState| {
            s.open_menu = None;
            s.open_thread(&tid);
        })
    } else {
        title_text.shrink().min_w(0.0)
    };
    let age = theme::age(now, entry.ts);
    let ago = if age == "just now" { age } else { format!("{age} ago") };
    let meta = row().w_full().min_w(0.0).gap(8.0).center_y().child(thread_el).child(theme::faint(k, format!("turn {} · {ago}", entry.turn)).nowrap());
    let what = text(entry.what.clone()).key(format!("overview-friction-what:{idx}")).font(k.ty.ui).color(k.c.text_base).wrap_anywhere().w_full().min_w(0.0);
    let matched_fix = match_friction_fix(s, v, slug, entry);
    let fix_preview = friction_fix_preview(k, idx, matched_fix.as_ref());
    let fix_btn = friction_fix_button(k, v, slug, idx, entry, matched_fix);
    theme::lifted_card(k).key(format!("overview-friction-item:{idx}")).w_full().min_w(0.0).padding(10.0).gap(6.0).role("listitem")
        .child(what).child(meta).children(friction_evidence(s, k, idx, entry)).children(fix_preview)
        .child(friction_actions(k, slug, idx, entry, &title, v.friction.len(), fix_btn))
}

fn friction_expand_key(e: &FrictionEntry) -> String {
    format!("{}:{}:{}:{}", e.ts, e.thread, e.turn, e.what)
}

fn coordinator_prompt(e: &FrictionEntry, title: &str) -> String {
    let mut out = format!(
        "Investigate this tooling note reported by @{} ({title}, turn {}):\n\nWhat: {}",
        e.thread, e.turn, e.what
    );
    if !e.evidence.trim().is_empty() {
        out.push_str(&format!("\nEvidence: {}", e.evidence));
    }
    out.push_str("\n\nCheck whether it still reproduces on main. If so, start a focused fix thread.");
    out
}

/// The sheet's side padding: the dialog header's.
pub const SHEET_PAD: f32 = theme::SHEET_PAD;
