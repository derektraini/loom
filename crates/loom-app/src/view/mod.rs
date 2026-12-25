//! The window: sidebar · centre (the conversation, an open thread, or Review) · "Needs you"
//! queue, with the Overview sheet over it, plus full-window Settings pages.

pub mod activity_rail;
pub mod advisor;
pub mod board;
pub mod constellation;
pub mod context;
pub mod files;
pub mod conversation;
pub mod dialog;
pub mod improve;
pub mod loom_settings;
pub mod log_card;
pub mod mention;
pub mod model_deck;
pub mod new_project;
pub mod openui;
pub mod overview;
pub mod palette;
pub mod plan;
pub mod ports;
pub mod queue;
pub mod review;
pub mod scheduled;
pub mod settings;
pub mod slash;
pub mod terminal;
pub mod tour;
pub mod sidebar;
pub mod thread;
pub mod checks;
pub mod viewer;
pub mod whats_new;

use crate::state::{Confirm, Screen, UiState};
use crate::theme;
use crate::trunc;
use loom_core::hub::Command;
use rune::{Cx, El, col, row, text};
use rune_kit::shell::{self, Page, PaneState, SplitView, Toolbar};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, ToastRegion};
use dialog::Dialog;

/// What a conversation or transcript row is assumed to measure before it is first laid out.
/// Both lists are virtualized: only the rows near the viewport get layout, text and scene
/// nodes, so a frame costs the same with 50 entries or 5,000.
pub const HISTORY_ROW_ESTIMATE: f32 = 72.0;

pub fn view(s: &UiState, cx: &mut Cx<UiState>) -> El {
    // Loom Settings > General can pin light or dark (System follows macOS live) and Density.
    let k = theme::kit_for(s.dark(cx.system_dark()), s.density());
    if s.motion.force_reduced {
        cx.reduced_motion(true);
    }
    s.reduced_motion.set(cx.is_reduced_motion());
    s.terminal.dark.set(Some(k.dark));
    // One house tooltip for every `.help` in the app (R4.14).
    cx.help_look(theme::help_look(&k));
    let on_split = matches!(s.screen, Screen::Main | Screen::Review) || (s.screen == Screen::Settings && s.project().is_none());
    let traffic_layout = if on_split && s.effective_sidebar_mode() == loom_core::model::SidebarMode::Collapsed {
        crate::macos_chrome::TrafficLightLayout::Vertical { rail_width: crate::rail::SIDEBAR_COLLAPSED as u16 }
    } else {
        crate::macos_chrome::TrafficLightLayout::Horizontal
    };
    crate::macos_chrome::sync(traffic_layout);
    let mut layer: Vec<El> = Vec::new();
    let body = match s.screen {
        Screen::Settings if s.project().is_some() => settings::page(s, cx, &k, &mut layer),
        Screen::LoomSettings => loom_settings::page(s, cx, &k, &mut layer),
        Screen::Main | Screen::Settings | Screen::Review => main_screen(s, cx, &k, &mut layer),
    };
    if s.screen == Screen::Main && s.checkpoints_open().is_none() && s.prompt_snapshot_open().is_none() {
        // The Checkpoints sheet covers the transcript, so a selection under it shows no chip.
        crate::prose::cite_chip(s, cx, &k, &mut layer);
    }
    crate::prose::run_menu(s, &k, &mut layer);
    launch_mark(s, &k, &mut layer);
    new_project::dialog(s, &k, &mut layer);
    crate::icons::customize_modal(s, &k, &mut layer);
    dialog::fork_thread_dialog(s, &k, &mut layer);
    dialog::checkout_pr_dialog(s, &k, &mut layer);
    overview::sheet(s, &k, &mut layer);
    constellation::sheet(s, cx, &k, &mut layer);
    whats_new::sheet(s, &k, &mut layer);
    // ----
    slash::popup(s, &k, &mut layer);
    mention::popup(s, &k, &mut layer);
    sidebar::rail_hover_card(s, cx, &k, &mut layer);
    // The artifact viewer sits over every page and dialog but a confirmation.
    viewer::overlay(s, cx, &k, &mut layer);
    confirm_dialog(s, &k, &mut layer);
    openui::expanded_dialog(s, &k, &mut layer);
    palette::palette(s, &k, &mut layer);
    // Keep toasts outside `app-surface` so modals scoped to `app-surface` (such as Overview and
    // its Tooling notes popover) never swallow clicks on an Undo toast.
    let surface = rune::el().key("app-surface").w_full().h_full().child(body).children(layer);
    let mut toasts = Vec::new();
    toasts_overlay(s, &k, &mut toasts);
    rune_kit::root(surface, toasts)
}

/// Mount Loom's stacked toasts onto an overlay layer (shared by `view` and `loom-playground`).
pub fn toasts_overlay(s: &UiState, k: &Kit, layer: &mut Vec<El>) {
    if s.toasts.is_empty() { return; }
    let right = if s.project().is_some() && s.inspector.is_open() && !s.queue.narrow.get() && s.screen == Screen::Main { s.inspector.width() + 24.0 } else { 32.0 };
    let mut region = ToastRegion::new().pin(None, None, Some(right), Some(48.0));
    for t in &s.toasts {
        let id = t.id;
        // Toasts stack, so each Undo is named for its own toast ("Undo: Deleted the …").
        let undo_name = format!("Undo: {}", t.text);
        let action = if t.undo.is_some() || t.local_undo.is_some() {
            let (cmd, local) = (t.undo.clone(), t.local_undo.clone());
            Some(rune_kit::Button::new("Undo").variant(rune_kit::ButtonVariant::Outline).control_size(rune_kit::ControlSize::Regular).on_press(move |s: &mut UiState, tx: &mut rune::Tx| {
                if let Some(c) = &cmd {
                    s.send(c.clone());
                }
                if let Some(local) = &local {
                    match local {
                        crate::state::LocalUndo::ResumeTourGuide => tour::resume(s, tx),
                        crate::state::LocalUndo::RestoreCoordinatorDraft(stash) => { s.restore_coordinator_draft((**stash).clone()); tx.focus("composer-input", false); }
                        crate::state::LocalUndo::RestoreDismissedIdea { slug, index, idea } => s.restore_dismissed_idea(slug, *index, (**idea).clone()),
                        crate::state::LocalUndo::RestoreChecks { slug, tid, checks } => {
                            for check in checks { s.send(Command::RestoreCheck { slug: slug.clone(), tid: tid.clone(), check: Box::new(check.clone()) }); }
                        }
                        crate::state::LocalUndo::RestoreTrustedPairs { slug, pairs } => { if let Some(p) = s.projects.iter_mut().find(|p| p.slug == *slug) { p.trusted_query_pairs = pairs.clone(); } }
                    }
                }
                s.toasts.retain(|x| x.id != id);
            }).build(k).press_scale(theme::motion::PRESS_SCALE).label(undo_name).key("undo"))
        } else {
            t.copy_error.clone().map(|err| {
                rune_kit::Button::new("Copy error").variant(rune_kit::ButtonVariant::Outline).control_size(rune_kit::ControlSize::Regular).on_press(move |s: &mut UiState, tx: &mut rune::Tx| { tx.copy(&err); s.toast("Copied error to clipboard"); }).build(k).press_scale(theme::motion::PRESS_SCALE).help("Copy full build error to clipboard").key("toast-copy-error")
            })
        };
        region = region.toast(dialog::toast(k, format!("toast:{id}"), t.text.clone(), t.error_loc.clone(), action, move |s: &mut UiState| s.toasts.retain(|x| x.id != id)));
    }
    layer.push(region.build(k));
}

/// Full-bleed hit shield pinned behind a non-modal popover's children so hovering or clicking
/// padding and gaps inside the popover never bleeds through to conversation links or controls
/// underneath, without advertising the dialog itself as a clickable control in AccessKit.
pub(super) fn popover_hit_shield() -> El {
    rune::el()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .on_background_press(|_: &mut UiState, tx: &mut rune::Tx| tx.live_only())
        .cursor(rune::Cursor::Default)
        .a11y_hidden()
}

/// The one line beside a control whose last write did not go through (`write-error:<key>`).
pub fn write_error(s: &UiState, k: &Kit, key: &str) -> Option<El> {
    let msg = s.writes.error(key)?;
    Some(theme::motion::appear(text(msg.to_owned()).key(format!("write-error:{key}")).font(k.ty.text_xsmall).color(k.c.danger.icon).wrap().w_full(), theme::motion::CARD))
}

/// The toolbar's title on every screen: the project's name in Geist Serif 20 pt at the leading
/// edge, cut at the end when the toolbar is narrow, with the whole name as tooltip.
fn toolbar_title(s: &UiState, k: &Kit) -> El {
    let title = if s.screen == Screen::LoomSettings { "Loom".to_owned() } else { s.project().map(|p| p.name.clone()).unwrap_or_else(|| "Loom".to_owned()) };
    trunc::end(text(title.clone()).key("title").font(theme::serif_style(k, 20.0, 24.0, -0.35)).color(k.c.text_base), title)
}

/// The main screen's toolbar title: the project's name, while a thread is open the path
/// `<project> › <thread title>`, and in Review `<project> › <thread title> › Review`
/// (DESIGN.md, Navigation > Path), all in Geist Serif 20 pt. The project segment, in Muted Ink,
/// is the way back to the coordinator: its words keep their place on a flip, it carries the
/// unread dot, and it gives way first (its name at most 180 pt). In Review, the thread segment
/// is muted and clickable back to the thread, and "Review" sits in Ink at the trailing end.
/// Full-window pages (Settings) keep the plain title ([`toolbar_title`]).
fn toolbar_review_crumbs(k: &Kit, serif: rune::TextStyle, tid: &str, thread_title: &str, title_w: f32) -> (El, El) {
    let tid_owned = tid.to_owned();
    let title_el = trunc::thread_title(
        text(thread_title.to_owned()).key("thread-title").font(serif).color(k.c.text_muted).group_color(k.c.text_base),
        trunc::Mode::End(1),
        thread_title,
        tid,
    )
    .shrink()
    .min_w(0.0);
    let thread_crumb = row()
        .key("review-back")
        .h(28.0)
        .center_y()
        .shrink()
        .min_w(title_w.min(64.0))
        .hover_group()
        .role("button")
        .label(format!("{thread_title}: back to thread"))
        .help(format!("Back to thread {thread_title}"))
        .focusable(true)
        .on_press(move |s: &mut UiState, tx: &mut rune::Tx| {
            tx.instant();
            s.cancel_comment();
            s.screen = Screen::Main;
            s.open_thread(&tid_owned);
        })
        .child(title_el);
    let review_crumb = text("Review")
        .key("review-crumb")
        .font(serif)
        .color(k.c.text_base)
        .nowrap()
        .transition(rune::Transition::opacity())
        .transition_motion(theme::motion::ease_out(0.14), theme::motion::ease_out(0.11));
    (thread_crumb, review_crumb)
}

fn toolbar_path(s: &UiState, k: &Kit, centre_w: f32) -> El {
    let in_review = s.screen == Screen::Review && s.review.is_some();
    let tid = if in_review { s.review.as_ref().map(|r| r.tid.as_str()) } else { s.open_thread.as_deref() };
    let Some(tid) = tid else { return toolbar_title(s, k) };
    let t = s.thread(tid);
    if t.is_none() && !in_review {
        return toolbar_title(s, k);
    }
    let thread_title = t.map(|t| t.title.clone()).unwrap_or_else(|| tid.to_owned());
    let project = s.project().map(|p| p.name.clone()).unwrap_or_else(|| "Loom".to_owned());
    let serif = theme::serif_style(k, 20.0, 24.0, -0.35);
    let unread = s.coordinator_unread();
    let title_w = rune::text::measure(&thread_title, &[], serif, None).0;
    let trailing_reserve = if in_review { 290.0 } else { 230.0 };
    let max_name = (centre_w - trailing_reserve).clamp(72.0, if in_review { 140.0 } else { 180.0 });
    let name = trunc::end(text(project.clone()).key("title").font(serif).color(k.c.text_muted).group_color(k.c.text_base), project.clone()).max_w(max_name);
    let mut back = row()
        .key("thread-back")
        .h(28.0)
        .gap(6.0)
        .center_y()
        .hover_group()
        .role("button")
        .label(if unread { format!("{project}: back to the coordinator, new reply") } else { format!("{project}: back to the coordinator") })
        .help(if unread { "Back to the coordinator. It wrote since you last looked." } else { "Back to the coordinator" })
        .focusable(true)
        .child(name);
    if unread {
        back = back.child(rune::el().key("thread-back-unread").size(7.0, 7.0).radius(3.5).fill(k.c.bg_accent).a11y_hidden());
    }
    let back = back.on_press(|s: &mut UiState, tx: &mut rune::Tx| {
        tx.instant();
        s.cancel_comment();
        s.screen = Screen::Main;
        s.open_thread = None;
        s.checkpoints = None;
    });
    let mut path = row()
        .key("toolbar-path")
        .gap(6.0)
        .center_y()
        .shrink()
        .min_w(0.0)
        .child(back)
        .child(rune::icon(&theme::CHEVRON, 14.0).color(k.c.text_faint).a11y_hidden());
    if in_review {
        let (thread_crumb, review_crumb) = toolbar_review_crumbs(k, serif, tid, &thread_title, title_w);
        path = path.child(thread_crumb).child(rune::icon(&theme::CHEVRON, 14.0).color(k.c.text_faint).a11y_hidden()).child(review_crumb);
    } else {
        let title = trunc::thread_title(text(thread_title.clone()).key("thread-title").font(serif).color(k.c.text_base), trunc::Mode::End(1), &thread_title, tid).shrink().min_w(title_w.min(80.0));
        path = path.child(title);
    }
    path
}

/// Shared centered column width for Project Settings and Loom Settings (header, tab bar, content).
pub const SETTINGS_COLUMN: f32 = 680.0;

/// A full-window surface (Settings, Loom Settings) in the main screen's chrome (R6.24): the
/// titlebar row is the main screen's (the project's name at the leading edge, nothing beside the
/// traffic lights); Back, the surface's title in Geist Serif 20 pt, and its actions align cleanly
/// with the centered 680 pt tab bar and content column below. Escape goes back (`on_key`).
pub fn surface(cx: &mut Cx<UiState>, s: &UiState, k: &Kit, back: El, title: String, actions: Vec<El>, body: El) -> El {
    surface_with_mist(cx, s, k, back, title, actions, body, None)
}

#[expect(clippy::too_many_arguments, reason = "each argument is an independent input; a parameter type comes with the type cuts")]
pub fn surface_with_mist(cx: &mut Cx<UiState>, s: &UiState, k: &Kit, back: El, title: String, actions: Vec<El>, body: El, _mist: Option<rune::Color>) -> El {
    let heading = trunc::end(text(title.clone()).key("page-title").font(theme::serif_style(k, 20.0, 24.0, -0.35)).color(k.c.text_base), title);
    let header_inner = row()
        .key("page-header")
        .w_full()
        .max_w(SETTINGS_COLUMN)
        .pt(8.0)
        .pb(4.0)
        .gap(8.0)
        .center_y()
        .child(back)
        .child(col().grow(1.0).shrink().min_w(0.0).child(heading))
        .children(actions);
    let header = row().w_full().justify_center().px(24.0).child(header_inner);
    let mut content = col().w_full().h_full().min_h(0.0).child(header);
    if let Some(w) = crate::strip::model(s).waiting {
        content = content.child(row().w_full().justify_center().px(24.0).pb(8.0).child(col().w_full().max_w(SETTINGS_COLUMN).child(conversation::waiting_banner(k, &w))));
    }
    let inset = cx.titlebar_inset();
    let full_screen = cx.is_full_screen() || (inset <= 0.0 && crate::macos_chrome::horizontal_inset().is_none());
    let content = content.child(col().w_full().grow(1.0).min_h(0.0).child(body));
    Page::new(content).leading(toolbar_title(s, k)).titlebar_inset(effective_horizontal_inset(inset, full_screen)).frame_inset(8.0).toolbar_in_panel().build(k)
}

fn main_toolbar(s: &UiState, k: &Kit, centre_w: f32, narrow: bool, extra_leading: f32) -> Toolbar {
    let leading = if extra_leading > 0.5 {
        row().pl(extra_leading).center_y().shrink().min_w(0.0).child(toolbar_path(s, k, centre_w))
    } else {
        toolbar_path(s, k, centre_w)
    };
    let mut toolbar = Toolbar::new().leading(leading);
    if let Some(b) = crate::devbuild::toolbar_button(s, k) {
        toolbar = toolbar.trailing(b);
    }
    if s.project().is_none() {
        return toolbar;
    }
    let open = s.inspector.is_open();
    let attention = s.view().is_some_and(|v| v.attention);
    let gear = theme::icon_button(k, &theme::SLIDERS, "Project Settings")
        .help("Project Settings · ⌘;")
        .on_press(|s: &mut UiState| s.open_project_settings())
        .build()
        .key("settings-open");
    let term_open = s.terminal.open;
    let term = theme::icon_button(k, &theme::TERMINAL, "Terminal")
        .help(if term_open { "Hide terminal · ⌘J" } else { "Terminal · ⌘J" })
        .expanded(term_open)
        .on_press(|s: &mut UiState, tx: &mut rune::Tx| if s.terminal.open { crate::terminal::hide(s, tx) } else { crate::terminal::open(s, tx) })
        .build()
        .key("terminal-toggle");
    if s.is_tour_active() {
        toolbar = toolbar.trailing(tour::sandbox_pill(k));
    }
    toolbar = toolbar.trailing(constellation::toolbar_trigger(s, k));
    let term = row().child(term).children(s.terminal.chrome.busy_hidden.then(|| theme::dot(k.c.text_accent).key("terminal-busy-dot").pin(None, Some(3.0), Some(3.0), None)));
    toolbar = toolbar.trailing(term).trailing(gear);
    if narrow {
        return toolbar.trailing(queue::badge(s, k, true));
    }
    if !open && queue::count(s) > 0 {
        toolbar = toolbar.trailing(queue::badge(s, k, false));
    }
    let toggle = theme::icon_button(k, &shell::INSPECTOR, if open { "Hide Needs you" } else { "Show Needs you" })
        .help(if open { "Hide Needs you · ⌥⌘I" } else { "Show Needs you · ⌥⌘I" })
        .expanded(open)
        .on_press(|s: &mut UiState| s.toggle_queue())
        .build()
        .key("needs-toggle");
    let show_dot = attention && !open && queue::count(s) == 0;
    let toggle = row().child(toggle).children(show_dot.then(|| theme::dot(k.c.text_accent).key("needs-dot").pin(None, Some(3.0), Some(3.0), None)));
    toolbar.trailing(toggle)
}

fn effective_horizontal_inset(inset: f32, full_screen: bool) -> f32 {
    if full_screen {
        return 0.0;
    }
    crate::macos_chrome::horizontal_inset().unwrap_or(inset)
}

fn sidebar_toggle_x(mode: loom_core::model::SidebarMode, split_inset: f32) -> f32 {
    use loom_core::model::SidebarMode;
    let lights = if split_inset > 0.0 { split_inset + 8.0 } else { 12.0 };
    match mode {
        SidebarMode::Expanded => lights,
        SidebarMode::Collapsed => crate::rail::SIDEBAR_COLLAPSED + 12.0,
        SidebarMode::Hidden => lights.max(20.0),
    }
}

fn sidebar_toggle_overlay(mode: loom_core::model::SidebarMode, k: &Kit, split_inset: f32) -> El {
    let expanded = mode == loom_core::model::SidebarMode::Expanded;
    let label = if expanded { "Collapse sidebar" } else { "Expand sidebar" };
    let side = 32.0;
    let x = sidebar_toggle_x(mode, split_inset);
    let top = 8.0 + (48.0 - side) / 2.0;
    theme::icon_button(k, &shell::SIDEBAR, label)
        .row()
        .help(format!("{label} · ⇧⌘B"))
        .expanded(expanded)
        .on_press(|s: &mut UiState, tx: &mut rune::Tx| {
            if s.reduced_motion.get() {
                tx.instant();
            } else {
                tx.motion_curve(theme::motion::ease_out(0.20));
            }
            s.toggle_sidebar();
        })
        .build()
        .key("sidebar-toggle")
        .absolute(x, top)
}

fn sidebar_toolbar_pad(mode: loom_core::model::SidebarMode) -> f32 {
    use loom_core::model::SidebarMode;
    match mode {
        SidebarMode::Expanded => 0.0,
        SidebarMode::Collapsed | SidebarMode::Hidden => 32.0 + 8.0,
    }
}

fn sidebar_split(s: &UiState, k: &Kit, main: El, sw: f32, vertical_lights: bool, layer: &mut Vec<El>) -> SplitView {
    use loom_core::model::SidebarMode;
    let sb_content = sidebar::sidebar(s, k, vertical_lights, layer);
    match s.sidebar_mode {
        SidebarMode::Collapsed => SplitView::new(main).sidebar(&s.collapsed_sidebar, |s: &mut UiState| &mut s.collapsed_sidebar, sb_content),
        SidebarMode::Expanded => {
            let side = crate::rail::drawn(&s.sidebar, sw);
            SplitView::new(main).sidebar(&side, |s: &mut UiState| &mut s.sidebar, sb_content)
        }
        SidebarMode::Hidden => SplitView::new(main).sidebar(&s.sidebar, |s: &mut UiState| &mut s.sidebar, sb_content),
    }
}

/// The main screen: sidebar · centre · "Needs you" queue. The centre is the coordinator's
/// conversation, or the open thread under its toolbar path. The queue docks in the right
/// rail; when the window leaves the centre less than `CENTRE_MIN`, it floats from a toolbar badge.
fn main_screen(s: &UiState, cx: &mut Cx<UiState>, k: &Kit, layer: &mut Vec<El>) -> El {
    use loom_core::model::SidebarMode;
    let has_project = s.project().is_some();
    let mode = s.effective_sidebar_mode();
    let window = cx.layout_with("split", |r| r[2].round()).unwrap_or(crate::SIZE.0);
    let fit = |p: &PaneState| p.is_open().then(|| (p.width(), p.min_width()));
    let sb_fit = match mode {
        SidebarMode::Expanded => Some((s.sidebar.width(), s.sidebar.min_width())),
        SidebarMode::Collapsed => Some((crate::rail::SIDEBAR_COLLAPSED, crate::rail::SIDEBAR_COLLAPSED)),
        SidebarMode::Hidden => None,
    };
    let (sw, rw) = crate::rail::fit(window, sb_fit, has_project.then(|| (s.inspector.width(), s.inspector.min_width())));
    let narrow = has_project && window - if mode == SidebarMode::Hidden { 0.0 } else { sw } - rw < queue::CENTRE_MIN;
    s.queue.narrow.set(narrow);
    let (sw, rw) = match (has_project, narrow) {
        (true, false) => crate::rail::fit(window, sb_fit, fit(&s.inspector)),
        _ => (crate::rail::fit(window, sb_fit, None).0, 0.0),
    };
    let shown_side_w = if mode == SidebarMode::Hidden { 0.0 } else { sw };
    let fallback_centre = (window - shown_side_w - if !narrow && s.inspector.is_open() { rw } else { 0.0 }).max(316.0);
    let centre_w = cx.layout_with("main-pane", |r| r[2]).unwrap_or(fallback_centre);
    let centre_h = cx.layout_with("main-pane", |r| r[3]).unwrap_or(crate::SIZE.1 - 64.0);
    let inset = cx.titlebar_inset();
    let full_screen = cx.is_full_screen() || (inset <= 0.0 && crate::macos_chrome::horizontal_inset().is_none());
    let split_inset = effective_horizontal_inset(inset, full_screen);
    let vertical_lights = mode == SidebarMode::Collapsed && !full_screen;
    let toolbar = main_toolbar(s, k, centre_w, narrow, sidebar_toolbar_pad(mode));
    let in_review = s.screen == Screen::Review && s.review.is_some() && has_project;
    let main = if in_review {
        review::view(s, k, centre_w, centre_h, layer)
    } else {
        match s.open_thread.as_deref() {
            Some(tid) if has_project => thread::view(s, cx, k, tid, centre_w, centre_h, layer),
            _ => conversation::pane(s, cx, k, centre_w, layer),
        }
    };
    let main = match tour::guide_strip(s, k) {
        Some(strip) => col().w_full().h_full().min_h(0.0).child(strip).child(main.w_full().grow(1.0).min_h(0.0)),
        None => main,
    };
    let main = centre(s, cx, k, main, has_project, layer);
    let mut split = sidebar_split(s, k, main, sw, vertical_lights, layer);
    if has_project {
        let mut rail = if s.inspector.is_open() { crate::rail::drawn(&s.inspector, rw) } else { s.inspector };
        let docked = if narrow {
            rail.set_open(false);
            if s.queue.overlay { layer.push(queue::floating(s, k)); }
            col()
        } else {
            let card = col().key("needs-rail").role("region").label("Queue").w_full().grow(1.0).min_h(0.0).radius(theme::PANE_RADIUS).fill(theme::rail(k)).clip_rounded(theme::PANE_RADIUS).child(queue::needs_you(s, k).grow(1.0).min_h(0.0));
            col().w_full().h_full().pl(6.0).pr(8.0).pb(8.0).child(card)
        };
        split = split.inspector(&rail, |s: &mut UiState| &mut s.inspector, docked);
    }
    let built = split.toolbar(toolbar).hide_sidebar_toggle().titlebar_inset(split_inset).frame_inset(8.0).toolbar_in_panel().sidebar_padding(0.0, 0.0).reduced_motion(cx.is_reduced_motion()).build(k);
    // Mount sidebar-toggle before SplitView so it sits at the leading AXWindow position while
    // `paint_order(1)` keeps it visually and hit-test above the split chrome across all 3 modes.
    rune::el().w_full().h_full().child(sidebar_toggle_overlay(mode, k, split_inset).paint_order(1)).child(built)
}

fn centre_resize_pill(k: &Kit, split_y: f32, hovered: bool) -> El {
    let pill = rune::el()
        .key("terminal-resize-pill")
        .size(32.0, 3.0)
        .radius(1.5)
        .fill(k.c.text_faint.alpha(if k.dark { 0.55 } else { 0.45 }))
        .opacity(if hovered { 1.0 } else { 0.0 })
        .a11y_hidden();
    row()
        .key("terminal-resize-pill-row")
        .pin(Some(0.0), Some(split_y), Some(0.0), None)
        .h(theme::TERM_GAP)
        .center()
        .inert()
        .a11y_hidden()
        .child(pill)
}

/// The centre page, with the terminal pane under it while it is open (the full centre width, an
/// 8 pt gap, 18 pt corners). Closed, the page sits in the same keyed slots the split uses, so
/// opening the pane never remounts the page (its scroll and focus stay).
fn centre(s: &UiState, cx: &mut Cx<UiState>, k: &Kit, main: El, has_project: bool, layer: &mut Vec<El>) -> El {
    const KEY: &str = "centre-split";
    if !(s.terminal.open && has_project && matches!(s.screen, Screen::Main | Screen::Review)) {
        let first = rune::el().key("split-first").w_full().grow(1.0).min_w(0.0).min_h(0.0).child(main.w_full().h_full().min_w(0.0).min_h(0.0));
        let split = rune::el().key(KEY).w_full().h_full().min_w(0.0).min_h(0.0).child(col().key("split-panes").w_full().h_full().min_w(0.0).min_h(0.0).child(first));
        return rune::el().key("centre-split-wrap").w_full().h_full().min_w(0.0).min_h(0.0).child(split);
    }
    let h = cx.layout_with(KEY, |r| r[3]).unwrap_or(crate::SIZE.1 - 60.0).max(1.0);
    let avail = (h - theme::TERM_GAP).max(1.0);
    let height = crate::terminal::fitted_height(s.terminal.height, h).min(avail);
    let ratio = (1.0 - height / avail).clamp(0.0, 1.0);
    let split_y = ratio * avail;
    let pane = terminal::pane(s, k, layer, s.reduced_motion.get());
    let split = rune_kit::shell::SplitPane::vertical(ratio, main, pane)
        .key(KEY)
        .min_sizes(theme::TERM_PAGE_KEEP, 0.0)
        .divider_width(theme::TERM_GAP)
        .handle_size(theme::TERM_GAP)
        .divider_color(rune::Color::TRANSPARENT)
        .active_color(rune::Color::TRANSPARENT)
        .label("Resize terminal")
        .on_change(move |s: &mut UiState, r: f32| {
            let nh = (1.0 - r) * avail;
            if nh < theme::TERM_CLOSE_BELOW {
                s.terminal.open = false;
                s.terminal.focus = crate::terminal::TermFocus::default();
                s.terminal.chrome.resize_hovered = false;
            } else {
                s.terminal.height = nh.max(theme::TERM_MIN);
            }
        })
        .on_double_press(move |s: &mut UiState| {
            let max = (h - theme::TERM_PAGE_KEEP - theme::TERM_GAP).max(theme::TERM_MIN);
            s.terminal.height = if (s.terminal.height - theme::TERM_HEIGHT).abs() < 1.0 { max } else { theme::TERM_HEIGHT };
        })
        .build(k);
    rune::el()
        .key("centre-split-wrap")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .on_pointer_move_local(move |s: &mut UiState, p: rune::PointerEvent, tx: &mut rune::Tx| {
            let over = p.y >= split_y - 2.0 && p.y <= split_y + theme::TERM_GAP + 2.0;
            if s.terminal.chrome.resize_hovered != over { s.terminal.chrome.resize_hovered = over; } else { tx.live_only(); }
        })
        .on_hover_change(|s: &mut UiState, inside: bool, tx: &mut rune::Tx| {
            if !inside && s.terminal.chrome.resize_hovered { s.terminal.chrome.resize_hovered = false; } else { tx.live_only(); }
        })
        .child(split)
        .child(centre_resize_pill(k, split_y, s.terminal.chrome.resize_hovered))
}

/// The launch moment: the letter-mark fades out through dither in under 300 ms. Any input skips
/// it (a press lands here; a key is caught in `on_key`).
fn launch_mark(s: &UiState, k: &Kit, layer: &mut Vec<El>) {
    let Some(start) = s.launch else { return };
    let p = (((s.clock - start) / theme::motion::LAUNCH) as f32).clamp(0.0, 1.0);
    // Ease-out: most of the mark is gone early, the last dots linger.
    let presence = (1.0 - p).powi(3);
    layer.push(
        rune::el()
            .key("launch")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .center()
            .fill(k.c.page.alpha(presence))
            .a11y_hidden()
            .on_press(|s: &mut UiState| s.launch = None)
            .child(crate::dither::mark(96.0, presence, k.c.text_accent)),
    );
}

fn close_confirm(s: &mut UiState) {
    s.confirm = None;
}

fn confirm_actions(k: &Kit, accept: El) -> El {
    row()
        .w_full()
        .gap(8.0)
        .justify_end()
        .child(Button::new("Cancel").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).on_press(close_confirm).build(k).press_scale(theme::motion::PRESS_SCALE).key("confirm-cancel"))
        .child(accept)
}

fn confirm_delete(k: &Kit, slug: &str, name: &str, worktrees: usize, remove_worktrees: bool, layer: &mut Vec<El>) {
    let slug = slug.to_owned();
    let mut body = col().w_full().gap(12.0).child(
        text("This removes the project's conversation, memory, library and thread transcripts from this Mac. Branches are always kept.").font(k.ty.small).color(k.c.text_muted).wrap(),
    );
    if worktrees > 0 {
        body = body.child(
            rune_kit::Checkbox::new(remove_worktrees)
                .label(format!("Also remove {} (dirty ones are kept)", loom_core::words::plural(worktrees, "clean thread worktree")))
                .on_toggle(|s: &mut UiState| {
                    if let Some(Confirm::Delete { remove_worktrees, .. }) = &mut s.confirm {
                        *remove_worktrees = !*remove_worktrees;
                    }
                })
                .build(k)
                .key("confirm-worktrees"),
        );
    }
    let accept = Button::new("Delete project")
        .variant(ButtonVariant::Danger)
        .on_press(move |s: &mut UiState| {
            s.send(Command::Delete { slug: slug.clone(), remove_worktrees, skip_teardown: false });
            s.confirm = None;
            s.screen = Screen::Main;
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("confirm-delete");
    Dialog::new("confirm", format!("Delete \"{name}\"?")).open(true).width(460.0).fit().on_close(close_confirm).child(body.child(confirm_actions(k, accept))).build(k, layer);
}

fn confirm_delete_blocked(k: &Kit, slug: &str, name: &str, failures: &[(String, String)], layer: &mut Vec<El>) {
    let slug = slug.to_owned();
    let mut body = col().w_full().gap(8.0).child(text("A teardown command failed, so nothing was deleted. Delete Anyway removes the worktrees without running it again (a worktree with uncommitted changes is still kept).").font(k.ty.small).color(k.c.text_muted).wrap());
    for (i, (title, why)) in failures.iter().enumerate() {
        let line = format!("{title}: {why}");
        body = body.child(trunc::end_lines(text(line.clone()).key(format!("confirm-teardown:{i}")).font(k.ty.mono).color(k.c.warning.icon).wrap_anywhere(), line, 3));
    }
    let accept = Button::new("Delete Anyway")
        .variant(ButtonVariant::Danger)
        .on_press(move |s: &mut UiState| {
            s.send(Command::Delete { slug: slug.clone(), remove_worktrees: true, skip_teardown: true });
            s.confirm = None;
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("confirm-delete-anyway");
    Dialog::new("confirm", format!("Teardown failed for \"{name}\"")).open(true).width(460.0).fit().on_close(close_confirm).child(body.child(confirm_actions(k, accept))).build(k, layer);
}

fn confirm_openui(s: &UiState, k: &Kit, c: &Confirm, layer: &mut Vec<El>) {
    let Confirm::OpenUi { target, action, label, confirm, danger, card } = c else { return };
    let (target, action, danger, card, label_owned) = (target.clone(), action.clone(), *danger, card.clone(), label.clone());
    let titles = openui::target_threads(s, &target);
    let (confirm_shown, confirm_tip) = openui::resolve_thread_ids(confirm, &titles);
    let does = openui::what_it_does(&target, &action);
    let (_, does_id_tip) = openui::resolve_thread_ids(&does, &titles);
    let mut says = text(confirm_shown).font(k.ty.ui).color(k.c.text_base).wrap().w_full().key("confirm-openui-says");
    if let Some(tip) = confirm_tip {
        says = says.help(tip);
    }
    let does_el = text(does.clone()).font(k.ty.caption()).color(k.c.text_muted).w_full().key("confirm-openui-does");
    let does_el = match does_id_tip {
        Some(tip) => trunc::cut_with_help(does_el, trunc::Mode::End(4), format!("{does} ({tip})")),
        None => trunc::end_lines(does_el, does, 4),
    };
    let body = col().w_full().gap(12.0).child(says).child(does_el);
    let accept = Button::new(label.clone())
        .variant(if danger { ButtonVariant::Danger } else { ButtonVariant::Contrast })
        .control_size(ControlSize::Regular)
        .on_press(move |s: &mut UiState, tx: &mut rune::Tx| {
            s.confirm = None;
            if openui::press(s, tx, &target, &action)
                && let loom_core::openui::Action::ToAssistant(msg) = &action
                && let Some(card) = &card
            {
                let (sc, ek, ck) = &**card;
                s.genui_cards.mark_answered(sc, ek, ck, label_owned.clone(), msg.clone());
            }
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("confirm-openui");
    Dialog::new("confirm", openui::confirm_title(label)).open(true).width(460.0).fit().on_close(close_confirm).child(body.child(confirm_actions(k, accept))).build(k, layer);
}

fn tot_swap_copy(s: &UiState, kind: crate::totbuild::TotAction, busy: bool) -> (String, String, &'static str) {
    use crate::totbuild::{TotAction, TotPhase};
    let staged_waiting = matches!(s.tot.phase, TotPhase::StagedWaitingConfirm { .. });
    let sha = s.tot.repo_probe.as_ref().and_then(|r| r.sha.as_deref());
    match kind {
        TotAction::BuildTot => {
            let sha_tag = sha.map(|h| format!(" ({h})")).unwrap_or_default();
            let title = if staged_waiting { format!("Swap /Applications/Loom.app to ToT{sha_tag} now?") } else { format!("Build & swap /Applications/Loom.app to ToT{sha_tag}?") };
            let desc = if staged_waiting {
                "Your local ToT bundle is built and staged. Quitting Loom will atomically swap /Applications/Loom.app and auto-roll back if launch fails."
            } else {
                "Phase 1 builds and stages while Loom stays open. Phase 2 quits Loom, backs up the current app, atomically swaps, and auto-rolls back if launch fails."
            };
            let cta = if staged_waiting { "Swap & Restart Now" } else if busy { "Build & Swap Anyway" } else { "Build & Swap to ToT" };
            (title, desc.to_owned(), cta)
        }
        TotAction::RevertRelease => {
            let title = if staged_waiting { "Swap /Applications/Loom.app to official release now?" } else { "Revert /Applications/Loom.app to latest official release?" };
            let desc = "Loom will download the latest release DMG, verify its SHA-256 checksum, quit Loom, atomically swap the bundle, and relaunch.";
            let cta = if staged_waiting { "Swap & Restart Now" } else if busy { "Revert & Restart Anyway" } else { "Revert to latest release" };
            (title.to_owned(), desc.to_owned(), cta)
        }
        TotAction::RestoreBackup => {
            let ver = s.tot.backup.as_ref().map(|b| b.identity.version.as_str()).unwrap_or("previous");
            let desc = "Loom will quit, atomically restore $LOOM_HOME/backups/Loom.app.prev into /Applications/Loom.app, and relaunch offline.";
            (format!("Restore pre-swap backup (Loom {ver})?"), desc.to_owned(), if busy { "Restore & Restart Anyway" } else { "Restore backup" })
        }
    }
}

fn tot_swap_busy_details(k: &Kit, mut body: El, active: &[crate::totbuild::ActiveThread], busy_terms: &[(String, String)]) -> El {
    let banner_msg = match (active.len(), busy_terms.len()) {
        (t, 0) => format!("{} {} currently active. Quitting Loom to swap interrupts in-flight turns until relaunch.", loom_core::words::plural(t, "thread"), if t == 1 { "is" } else { "are" }),
        (0, c) => format!("{} {} still running. Quitting Loom to swap stops them.", loom_core::words::plural(c, "terminal command"), if c == 1 { "is" } else { "are" }),
        (t, c) => format!("{} and {} are currently active. Quitting Loom to swap interrupts them until relaunch.", loom_core::words::plural(t, "thread"), loom_core::words::plural(c, "terminal command")),
    };
    body = body.child(theme::banner(k, k.c.warning.icon, banner_msg, None).key("confirm-tot-busy-banner"));
    if !active.is_empty() {
        let mut list = col().key("confirm-tot-active-threads").w_full().px(10.0).py(8.0).gap(6.0).radius(k.radius.md).fill(theme::log_well(k)).border(1.0, k.c.border_weak);
        for (i, t) in active.iter().take(6).enumerate() {
            list = list.child(
                row()
                    .key(format!("confirm-tot-thread-{i}"))
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(trunc::end(text(t.title.clone()).font(k.ty.caption()).color(k.c.text_base), t.title.clone()).grow(1.0).shrink())
                    .child(theme::pill(k, t.state.label(), theme::state_color(k, t.state))),
            );
        }
        if active.len() > 6 {
            list = list.child(text(format!("+{} more active", active.len() - 6)).font(k.ty.text_xsmall).color(k.c.text_muted));
        }
        body = body.child(list);
    }
    if !busy_terms.is_empty() {
        let mut tlist = col().key("confirm-tot-busy-terminals").w_full().px(10.0).py(8.0).gap(4.0).radius(k.radius.md).fill(theme::log_well(k)).border(1.0, k.c.border_weak);
        for (i, (scope, cmd)) in busy_terms.iter().take(4).enumerate() {
            tlist = tlist.child(
                row()
                    .key(format!("confirm-tot-term-{i}"))
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(text(format!("{scope}: {cmd}")).font(k.ty.caption()).color(k.c.text_base).wrap().grow(1.0).shrink())
                    .child(theme::pill(k, "Terminal", k.c.warning.icon)),
            );
        }
        body = body.child(tlist);
    }
    body
}

fn confirm_tot_swap(s: &UiState, k: &Kit, kind: crate::totbuild::TotAction, layer: &mut Vec<El>) {
    let active = crate::totbuild::active_threads(s);
    let busy_terms = crate::terminal::busy_sessions(s);
    let busy = !active.is_empty() || !busy_terms.is_empty();
    let dirty_count = s.tot.repo_probe.as_ref().map_or(0, |r| r.dirty_count);
    let (title, desc, cta) = tot_swap_copy(s, kind, busy);
    let mut body = col().w_full().gap(10.0).child(text(desc).key("confirm-tot-desc").font(k.ty.caption()).color(k.c.text_muted).wrap());
    if busy {
        body = tot_swap_busy_details(k, body, &active, &busy_terms);
    } else {
        body = body.child(
            theme::banner_icon(k, &theme::CHECK, k.c.success.icon, text("No threads are currently working. Safe to quit and swap cleanly.").font(k.ty.caption()).color(k.c.text_base).wrap().grow(1.0).shrink(), None)
                .key("confirm-tot-safe-banner"),
        );
    }
    if kind == crate::totbuild::TotAction::BuildTot && dirty_count > 0 {
        let changes = loom_core::words::plural(dirty_count, "uncommitted change");
        body = body.child(text(format!("Note: The working tree has {changes}. This ToT build includes them.")).key("confirm-tot-dirty-note").font(k.ty.caption()).color(k.c.warning.icon).wrap());
    }
    let actions = row()
        .w_full()
        .gap(8.0)
        .justify_end()
        .child(Button::new("Cancel").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).on_press(crate::totbuild::cancel_confirm).build(k).press_scale(theme::motion::PRESS_SCALE).key("confirm-cancel"))
        .child(Button::new(cta).variant(ButtonVariant::Contrast).control_size(ControlSize::Regular).on_press(crate::totbuild::accept_confirm).build(k).press_scale(theme::motion::PRESS_SCALE).key("confirm-tot-swap"));
    Dialog::new("confirm", title).open(true).width(460.0).fit().on_close(crate::totbuild::cancel_confirm).child(body.child(actions)).build(k, layer);
}

fn confirm_dev(s: &UiState, k: &Kit, busy: Option<usize>, layer: &mut Vec<El>) {
    match busy {
        Some(busy) => {
            let ready = s.dev.as_ref().is_some_and(|d| d.phase == crate::devbuild::Phase::Ready);
            let (title, copy, accept) = crate::devbuild::confirm_copy(busy, ready);
            let body = col().w_full().gap(12.0).child(text(copy).key("confirm-dev-body").font(k.ty.caption()).color(k.c.text_muted).wrap());
            let actions = row()
                .w_full()
                .gap(8.0)
                .justify_end()
                .child(Button::new("Cancel").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).on_press(crate::devbuild::cancel).build(k).press_scale(theme::motion::PRESS_SCALE).key("confirm-cancel"))
                .child(Button::new(accept).variant(ButtonVariant::Danger).control_size(ControlSize::Regular).on_press(crate::devbuild::accept).build(k).press_scale(theme::motion::PRESS_SCALE).key("confirm-dev-relaunch"));
            Dialog::new("confirm", title).open(true).width(460.0).fit().on_close(crate::devbuild::cancel).child(body.child(actions)).build(k, layer);
        }
        None => {
            let (title, copy) = s
                .dev
                .as_ref()
                .and_then(|d| d.synced.as_ref())
                .map(crate::devbuild::sync_blocked_copy)
                .unwrap_or_else(|| ("Could not pull latest commits".to_owned(), "Loom Dev could not fast-forward this checkout.".to_owned()));
            let body = col().w_full().gap(12.0).child(text(copy).key("confirm-dev-sync-body").font(k.ty.caption()).color(k.c.text_muted).wrap());
            let actions = row()
                .w_full()
                .gap(8.0)
                .justify_end()
                .child(Button::new("Cancel").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).on_press(crate::devbuild::cancel).build(k).press_scale(theme::motion::PRESS_SCALE).key("confirm-cancel"))
                .child(Button::new("Build local").variant(ButtonVariant::Contrast).control_size(ControlSize::Regular).on_press(crate::devbuild::accept).build(k).press_scale(theme::motion::PRESS_SCALE).key("confirm-dev-build-local"));
            Dialog::new("confirm", title).open(true).width(460.0).fit().on_close(crate::devbuild::cancel).child(body.child(actions)).build(k, layer);
        }
    }
}

fn confirm_terminal_dialogs(k: &Kit, c: &Confirm, layer: &mut Vec<El>) {
    match c {
        Confirm::EndTerminal { scope, job } => {
            let scope = scope.clone();
            let body = col().w_full().gap(12.0).child(text(format!("{job} is still running in this terminal. Ending the session stops it.")).key("confirm-terminal-body").font(k.ty.caption()).color(k.c.text_muted).wrap());
            let accept = Button::new(format!("End {job}")).variant(ButtonVariant::Danger).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| { s.confirm = None; crate::terminal::end_now(s, &scope); }).build(k).press_scale(theme::motion::PRESS_SCALE).key("confirm-end-terminal");
            Dialog::new("confirm", format!("End {job}?")).open(true).width(460.0).fit().on_close(close_confirm).child(body.child(confirm_actions(k, accept))).build(k, layer);
        }
        Confirm::CloseTerminalPane { scope, job } => {
            let scope = scope.clone();
            let body = col().w_full().gap(12.0).child(text(format!("{job} is still running in this split pane. Closing the pane stops it.")).key("confirm-terminal-body").font(k.ty.caption()).color(k.c.text_muted).wrap());
            let accept = Button::new("Close pane").variant(ButtonVariant::Danger).control_size(ControlSize::Regular).on_press(move |s: &mut UiState, tx: &mut rune::Tx| { s.confirm = None; crate::terminal::close_pane_now(s, &scope, tx); }).build(k).press_scale(theme::motion::PRESS_SCALE).key("confirm-close-terminal-pane");
            Dialog::new("confirm", format!("Close pane and stop {job}?")).open(true).width(460.0).fit().on_close(close_confirm).child(body.child(confirm_actions(k, accept))).build(k, layer);
        }
        Confirm::QuitTerminal { commands } => {
            let title = match commands.as_slice() {
                [(scope, cmd)] if matches!(cmd.as_str(), "Working" | "Queued" | "Merging") => format!("Quit Loom while {scope} is {}?", cmd.to_ascii_lowercase()),
                [(_, cmd)] => format!("Quit Loom while {cmd} is running?"),
                many => format!("{} active tasks are running", many.len()),
            };
            let mut body = col().w_full().gap(8.0);
            for (i, (scope, cmd)) in commands.iter().enumerate() {
                body = body.child(text(format!("{scope} · {cmd}")).key(format!("confirm-quit-terminal-item-{i}")).font(k.ty.caption()).color(k.c.text_base).wrap());
            }
            let summary = if commands.len() == 1 { "Quitting stops this in-flight task." } else { "Quitting stops these in-flight tasks." };
            body = body.child(text(summary).key("confirm-quit-terminal-body").font(k.ty.caption()).color(k.c.text_muted).wrap());
            let accept = Button::new("Quit anyway").variant(ButtonVariant::Danger).control_size(ControlSize::Regular).on_press(|s: &mut UiState, tx: &mut rune::Tx| { s.confirm = None; s.window.quit_confirmed = true; tx.quit(); }).build(k).press_scale(theme::motion::PRESS_SCALE).key("confirm-quit-terminal");
            Dialog::new("confirm", title).open(true).width(460.0).fit().on_close(close_confirm).child(body.child(confirm_actions(k, accept))).build(k, layer);
        }
        Confirm::StopPortProcess { pid, start_tvsec, start_tvusec, port, process } => {
            let (pid, start, port, process) = (*pid, (*start_tvsec, *start_tvusec), *port, process.clone());
            let title = format!("Stop {process} on :{port}?");
            let body = col().w_full().gap(12.0).child(text(format!("Send SIGTERM to {process} (pid {pid}) listening on :{port}? Loom checks the process identity immediately before signaling.")).key("confirm-stop-port-body").font(k.ty.caption()).color(k.c.text_muted).wrap());
            let accept = Button::new(format!("Stop {process}")).variant(ButtonVariant::Danger).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| { s.confirm = None; crate::ports::stop_process(s, pid, start, port, process.clone()); }).build(k).press_scale(theme::motion::PRESS_SCALE).key("confirm-stop-port");
            Dialog::new("confirm", title).open(true).width(460.0).fit().on_close(close_confirm).child(body.child(confirm_actions(k, accept))).build(k, layer);
        }
        Confirm::Delete { .. } | Confirm::DeleteBlocked { .. } | Confirm::DeleteMemoryFile { .. } | Confirm::Replace { .. } | Confirm::OpenUi { .. } | Confirm::DevRelaunch { .. } | Confirm::DevSyncBlocked | Confirm::TotSwap { .. } | Confirm::HubLocked { .. } | Confirm::ResetOverrides { .. } => {}
    }
}

fn confirm_replace(k: &Kit, slug: &str, paths: &[std::path::PathBuf], names: &[String], layer: &mut Vec<El>) {
    let (slug, paths) = (slug.to_owned(), paths.to_vec());
    let list = names.iter().take(6).map(|n| n.trim_start_matches("files/").to_owned()).collect::<Vec<_>>().join(", ");
    let body = col().w_full().gap(12.0).child(text(format!("Already in the library: {list}. Replace with the new copies?")).font(k.ty.small).color(k.c.text_muted).wrap()).child(
        row().w_full().gap(8.0).justify_end()
            .child(Button::new("Keep existing").variant(ButtonVariant::Ghost).on_press(close_confirm).build(k).press_scale(theme::motion::PRESS_SCALE).key("confirm-cancel"))
            .child(Button::new("Replace").variant(ButtonVariant::Contrast).on_press(move |s: &mut UiState| { s.send(Command::AddLibrary { slug: slug.clone(), paths: paths.clone(), replace: true }); s.confirm = None; }).build(k).press_scale(theme::motion::PRESS_SCALE).key("confirm-replace")),
    );
    Dialog::new("confirm", "Replace existing files?").open(!names.is_empty()).width(460.0).fit().on_close(close_confirm).child(body).build(k, layer);
}

fn confirm_hub_locked(k: &Kit, home: &std::path::Path, holder_pid: Option<u32>, layer: &mut Vec<El>) {
    let who = holder_pid.map(|p| format!(" (pid {p})")).unwrap_or_default();
    let msg = format!("Another Loom instance{who} is already using {}. Two Loom windows cannot safely share one data folder. Switch to the running window or quit this copy.", home.display());
    let body = col().w_full().gap(12.0).child(text(msg).key("confirm-hub-locked-body").font(k.ty.caption()).color(k.c.text_muted).wrap());
    let actions = row().w_full().justify_end().child(Button::new("Quit Loom").variant(ButtonVariant::Contrast).control_size(ControlSize::Regular).on_press(|s: &mut UiState, tx: &mut rune::Tx| { s.window.quit_confirmed = true; tx.quit(); }).build(k).press_scale(theme::motion::PRESS_SCALE).key("confirm-hub-locked-quit"));
    Dialog::new("confirm", "Another Loom is already running").open(true).width(460.0).fit().child(body.child(actions)).build(k, layer);
}

fn confirm_reset_overrides(k: &Kit, slug: &str, fields: &[loom_core::model::Overridable], layer: &mut Vec<El>) {
    let (slug, fields) = (slug.to_owned(), fields.to_vec());
    let names: Vec<&str> = fields.iter().map(|f| settings::override_label(*f)).collect();
    let body = col().w_full().gap(12.0).child(text(format!("{} will use the Loom defaults from Loom Settings, and follow them when they change.", names.join(", "))).key("confirm-reset-overrides-list").font(k.ty.ui).color(k.c.text_base).wrap()).child(text("This project's own values for them are not kept.").font(k.ty.caption()).color(k.c.text_muted).wrap());
    let accept = Button::new("Use Loom defaults").variant(ButtonVariant::Contrast).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| { s.send(Command::UpdateProject { slug: slug.clone(), edit: loom_core::hub::ProjectEdit::Reset(fields.clone()) }); s.confirm = None; }).build(k).press_scale(theme::motion::PRESS_SCALE).key("confirm-reset-overrides");
    Dialog::new("confirm", "Use Loom defaults for this project?").open(true).width(460.0).fit().on_close(close_confirm).child(body.child(confirm_actions(k, accept))).build(k, layer);
}

fn confirm_simple_dialogs(k: &Kit, c: &Confirm, layer: &mut Vec<El>) {
    match c {
        Confirm::DeleteMemoryFile { slug, file } => {
            let (sl, fl) = (slug.clone(), file.clone());
            let body = col().w_full().gap(12.0).child(text(format!("Removes {file} from this project's memory. You can restore it with Undo in Memory.")).font(k.ty.small).color(k.c.text_muted).wrap());
            let accept = Button::new("Delete file").variant(ButtonVariant::Danger).on_press(move |s: &mut UiState| { s.send(Command::Memory { slug: sl.clone(), op: loom_core::hub::MemoryOp::DeleteFile { file: fl.clone() } }); s.memory_file = None; s.dirty.memory = false; s.confirm = None; }).build(k).press_scale(theme::motion::PRESS_SCALE).key("confirm-delete-memory");
            Dialog::new("confirm", format!("Delete {file}?")).open(true).width(420.0).fit().on_close(close_confirm).child(body.child(confirm_actions(k, accept))).build(k, layer);
        }
        Confirm::Replace { slug, paths, names } => confirm_replace(k, slug, paths, names, layer),
        Confirm::HubLocked { home, holder_pid } => confirm_hub_locked(k, home, *holder_pid, layer),
        Confirm::ResetOverrides { slug, fields } => confirm_reset_overrides(k, slug, fields, layer),
        Confirm::EndTerminal { .. } | Confirm::CloseTerminalPane { .. } | Confirm::QuitTerminal { .. } | Confirm::StopPortProcess { .. } => confirm_terminal_dialogs(k, c, layer),
        Confirm::Delete { .. } | Confirm::DeleteBlocked { .. } | Confirm::OpenUi { .. } | Confirm::DevRelaunch { .. } | Confirm::DevSyncBlocked | Confirm::TotSwap { .. } => {}
    }
}

pub fn confirm_dialog(s: &UiState, k: &Kit, layer: &mut Vec<El>) {
    match &s.confirm {
        Some(Confirm::Delete { slug, name, worktrees, remove_worktrees }) => confirm_delete(k, slug, name, *worktrees, *remove_worktrees, layer),
        Some(Confirm::DeleteBlocked { slug, name, failures }) => confirm_delete_blocked(k, slug, name, failures, layer),
        Some(c @ Confirm::OpenUi { .. }) => confirm_openui(s, k, c, layer),
        Some(Confirm::DevRelaunch { busy }) => confirm_dev(s, k, Some(*busy), layer),
        Some(Confirm::DevSyncBlocked) => confirm_dev(s, k, None, layer),
        Some(Confirm::TotSwap { kind }) => confirm_tot_swap(s, k, *kind, layer),
        Some(other @ (Confirm::DeleteMemoryFile { .. } | Confirm::Replace { .. } | Confirm::HubLocked { .. } | Confirm::ResetOverrides { .. } | Confirm::EndTerminal { .. } | Confirm::CloseTerminalPane { .. } | Confirm::QuitTerminal { .. } | Confirm::StopPortProcess { .. })) => confirm_simple_dialogs(k, other, layer),
        None => {}
    }
}
