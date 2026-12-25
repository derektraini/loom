//! Sidebar: the project list, New project, and archived projects. Pinned projects sit on top;
//! both groups follow the chosen sort, and a filter narrows them by name or status.

use crate::state::{ProjectView, RailHoverTarget, UiState};
use crate::theme;
use crate::trunc;
use loom_core::hub::Command;
use loom_core::model::{DisplayState, Project, ProjectSort, ProjectStatus, SidebarMode, ThreadMeta, ThreadState, Wait};
use loom_core::words::plural;
use rune::{Color, Cx, El, Icon, KeyEvent, Span, Tx, col, el, rich, row, text};
use rune_kit::shell::{Sidebar, SidebarRow, SidebarSection};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, Menu, MenuItem};
use std::cmp::Ordering;
use std::time::Duration;

/// From this many projects the filter field shows above the list without being asked for.
pub const FILTER_FROM: usize = 8;
/// The Sort menu's `UiState::open_menu` key.
const SORT_MENU: &str = "sidebar-sort";
/// Initial hover delay before the collapsed-rail Floating hover card opens (140 ms).
const RAIL_HOVER_DELAY_MS: u64 = 140;

fn rail_hover_delay(s: &UiState) -> Duration {
    if s.sidebar_ui.rail_hover.is_some() || s.clock <= s.sidebar_ui.rail_hover_warm_until {
        Duration::ZERO
    } else {
        Duration::from_millis(RAIL_HOVER_DELAY_MS)
    }
}

fn on_rail_hover(s: &mut UiState, target: RailHoverTarget, inside: bool) {
    if crate::layers::has_overlay(s) { s.sidebar_ui.rail_hover = None; return; }
    if inside {
        s.sidebar_ui.rail_hover = Some(target);
    } else if s.sidebar_ui.rail_hover.as_ref() == Some(&target) {
        s.sidebar_ui.rail_hover = None;
        s.sidebar_ui.rail_hover_warm_until = s.clock + theme::motion::HELP_SKIP;
    }
}

struct RailAction { key: &'static str, label: &'static str, shortcut: &'static str, glyph: &'static Icon }

fn attach_help(el: El, s: &UiState, tip: impl Into<String>) -> El {
    if crate::layers::has_non_modal_sidebar_overlay(s) { el } else { el.help(tip.into()) }
}

/// One-Spine utility row in Expanded mode: `8 pt` outer pad + `4 pt` row pad + `32×32 pt` icon box
/// locks the glyph center at `X = 28 pt` (identical to the Collapsed rail's `32×32 pt` button).
fn expanded_action_row(
    k: &Kit,
    key: &'static str,
    label: &'static str,
    shortcut: &'static str,
    glyph: &'static Icon,
    selected: bool,
    on_press: impl Fn(&mut UiState, &mut Tx) + 'static,
) -> El {
    let ink = if selected { k.c.text_base } else { k.c.text_muted };
    let icon_box = row().size(32.0, 32.0).center().child(rune::icon(glyph, 16.0).color(ink)).a11y_hidden();
    let fade = theme::motion::ease_out(0.15);
    let label_el = row()
        .grow(1.0)
        .min_w(0.0)
        .gap(6.0)
        .center_y()
        .transition(rune::Transition::opacity())
        .transition_motion(fade, fade)
        .child(text(label).font(k.ty.ui_compact).color(ink).grow(1.0).a11y_hidden())
        .child(text(shortcut).font(k.ty.text_xsmall).color(k.c.text_faint).a11y_hidden());
    let mut r = k.interactive(
        row()
            .key(key)
            .w_full()
            .h(32.0)
            .pl(4.0)
            .pr(8.0)
            .gap(4.0)
            .center_y()
            .radius(k.radius.md)
            .role("button")
            .label(label)
            .focusable(true)
            .focus_selected(selected)
            .press_scale(theme::motion::PRESS_SCALE)
            .on_press(on_press),
    );
    if selected {
        r = r.fill(theme::selected_fill(k));
    }
    r.child(icon_box).child(label_el)
}

/// One-Spine utility button in Collapsed mode (`32×32 pt`, center `X = 28 pt`) with standardized `.help()` tooltip.
fn collapsed_action_button(s: &UiState, k: &Kit, act: RailAction, selected: bool, on_press: impl Fn(&mut UiState, &mut Tx) + 'static) -> El {
    let hovered = !crate::layers::has_overlay(s) && s.sidebar_ui.rail_hover.as_ref() == Some(&RailHoverTarget::Action(act.key));
    let ink = if selected || hovered { k.c.text_base } else { k.c.text_muted };
    let base = attach_help(
        row().key(act.key).size(32.0, 32.0).center().radius(k.radius.md)
            .border(0.5, if hovered { k.c.border_muted } else { Color::TRANSPARENT }).hover(k.c.layer_02)
            .role("button").label(act.label)
            .focusable(true).focus_selected(selected).press_scale(theme::motion::PRESS_SCALE)
            .on_press(move |s: &mut UiState, tx: &mut Tx| { s.sidebar_ui.rail_hover = None; on_press(s, tx); })
            .child(rune::icon(act.glyph, 16.0).color(ink).a11y_hidden()),
        s,
        format!("{} · {}", act.label, act.shortcut),
    );
    let mut btn = k.interactive(base);
    if hovered { btn = btn.fill(k.c.layer_02); } else if selected { btn = btn.fill(theme::selected_fill(k)); }
    row().w_full().justify_center().child(btn)
}

fn sidebar_header(s: &UiState, k: &Kit, collapsed: bool, top_pad: f32, sort: &mut Option<El>) -> El {
    let open_new = |s: &mut UiState, tx: &mut Tx| { s.new_project.open = true; tx.focus_when_shown("np-name", false); };
    let open_pal = |s: &mut UiState, tx: &mut Tx| s.open_palette(tx);
    if collapsed {
        let new_btn = collapsed_action_button(s, k, RailAction { key: "sidebar-new", label: "New project", shortcut: "⌘N", glyph: &theme::PLUS }, false, open_new);
        let palette_btn = collapsed_action_button(s, k, RailAction { key: "sidebar-palette", label: "Quick jump", shortcut: "⌘K", glyph: &rune_kit::glyphs::SEARCH }, false, open_pal);
        return col().w_full().pt(top_pad).gap(4.0).child(new_btn).child(palette_btn);
    }
    let new_row = attach_help(expanded_action_row(k, "sidebar-new", "New project", "⌘N", &theme::PLUS, false, open_new), s, "New project · ⌘N");
    let palette_row = attach_help(expanded_action_row(k, "sidebar-palette", "Quick jump", "⌘K", &rune_kit::glyphs::SEARCH, false, open_pal), s, "Jump to projects, threads and commands · ⌘K");
    let mut header = col().w_full().gap(2.0).child(new_row).child(palette_row);
    if filter_visible(s) { header = header.child(filter_row(s, k, sort.take())); }
    header
}

fn sidebar_footer(s: &UiState, k: &Kit, collapsed: bool) -> El {
    let selected = s.screen == crate::state::Screen::LoomSettings;
    let open_set = |s: &mut UiState, _: &mut Tx| s.open_loom_settings();
    if collapsed {
        return collapsed_action_button(s, k, RailAction { key: "sidebar-loom-settings", label: "Loom Settings", shortcut: "⌘,", glyph: &theme::GEAR }, selected, open_set);
    }
    let settings_row = attach_help(expanded_action_row(k, "sidebar-loom-settings", "Loom Settings", "⌘,", &theme::GEAR, selected, open_set), s, "Settings for every project on this Mac · ⌘,");
    match super::tour::sidebar_chip(s, k) {
        Some(chip) => col().w_full().gap(2.0).child(chip).child(settings_row),
        None => settings_row,
    }
}

pub fn sidebar(s: &UiState, k: &Kit, vertical_lights: bool, layer: &mut Vec<El>) -> El {
    let collapsed = s.effective_sidebar_mode() == SidebarMode::Collapsed;
    let query = s.project_filter.text.trim().to_owned();
    let shown = rows(s);
    let mut sort = (!collapsed && s.projects.len() >= 2).then(|| sort_menu(s, k, layer));
    let top_pad = if vertical_lights { 28.0 } else { 0.0 };
    let mut sb = Sidebar::new().label("Projects").inset(8.0).row_gap(if collapsed { 4.0 } else { 5.0 }).header(sidebar_header(s, k, collapsed, top_pad, &mut sort));
    let pinned = shown.iter().take_while(|e| e.pinned).count();
    if pinned > 0 {
        if !collapsed {
            sb = sb.child(group_label(k, "sidebar-pinned-label", "sidebar-pinned-count", "Pinned", pinned, sort.take()));
        }
        for e in &shown[..pinned] {
            sb = sb.child(if collapsed { collapsed_project_tile(s, k, e) } else { project_row(s, k, e) });
        }
        if collapsed && pinned < shown.len() {
            sb = sb.child(row().key("sidebar-rail-divider").w_full().py(4.0).justify_center().child(el().size(24.0, 1.0).fill(k.c.border_muted)).a11y_hidden());
        }
    }
    let rest = &shown[pinned..];
    if !rest.is_empty() || pinned == 0 {
        if !collapsed {
            sb = sb.child(group_label(k, "sidebar-projects-label", "sidebar-projects-count", "Projects", rest.len(), sort.take()));
        }
        for e in rest {
            sb = sb.child(if collapsed { collapsed_project_tile(s, k, e) } else { project_row(s, k, e) });
        }
    }
    if !collapsed && shown.is_empty() && !query.is_empty() {
        sb = sb.child(no_match(k, &query));
    }
    project_menu(s, k, layer);
    if !collapsed && !s.archived.is_empty() {
        let rows = s.archived.iter().map(|p| {
            let slug = p.slug.clone();
            SidebarRow::new(p.name.clone()).avatar(crate::icons::avatar(k, p, 16.0)).height(30.0).detail("Unarchive").on_select(move |s: &mut UiState, _| s.send(Command::Unarchive { slug: slug.clone() })).build(k).key(format!("archived:{}", p.slug))
        });
        sb = sb.section(SidebarSection::new("Archived").key("sidebar-archived").count(s.archived.len()).collapsed(!s.sidebar_ui.show_archived).on_toggle(|s: &mut UiState, _| s.sidebar_ui.show_archived = !s.sidebar_ui.show_archived).rows(rows));
    }
    sb.footer(sidebar_footer(s, k, collapsed)).build(k).min_w(0.0).clip_x().on_hover_change(|s: &mut UiState, inside: bool, _: &mut Tx| {
        s.sidebar_ui.hover = inside;
        if !inside && s.sidebar_ui.rail_hover.is_some() {
            s.sidebar_ui.rail_hover = None;
            s.sidebar_ui.rail_hover_warm_until = s.clock + theme::motion::HELP_SKIP;
        }
    })
}

/// Whether the filter field shows: always for a long list, else once asked for or in use.
pub fn filter_visible(s: &UiState) -> bool {
    s.projects.len() >= FILTER_FROM
        || s.sidebar_ui.filter_mode == crate::state::FilterVisibility::Summoned
        || !s.project_filter.text.trim().is_empty()
}

/// One project as the list orders, filters and draws it.
pub struct Entry<'a> {
    pub project: &'a Project,
    pub status: Option<ProjectRowStatus>,
    /// Selection-independent urgency for `ProjectSort::NeedsYou` so selecting or leaving a project
    /// whose Coordinator is busy never reorders the sidebar.
    pub urgency: u8,
    pub mark: Option<Mark>,
    /// When anything last happened in it (`last_active`).
    pub active_at: i64,
    pub pinned: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowScope {
    Active,
    Background,
}

fn entry<'a>(s: &'a UiState, p: &'a Project, now: i64) -> Entry<'a> {
    let v = s.views.get(&p.slug);
    let seen = s.cards_seen.get(&p.slug).copied();
    let autopilot = s.effective(p).autopilot;
    let live = Some((s, p.slug.as_str()));
    let rank_status = project_status_inner(v, seen, now, autopilot, RowScope::Background, live);
    let urgency = rank_status.as_ref().map_or(NO_STATUS, |st| st.urgency);
    let status = if s.current.as_deref() == Some(p.slug.as_str()) {
        project_status_inner(v, seen, now, autopilot, RowScope::Active, live)
    } else {
        rank_status
    };
    let mark = match status.as_ref().map(|st| st.tone) {
        Some(RowTone::Waiting) => Some(Mark::Attention),
        Some(RowTone::Failed) => Some(Mark::Failed),
        _ if v.is_some_and(|v| v.attention) => Some(Mark::Unread),
        _ => None,
    };
    Entry { project: p, status, urgency, mark, active_at: last_active(p, v, s.activity.get(&p.slug).copied()), pinned: s.is_pinned(&p.slug) }
}

/// The rows the list draws, top to bottom: the pinned projects, then the rest, each group in the
/// chosen order, and only those the filter lets through. When collapsed to the 56 pt rail (where
/// the filter field is hidden), the filter is ignored so every project stays reachable.
pub fn rows(s: &UiState) -> Vec<Entry<'_>> {
    let now = s.now();
    let mut list: Vec<Entry> = s.projects.iter().map(|p| entry(s, p, now)).collect();
    list.sort_by(|a, b| compare(s.project_sort, a, b));
    let list = hold(s, list);
    let query = if s.effective_sidebar_mode() == SidebarMode::Collapsed { "" } else { s.project_filter.text.trim() };
    let (mut out, rest): (Vec<Entry>, Vec<Entry>) = list.into_iter().filter(|e| matches(query, e)).partition(|e| e.pinned);
    out.extend(rest);
    out
}

/// The top row the filter lets through: where Return and Down go from the filter field.
fn first_shown(s: &UiState) -> Option<String> {
    rows(s).first().map(|e| e.project.slug.clone())
}

/// Keep the order last drawn while the pointer is over the sidebar and the order is a live one
/// (Recent activity, Needs you first): rows move when the pointer leaves, never under it. A new
/// project joins at the end until then. Choosing a sort, or pinning, still applies at once.
fn hold<'a>(s: &UiState, mut list: Vec<Entry<'a>>) -> Vec<Entry<'a>> {
    let mut last = s.sidebar_order.borrow_mut();
    if s.sidebar_ui.hover && s.project_sort.is_live() && last.0 == s.project_sort && !last.1.is_empty() {
        let drawn = &last.1;
        list.sort_by_key(|e| drawn.iter().position(|x| *x == e.project.slug).unwrap_or(usize::MAX));
    }
    *last = (s.project_sort, list.iter().map(|e| e.project.slug.clone()).collect());
    list
}

/// When anything last happened in a project, from what the UI knows: the hub's figure at launch,
/// then its threads and its conversation as they change.
pub fn last_active(p: &Project, v: Option<&ProjectView>, at_launch: Option<i64>) -> i64 {
    let threads = v.and_then(|v| v.threads.iter().map(|t| t.updated).max()).unwrap_or(0);
    let conv = v.and_then(|v| v.conv.last()).map_or(0, |e| e.ts);
    p.created.max(at_launch.unwrap_or(0)).max(threads).max(conv)
}

/// The urgency of a project with no status line: after every status.
const NO_STATUS: u8 = 10;

/// The list's order under `sort`. Ties fall back to the name, then the slug, so the order is
/// total and never flickers.
pub fn compare(sort: ProjectSort, a: &Entry, b: &Entry) -> Ordering {
    let name = || loom_core::files::fold(a.project.name.trim()).cmp(&loom_core::files::fold(b.project.name.trim())).then_with(|| a.project.slug.cmp(&b.project.slug));
    match sort {
        ProjectSort::Name => name(),
        ProjectSort::Recent => b.active_at.cmp(&a.active_at).then_with(name),
        ProjectSort::NeedsYou => a.urgency.cmp(&b.urgency).then(b.active_at.cmp(&a.active_at)).then_with(name),
        ProjectSort::Created => b.project.created.cmp(&a.project.created).then_with(|| a.project.slug.cmp(&b.project.slug)),
    }
}

/// Whether a project answers the filter: every word of it is in the project's name (in any case,
/// with any accent), or starts a word of its status lead ("waiting", "failed", "ready",
/// "working", "done"), or is "paused" for a paused project.
pub fn matches(query: &str, e: &Entry) -> bool {
    let query = loom_core::files::fold(query);
    let name = loom_core::files::fold(&e.project.name);
    let mut words: Vec<String> = e.status.as_ref().map(|st| loom_core::files::fold(&st.lead).split_whitespace().map(str::to_owned).collect()).unwrap_or_default();
    if e.project.status == ProjectStatus::Paused {
        words.push("paused".into());
    }
    query.split_whitespace().all(|w| name.contains(w) || words.iter().any(|x| x.starts_with(w)))
}

/// A group's label in the list ("Pinned", "Projects") with its count in Tech at the trailing
/// edge, and, for a short list, the Sort button after it. One height with or without the
/// button, so nothing moves when it comes or goes.
fn group_label(k: &Kit, key: &str, count_key: &str, title: &str, count: usize, sort: Option<El>) -> El {
    row()
        .key(key)
        .w_full()
        .h(30.0)
        .pt(6.0)
        .pl(8.0)
        .pr(if sort.is_some() { 0.0 } else { 8.0 })
        .gap(4.0)
        .center_y()
        .child(text(title).font(k.ty.text_xsmall_medium).color(k.c.text_muted).grow(1.0).a11y_hidden())
        .child(text(loom_core::words::number(count)).key(count_key).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_faint).a11y_hidden())
        .children(sort)
}

/// The filter field above the list, with the Sort button beside it. Return opens the top row,
/// Down moves into the list, and Escape empties the field, then leaves it.
fn filter_row(s: &UiState, k: &Kit, sort: Option<El>) -> El {
    let mut field = rune_kit::TextInput::new(&s.project_filter).label("Filter projects").placeholder("Filter projects").leading_icon(&theme::FILTER).width(None);
    // The clear button only once there is something to clear.
    if !s.project_filter.text.is_empty() {
        field = field.clear_button();
    }
    let field = attach_help(
        field.on_edit(|s: &mut UiState| &mut s.project_filter).on_key(filter_key)
            .on_submit(|s: &mut UiState, tx: &mut Tx| { if let Some(slug) = first_shown(s) { tx.instant(); s.select_project(&slug); } })
            .on_focus_change(|s: &mut UiState, focused: bool, _: &mut Tx| { if !focused && s.project_filter.text.trim().is_empty() { s.sidebar_ui.filter_mode = crate::state::FilterVisibility::Auto; } })
            .build(k),
        s,
        "Filter projects by name or status · ⌥⌘F",
    ).key("sidebar-filter");
    row().key("sidebar-filter-row").w_full().pt(6.0).gap(4.0).center_y().child(col().grow(1.0).shrink().min_w(0.0).child(field)).children(sort)
}

fn filter_key(s: &mut UiState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.key == rune::Key::Escape {
        tx.instant();
        if s.project_filter.text.is_empty() {
            s.sidebar_ui.filter_mode = crate::state::FilterVisibility::Auto;
            tx.blur();
        } else {
            // In place: a new TextEdit would also drop the field's focus.
            s.project_filter.clear();
        }
        true
    } else if ev.key == rune::Key::Down {
        match first_shown(s) {
            Some(slug) => {
                tx.instant();
                tx.focus(format!("project:{slug}"), true);
                true
            }
            None => false,
        }
    } else {
        false
    }
}

/// What the list says when the filter lets nothing through, and the way back.
fn no_match(k: &Kit, query: &str) -> El {
    let said = format!("No project name or status matches “{query}”.");
    col()
        .key("sidebar-filter-empty")
        .w_full()
        .px(8.0)
        .pt(4.0)
        .gap(6.0)
        .child(trunc::end_lines(text(said.clone()).font(k.ty.caption()).color(k.c.text_muted).w_full(), said, 3))
        .child(row().child(
            Button::new("Clear filter")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut UiState| s.clear_project_filter())
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key("sidebar-filter-clear"),
        ))
}

/// The Sort button and its menu: the four orders, then Filter projects (Option-Cmd-F).
fn sort_menu(s: &UiState, k: &Kit, layer: &mut Vec<El>) -> El {
    let open = s.open_menu.as_deref() == Some(SORT_MENU);
    let trigger = attach_help(
        theme::icon_button(k, &theme::SORT, "Sort projects").row().expanded(open)
            .on_press(|s: &mut UiState| s.open_menu = if s.open_menu.as_deref() == Some(SORT_MENU) { None } else { Some(SORT_MENU.to_owned()) })
            .build(),
        s,
        format!("Sort projects · {}", s.project_sort.label()),
    ).key("sidebar-sort");
    let mut menu = Menu::new("sidebar-sort-list").label("Sort projects").trigger(trigger).open(open).on_close(|s: &mut UiState| s.open_menu = None).group_label("Sort by");
    for sort in ProjectSort::ALL {
        menu = menu.item(MenuItem::new(sort.label()).key(format!("sidebar-sort:{}", sort.id())).checked(s.project_sort == sort).on_select(move |s: &mut UiState| {
            s.project_sort = sort;
            s.open_menu = None;
        }));
    }
    menu.separator()
        .item(MenuItem::new("Filter projects").key("sidebar-sort:filter").shortcut("⌥⌘F").on_select_tx(|s: &mut UiState, tx: &mut Tx| s.focus_project_filter(tx)))
        .build(k, layer)
}

/// A project row's context menu (a secondary press, the Menu key or Shift+F10 on the row): Pin
/// or Unpin, and its Project Settings.
fn project_menu(s: &UiState, k: &Kit, layer: &mut Vec<El>) {
    let Some((slug, at)) = s.project_menu.clone() else { return };
    let Some(p) = s.projects.iter().find(|p| p.slug == slug) else { return };
    let row_key = format!("project:{slug}");
    let (sl, rk) = (slug.clone(), row_key.clone());
    let pin = MenuItem::new(if s.is_pinned(&slug) { "Unpin project" } else { "Pin project" }).key("project-menu-pin").on_select_tx(move |s: &mut UiState, tx: &mut Tx| {
        s.project_menu = None;
        s.toggle_pin(&sl);
        tx.focus(rk.clone(), false);
    });
    let sl_custom = slug.clone();
    let customize = MenuItem::new("Customize icon & color…").key("project-menu-customize").on_select_tx(move |s: &mut UiState, tx: &mut Tx| {
        tx.instant();
        s.project_menu = None;
        s.open_customize_project(&sl_custom, tx);
    });
    let sl = slug.clone();
    let settings = MenuItem::new("Project Settings…").key("project-menu-settings").on_select_tx(move |s: &mut UiState, tx: &mut Tx| {
        tx.instant();
        s.project_menu = None;
        s.select_project(&sl);
        s.open_project_settings();
    });
    let trigger = rune_kit::context_menu("project-menu", el(), Some(at))
        .label(format!("{} actions", p.name))
        .item(pin)
        .separator()
        .item(customize)
        .item(settings)
        .on_close_tx(move |s: &mut UiState, tx: &mut Tx| {
            s.project_menu = None;
            tx.focus(row_key.clone(), false);
        })
        .build(k, layer);
    layer.push(trigger.absolute(0.0, 0.0).a11y_hidden());
}

/// Minimum height of an Adaptive 2-Line Status-First project row (`py 10` + 2 lines with `3 pt`
/// gap + vertically centered 28 pt icon), eliminating dead vertical void on idle/goal-less rows.
pub const PROJECT_ROW_MIN_HEIGHT: f32 = 54.0;
/// A project row's leading mark: the project's icon as a 28 pt tile, in its own identity colours.
pub const PROJECT_MARK: f32 = 28.0;

/// The dot a project row may carry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// Something in the project waits on you (or stalled).
    Attention,
    /// A thread failed.
    Failed,
    /// Something new since you last looked.
    Unread,
}

/// Visual tone for a sidebar project status lead, mapped strictly through `theme::state_color`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowTone {
    Waiting,
    Failed,
    Ready,
    Working,
    Done,
}

impl RowTone {
    fn color(self, k: &Kit) -> Color {
        match self {
            RowTone::Waiting => theme::state_color(k, DisplayState::WaitingOnYou),
            RowTone::Failed => theme::state_color(k, DisplayState::Failed),
            RowTone::Ready => theme::state_color(k, DisplayState::ReadyForReview),
            RowTone::Working => theme::state_color(k, DisplayState::Working),
            RowTone::Done => theme::state_color(k, DisplayState::Done),
        }
    }
}

/// The live status line for a project: a coloured lead and a quiet detail, ordered by urgency:
/// Waiting on you (threads, then unrouted messages) → Failed → Stalled (amber) → Ready for
/// review → Working → Coordinator busy → Parked on limit (auto) → Queued → open suggestions
/// (quiet) → Done (including Stopped).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectRowStatus {
    pub lead: String,
    pub detail: Option<String>,
    /// Compact quiet suffix (`"+1 failed · +2 ready"`) when secondary urgent buckets exist behind
    /// the winning status lead so Waiting never hides Failed, Stalled, or Ready.
    pub secondary: Option<String>,
    pub tone: RowTone,
    /// Where the lead ranks for "Needs you first": 0 waits on you, then Failed, No progress,
    /// Ready for review, working, Coordinator busy, parked, queued, suggestions, and Done last (9).
    pub urgency: u8,
}

impl ProjectRowStatus {
    /// Lead + primary detail without trailing secondary counts.
    pub fn lead_and_detail(&self) -> String {
        match &self.detail {
            Some(d) if !d.is_empty() => format!("{} · {d}", self.lead),
            _ => self.lead.clone(),
        }
    }

    /// The whole line (`"Waiting on you · ... · +1 failed"` or `"3 working"`).
    pub fn text(&self) -> String {
        let base = self.lead_and_detail();
        match &self.secondary {
            Some(sec) if !sec.is_empty() => format!("{base} · {sec}"),
            _ => base,
        }
    }
}

/// Entries the hub flagged with the project list that the loaded conversation does not hold yet:
/// a project the user has not opened since launch. A loaded entry replaces its flag.
fn unloaded<'a>(v: &'a ProjectView, flagged: &'a [u64]) -> impl Iterator<Item = u64> + 'a {
    flagged.iter().copied().filter(|n| !v.conv.iter().any(|e| e.n == *n))
}

/// Coordinator cards that hold work until the user acts: a message the coordinator could not
/// route. The sidebar, the strip and the Dock badge all count these as waiting on you.
pub fn unrouted_messages(v: &ProjectView) -> usize {
    crate::urgency::unrouted_messages(v)
}

/// Open optional coordinator cards (suggestions, instructions proposal)
/// newer than `seen`, the last entry the user had on screen. Nothing waits on them, so they
/// never turn a row amber.
fn open_suggestions(v: &ProjectView, seen: Option<u64>) -> usize {
    let new = |n: u64| seen.is_none_or(|seen| n > seen);
    v.conv.iter().filter(|e| new(e.n) && e.body.is_open_card()).count() + unloaded(v, &v.flags.open_cards).filter(|n| new(*n)).count()
}

/// Describe what one waiting thread needs from `ThreadMeta.ask` / `reason` alone (never requires
/// the thread's transcript to be loaded, so other projects show the exact same detail).
fn waiting_detail(t: &ThreadMeta) -> String {
    let reason = t.reason();
    let r = reason.trim();
    match &t.state {
        ThreadState::WaitingOnYou(Wait::Limit(_)) => format!("parked on limit in {}", t.title),
        ThreadState::WaitingOnYou(Wait::Permission { ask, .. }) if !ask.trim().is_empty() => format!("{} in {}", ask.trim(), t.title),
        ThreadState::WaitingOnYou(Wait::Permission { tool, .. }) => format!("allow {} in {}", tool.trim(), t.title),
        // Question or decision prompt (or any non-permission/limit state).
        ThreadState::Queued { .. }
        | ThreadState::ReadyForReview { .. }
        | ThreadState::Idle { .. }
        | ThreadState::Stopped { .. }
        | ThreadState::Working
        | ThreadState::Landing
        | ThreadState::WaitingOnYou(Wait::Asked { .. } | Wait::MergeConflict { .. })
        | ThreadState::Failed { .. }
        | ThreadState::Resolved { .. } => {
            if r == "Blocked" {
                format!("blocked in {}", t.title)
            } else if r.is_empty() {
                t.title.clone()
            } else {
                let first = r.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or(r);
                format!("answer \"{first}\" in {}", t.title)
            }
        }
    }
}

fn unrouted_status(n: usize) -> ProjectRowStatus {
    let detail = if n == 1 { "route your message".to_owned() } else { format!("route {} messages", loom_core::words::number(n)) };
    ProjectRowStatus { lead: "Waiting on you".into(), detail: Some(detail), secondary: None, tone: RowTone::Waiting, urgency: 0 }
}

fn stall_age_text(secs: i64) -> String {
    let mins = (secs.max(0) / 60).max(1);
    let h = mins / 60;
    let m = mins % 60;
    match (h, m) {
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m}m"),
    }
}

/// Safeguards on a thread that reported done (`ReadyForReview` or `Idle`, not yet landed) which
/// the agent explicitly marked `Needs you`. Only these turn the sidebar amber: `Open` and `Stale`
/// belong to the agent.
fn needs_you_safeguards(v: &ProjectView, t: &ThreadMeta) -> usize {
    crate::urgency::needs_you_safeguards(v, t)
}

/// Compute the live status line for a project (`None` when the project has no threads and no open
/// coordinator card, so only its goal is shown). `seen` is the newest conversation entry the user
/// has had on screen (`UiState::cards_seen`).
pub fn project_status(view: Option<&ProjectView>, seen: Option<u64>, now: i64) -> Option<ProjectRowStatus> {
    project_status_with_autopilot(view, seen, now, false)
}

fn coordinator_busy_status(v: &ProjectView) -> Option<ProjectRowStatus> {
    if !v.busy {
        return None;
    }
    let detail = if !v.stream.trim().is_empty() {
        "Replying…".to_owned()
    } else if let Some(status) = v.coord_status.as_deref().filter(|s| !s.trim().is_empty()) {
        crate::view::mention::with_titles(&v.threads, status.trim())
    } else {
        "Thinking…".to_owned()
    };
    Some(ProjectRowStatus { lead: "Coordinator".into(), detail: Some(detail), secondary: None, tone: RowTone::Working, urgency: 5 })
}

/// Like [`project_status`], with project Auto-pilot enablement so tripped / paused-for-human
/// threads turn the sidebar amber and active shepherding threads show `"Auto-pilot"` in Indigo.
pub fn project_status_with_autopilot(
    view: Option<&ProjectView>,
    seen: Option<u64>,
    now: i64,
    project_autopilot: bool,
) -> Option<ProjectRowStatus> {
    project_status_for_row(view, seen, now, project_autopilot, RowScope::Background)
}

#[derive(Default)]
struct StatusBuckets<'a> {
    waiting: Vec<&'a ThreadMeta>,
    autopilot_escalated: Vec<&'a ThreadMeta>,
    safeguard_needs_you: Vec<(&'a ThreadMeta, usize)>,
    failed: Vec<&'a ThreadMeta>,
    stalled: Vec<(&'a ThreadMeta, i64)>,
    ready: Vec<&'a ThreadMeta>,
    working: Vec<&'a ThreadMeta>,
    auto_parked: Vec<&'a ThreadMeta>,
    queued: Vec<&'a ThreadMeta>,
    any_shepherding: bool,
}

fn collect_status_buckets<'a>(v: &'a ProjectView, now: i64, project_autopilot: bool, live: Option<(&UiState, &str)>) -> StatusBuckets<'a> {
    let threads = v.threads.as_slice();
    let mut b = StatusBuckets::default();
    let sg_count = |t: &ThreadMeta| match live {
        Some((s, slug)) => crate::urgency::needs_you_safeguards_live(s, slug, t),
        None => needs_you_safeguards(v, t),
    };
    for t in threads {
        if super::model_deck::autopilot_needs_human(project_autopilot, t) {
            b.autopilot_escalated.push(t);
            continue;
        }
        if super::model_deck::autopilot_hub_active(project_autopilot, t) {
            b.working.push(t);
            b.any_shepherding = true;
            continue;
        }
        if super::model_deck::autopilot_shepherding(project_autopilot, t) {
            b.any_shepherding = true;
        }
        match t.display_state() {
            DisplayState::WaitingOnYou | DisplayState::ParkedOnLimit { manual: true } => b.waiting.push(t),
            DisplayState::Failed => b.failed.push(t),
            DisplayState::ReadyForReview => {
                let ny = sg_count(t);
                if ny > 0 {
                    b.safeguard_needs_you.push((t, ny));
                } else if loom_core::readiness::holds(t, threads).iter().all(|h| h.needs_you()) {
                    b.ready.push(t);
                }
            }
            DisplayState::Working | DisplayState::Merging => match v.stalls.get(&t.id).filter(|st| st.needs_you()) {
                Some(st) => b.stalled.push((t, (now - st.since).max(0))),
                None => b.working.push(t),
            },
            DisplayState::ParkedOnLimit { manual: false } => b.auto_parked.push(t),
            DisplayState::Queued => b.queued.push(t),
            DisplayState::Done => {
                let ny = sg_count(t);
                if ny > 0 {
                    b.safeguard_needs_you.push((t, ny));
                }
            }
            DisplayState::Stopped => {}
        }
    }
    b
}

fn live_remote_op_status(v: &ProjectView) -> Option<ProjectRowStatus> {
    if let Some((_, op)) = crate::urgency::pending_remote_ops(v).into_iter().next() {
        return Some(ProjectRowStatus {
            lead: "Waiting on you".into(),
            detail: Some(crate::urgency::remote_op_detail(op)),
            secondary: None,
            tone: RowTone::Waiting,
            urgency: 0,
        });
    }
    let (_, q) = crate::urgency::pending_project_queries(v).into_iter().next()?;
    Some(ProjectRowStatus {
        lead: "Waiting on you".into(),
        detail: Some(format!("message {}", q.to_name)),
        secondary: None,
        tone: RowTone::Waiting,
        urgency: 0,
    })
}

fn secondary_urgent_counts(b: &StatusBuckets<'_>, winner_urgency: u8, exclude_ready: &[&str]) -> Option<String> {
    let mut parts = Vec::new();
    if winner_urgency < 1 && !b.failed.is_empty() {
        parts.push(format!("+{} failed", loom_core::words::number(b.failed.len())));
    }
    if winner_urgency < 2 && !b.stalled.is_empty() {
        parts.push(format!("+{} stalled", loom_core::words::number(b.stalled.len())));
    }
    let extra_ready = b.ready.iter().filter(|t| !exclude_ready.contains(&t.id.as_str())).count();
    if winner_urgency < 3 && extra_ready > 0 {
        parts.push(format!("+{} ready", loom_core::words::number(extra_ready)));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn waiting_tier_status(b: &mut StatusBuckets<'_>, v: &ProjectView, unrouted: usize) -> Option<ProjectRowStatus> {
    let secondary = secondary_urgent_counts(b, 0, &[]);
    if !b.waiting.is_empty() {
        b.waiting.sort_by_key(|a| std::cmp::Reverse(a.updated));
        let detail = if b.waiting.len() == 1 { waiting_detail(b.waiting[0]) } else { plural(b.waiting.len(), "thread") };
        return Some(ProjectRowStatus { lead: "Waiting on you".into(), detail: Some(detail), secondary, tone: RowTone::Waiting, urgency: 0 });
    }
    if !b.autopilot_escalated.is_empty() {
        b.autopilot_escalated.sort_by_key(|a| std::cmp::Reverse(a.updated));
        let detail = if b.autopilot_escalated.len() == 1 {
            format!("Auto-pilot paused in {}", b.autopilot_escalated[0].title)
        } else {
            format!("Auto-pilot paused in {}", plural(b.autopilot_escalated.len(), "thread"))
        };
        return Some(ProjectRowStatus { lead: "Waiting on you".into(), detail: Some(detail), secondary, tone: RowTone::Waiting, urgency: 0 });
    }
    if unrouted > 0 {
        let mut st = unrouted_status(unrouted);
        st.secondary = secondary;
        return Some(st);
    }
    if let Some(mut st) = live_remote_op_status(v) {
        let op_tids: Vec<&str> = crate::urgency::pending_remote_ops(v).into_iter().filter_map(|(_, op)| op.thread.as_deref()).collect();
        st.secondary = secondary_urgent_counts(b, 0, &op_tids);
        return Some(st);
    }
    if !b.safeguard_needs_you.is_empty() {
        b.safeguard_needs_you.sort_by_key(|x| std::cmp::Reverse(x.0.updated));
        let detail = if b.safeguard_needs_you.len() == 1 {
            let (t, n) = b.safeguard_needs_you[0];
            format!("confirm {} in {}", plural(n, "safeguard"), t.title)
        } else {
            plural(b.safeguard_needs_you.len(), "thread")
        };
        return Some(ProjectRowStatus { lead: "Waiting on you".into(), detail: Some(detail), secondary, tone: RowTone::Waiting, urgency: 0 });
    }
    None
}

fn project_status_for_row(view: Option<&ProjectView>, seen: Option<u64>, now: i64, project_autopilot: bool, scope: RowScope) -> Option<ProjectRowStatus> {
    project_status_inner(view, seen, now, project_autopilot, scope, None)
}

fn project_status_inner(view: Option<&ProjectView>, seen: Option<u64>, now: i64, project_autopilot: bool, scope: RowScope, live: Option<(&UiState, &str)>) -> Option<ProjectRowStatus> {
    let v = view?;
    let threads = v.threads.as_slice();
    let unrouted = unrouted_messages(v);
    let suggestions = open_suggestions(v, seen);
    let suggested = || ProjectRowStatus { lead: plural(suggestions, "suggestion"), detail: None, secondary: None, tone: RowTone::Done, urgency: 8 };
    if threads.is_empty() {
        if unrouted > 0 { return Some(unrouted_status(unrouted)); }
        if let Some(st) = live_remote_op_status(v) { return Some(st); }
        if scope == RowScope::Background && let Some(st) = coordinator_busy_status(v) { return Some(st); }
        return (suggestions > 0).then(suggested);
    }
    let mut b = collect_status_buckets(v, now, project_autopilot, live);
    if let Some(st) = waiting_tier_status(&mut b, v, unrouted) {
        return Some(st);
    }
    if !b.failed.is_empty() {
        b.failed.sort_by_key(|a| std::cmp::Reverse(a.updated));
        let detail = if b.failed.len() == 1 { b.failed[0].title.clone() } else { plural(b.failed.len(), "thread") };
        return Some(ProjectRowStatus { lead: "Failed".into(), detail: Some(detail), secondary: secondary_urgent_counts(&b, 1, &[]), tone: RowTone::Failed, urgency: 1 });
    }
    if !b.stalled.is_empty() {
        b.stalled.sort_by_key(|a| std::cmp::Reverse(a.1));
        let detail = if b.stalled.len() == 1 { format!("{} · {}", b.stalled[0].0.title, stall_age_text(b.stalled[0].1)) } else { plural(b.stalled.len(), "thread") };
        return Some(ProjectRowStatus { lead: "No progress".into(), detail: Some(detail), secondary: secondary_urgent_counts(&b, 2, &[]), tone: RowTone::Waiting, urgency: 2 });
    }
    if !b.ready.is_empty() {
        b.ready.sort_by_key(|a| std::cmp::Reverse(a.updated));
        let detail = if b.ready.len() == 1 { b.ready[0].title.clone() } else { plural(b.ready.len(), "thread") };
        return Some(ProjectRowStatus { lead: "Ready for review".into(), detail: Some(detail), secondary: None, tone: RowTone::Ready, urgency: 3 });
    }
    if !b.working.is_empty() {
        return Some(ProjectRowStatus { lead: format!("{} working", b.working.len()), detail: b.any_shepherding.then(|| "Auto-pilot".to_owned()), secondary: None, tone: RowTone::Working, urgency: 4 });
    }
    if scope == RowScope::Background && let Some(st) = coordinator_busy_status(v) {
        return Some(st);
    }
    if !b.auto_parked.is_empty() {
        let soonest = b.auto_parked.iter().filter_map(|t| t.state.park()?.resets_at).min();
        let detail = match soonest {
            Some(at) if at > now => format!("resumes in {}", stall_age_text(at - now)),
            Some(_) => "resuming now".into(),
            None => plural(b.auto_parked.len(), "thread"),
        };
        return Some(ProjectRowStatus { lead: "Parked on limit".into(), detail: Some(detail), secondary: None, tone: RowTone::Done, urgency: 6 });
    }
    if !b.queued.is_empty() {
        return Some(ProjectRowStatus { lead: format!("{} queued", b.queued.len()), detail: None, secondary: None, tone: RowTone::Done, urgency: 7 });
    }
    if suggestions > 0 {
        return Some(suggested());
    }
    Some(ProjectRowStatus { lead: "Done".into(), detail: Some(plural(threads.len(), "thread")), secondary: None, tone: RowTone::Done, urgency: 9 })
}

fn project_status_line(k: &Kit, slug: &str, st: &ProjectRowStatus, full: &str, selected: bool) -> El {
    let base_ink = if selected { k.c.text_muted } else { k.c.text_faint };
    let lead_span = Span::new(0, st.lead.len()).color(st.tone.color(k)).weight(500.0);
    if let Some(sec) = &st.secondary {
        let lead_el = rich(st.lead.clone(), vec![lead_span]).key(format!("project:{slug}:status")).font(k.ty.caption()).color(base_ink);
        let st_el = if st.detail.is_some() {
            trunc::cut_with_help(lead_el, trunc::Mode::End(1), full.to_owned())
        } else {
            trunc::end(lead_el, full.to_owned())
        }
        .shrink()
        .min_w(0.0);
        let sep = text("·").font(k.ty.caption()).color(k.c.text_faint).nowrap().a11y_hidden();
        let sec_el = trunc::end(text(sec.clone()).key(format!("project:{slug}:secondary")).font(k.ty.caption()).color(base_ink), full.to_owned()).shrink().min_w(0.0);
        row().key("line2").w_full().min_w(0.0).gap(4.0).center_y().child(st_el).child(sep).child(sec_el)
    } else {
        let st_el = trunc::end(rich(st.lead_and_detail(), vec![lead_span]).key(format!("project:{slug}:status")).font(k.ty.caption()).color(base_ink), full.to_owned()).grow(1.0).shrink().min_w(0.0);
        row().key("line2").w_full().min_w(0.0).child(st_el)
    }
}

fn project_row_lines(k: &Kit, e: &Entry<'_>, selected: bool) -> (El, String) {
    let (p, status, mark) = (e.project, e.status.as_ref(), e.mark);
    let c = &k.c;
    let paused = p.status == ProjectStatus::Paused;
    let goal_str = p.goal.trim();
    let ink = if selected { c.text_base } else { c.text_muted };
    let font = rune::TextStyle { weight: 500.0, ..k.ty.ui_compact };
    let name = trunc::end(text(p.name.clone()).key("label").font(font).color(ink), p.name.clone()).grow(1.0).shrink().min_w(0.0).a11y_hidden();
    let mut first = row().key("line1").w_full().min_w(0.0).pr(if mark.is_some() { 0.0 } else { PIN_ROOM }).gap(6.0).center_y().child(name);
    if paused {
        first = first.child(text("Paused").key(format!("project:{}:paused", p.slug)).font(k.ty.small).color(c.text_faint).a11y_hidden());
    }
    let mut lines = col().key("lines").grow(1.0).shrink().min_w(0.0).gap(3.0).child(first);
    let status_text = status.map(ProjectRowStatus::text);
    // Adaptive 2-Line Status-First: line 2 shows live status (including secondary urgent counts)
    // when present, else the project goal (or "No threads yet" when both are empty). Static goal
    // stays available in the row tooltip.
    if let (Some(st), Some(full)) = (status, status_text.as_ref()) {
        lines = lines.child(project_status_line(k, &p.slug, st, full, selected));
    } else if !goal_str.is_empty() {
        let g = goal_str.to_owned();
        let el = trunc::end(text(g.clone()).key(format!("project:{}:goal", p.slug)).font(k.ty.caption()).color(c.text_faint), g).grow(1.0).shrink().min_w(0.0);
        lines = lines.child(row().key("line2").w_full().min_w(0.0).child(el));
    } else {
        let empty = "No threads yet".to_owned();
        let el = trunc::end(text(empty.clone()).key(format!("project:{}:goal", p.slug)).font(k.ty.caption()).color(c.text_faint), empty).grow(1.0).shrink().min_w(0.0);
        lines = lines.child(row().key("line2").w_full().min_w(0.0).child(el));
    }
    let a11y_sub = match (goal_str.is_empty(), status_text.as_deref()) {
        (false, Some(st)) => format!("{goal_str}, {st}"),
        (false, None) => goal_str.to_owned(),
        (true, Some(st)) => st.to_owned(),
        (true, None) => "No threads yet".to_owned(),
    };
    (lines, a11y_sub)
}

fn mark_color(k: &Kit, m: Mark) -> Color {
    match m {
        Mark::Attention => theme::state_color(k, DisplayState::WaitingOnYou),
        Mark::Failed => theme::state_color(k, DisplayState::Failed),
        Mark::Unread => k.c.bg_accent,
    }
}

fn project_row_mark(k: &Kit, m: Mark) -> El {
    let dot = el().size(7.0, 7.0).radius(3.5).fill(mark_color(k, m));
    let means = match m { Mark::Attention => "Something here is waiting on you", Mark::Failed => "A thread here failed", Mark::Unread => "New activity since you last looked" };
    row().key("status").size(16.0, 18.0).center().help(means).child(row().key("status-mark").size(16.0, 18.0).center().child(dot).group_opacity(1.0, 0.0).a11y_hidden())
}

fn attach_project_a11y_actions(el: El, slug: &str, pinned: bool) -> El {
    let (sl_m, sl_k, sl_p, sl_c, sl_s) = (slug.to_owned(), slug.to_owned(), slug.to_owned(), slug.to_owned(), slug.to_owned());
    el.a11y_action("show-menu", "Show menu", move |s: &mut UiState, _| { s.sidebar_ui.rail_hover = None; s.project_menu = Some((sl_m.clone(), rune::PointerPress { x: 48.0, y: 96.0 })); })
        .on_key(move |s: &mut UiState, ev: &KeyEvent, _: &mut Tx| { if ev.key == rune::Key::Function(10) && ev.mods.shift { s.sidebar_ui.rail_hover = None; s.project_menu = Some((sl_k.clone(), rune::PointerPress { x: 48.0, y: 96.0 })); true } else { false } })
        .a11y_action("pin", if pinned { "Unpin project" } else { "Pin project" }, move |s: &mut UiState, _| s.toggle_pin(&sl_p))
        .a11y_action("customize", "Customize icon & color…", move |s: &mut UiState, tx| { tx.instant(); s.open_customize_project(&sl_c, tx); })
        .a11y_action("settings", "Project Settings…", move |s: &mut UiState, tx| { tx.instant(); s.select_project(&sl_s); s.open_project_settings(); })
}

fn composite_over(fg: Color, bg: Color) -> Color {
    let a = fg.a.clamp(0.0, 1.0);
    Color {
        r: fg.r * a + bg.r * (1.0 - a),
        g: fg.g * a + bg.g * (1.0 - a),
        b: fg.b * a + bg.b * (1.0 - a),
        a: 1.0,
    }
}

/// 7 pt status/unread dot pinned to the top-right corner of a collapsed 28 pt project icon with a
/// 2 pt cutout ring matching the tile's active backdrop (idle frame, Raised hover, or selected fill).
fn collapsed_status_dot(k: &Kit, m: Mark, ring_fill: Color) -> El {
    let dot = el().size(7.0, 7.0).radius(3.5).fill(mark_color(k, m));
    row()
        .key("collapsed-status-dot")
        .size(11.0, 11.0)
        .radius(5.5)
        .fill(ring_fill)
        .center()
        .pin(None, Some(-3.0), Some(-3.0), None)
        .a11y_hidden()
        .child(dot)
}

fn project_a11y_parts(e: &Entry) -> (String, String) {
    let (p, mark, pinned) = (e.project, e.mark, e.pinned);
    let mut said: Vec<String> = vec![];
    if pinned { said.push("Pinned".to_owned()); }
    if p.status == ProjectStatus::Paused { said.push("Paused".to_owned()); }
    match mark {
        Some(Mark::Attention) => said.push(rune::labels::label(rune::Label::NeedsAttention)),
        Some(Mark::Failed) => said.push("Failed".to_owned()),
        Some(Mark::Unread) => said.push(rune::labels::label(rune::Label::Unread)),
        None => {}
    }
    let goal_str = p.goal.trim();
    let status_text = e.status.as_ref().map(ProjectRowStatus::text);
    let sub = match (goal_str.is_empty(), status_text.as_deref()) {
        (false, Some(st)) => format!("{goal_str}, {st}"),
        (false, None) => goal_str.to_owned(),
        (true, Some(st)) => st.to_owned(),
        (true, None) => "No threads yet".to_owned(),
    };
    (sub, said.join(", "))
}

/// Collapsed 40 × 40 pt square project tile (`8 pt` outer pad + `40 pt` tile = `56 pt` rail;
/// centered `28 × 28 pt` icon locked on `X = 28 pt` spine).
fn collapsed_project_tile(s: &UiState, k: &Kit, e: &Entry) -> El {
    let (p, mark) = (e.project, e.mark);
    let selected = s.current.as_deref() == Some(p.slug.as_str());
    let target = RailHoverTarget::Project(p.slug.clone());
    let hovered = !crate::layers::has_overlay(s) && s.sidebar_ui.rail_hover.as_ref() == Some(&target);
    let (a11y_sub, desc) = project_a11y_parts(e);
    let ring_fill = if hovered { k.c.layer_02 } else if selected { composite_over(theme::selected_fill(k), k.c.bg_deep) } else { k.c.bg_deep };
    let mut icon_wrap = row().key("avatar").size(PROJECT_MARK, PROJECT_MARK).center().child(crate::icons::avatar(k, p, PROJECT_MARK)).a11y_hidden();
    if let Some(m) = mark { icon_wrap = icon_wrap.child(collapsed_status_dot(k, m, ring_fill)); }
    let (slug, hover_slug, menu_slug) = (p.slug.clone(), p.slug.clone(), p.slug.clone());
    let mut tile = k.interactive(attach_project_a11y_actions(
        row().key(format!("project:{}", p.slug)).size(40.0, 40.0).center().radius(10.0)
            .border(0.5, if hovered { k.c.border_muted } else { Color::TRANSPARENT }).hover(k.c.layer_02)
            .role("listitem").label(format!("{}, {a11y_sub}", p.name)).description(desc)
            .focusable(true).focus_selected(selected).press_scale(theme::motion::PRESS_SCALE)
            .hover_delays(rail_hover_delay(s), Duration::ZERO)
            .on_hover_change(move |s: &mut UiState, inside: bool, _: &mut Tx| on_rail_hover(s, RailHoverTarget::Project(hover_slug.clone()), inside))
            .on_secondary_press(move |s: &mut UiState, at: rune::PointerPress, _: &mut rune::Tx| { s.sidebar_ui.rail_hover = None; s.project_menu = Some((menu_slug.clone(), at)); })
            .on_press(move |s: &mut UiState, tx: &mut rune::Tx| { tx.instant(); s.sidebar_ui.rail_hover = None; s.select_project(&slug); })
            .child(icon_wrap),
        &p.slug,
        e.pinned,
    ));
    if hovered { tile = tile.fill(k.c.layer_02); } else if selected { tile = tile.fill(theme::selected_fill(k)); }
    tile
}

/// Floating Search Browser-style hover card anchored to the right of a hovered collapsed-rail
/// tile or utility button, rendered in the top overlay `layer` (completely outside the scroll clip).
pub fn rail_hover_card(s: &UiState, cx: &Cx<UiState>, k: &Kit, layer: &mut Vec<El>) {
    if s.effective_sidebar_mode() != SidebarMode::Collapsed || crate::layers::has_overlay(s) {
        return;
    }
    let Some(target) = s.sidebar_ui.rail_hover.as_ref() else { return };
    let anchor_key = match target {
        RailHoverTarget::Project(slug) => format!("project:{slug}"),
        RailHoverTarget::Action(key) => (*key).to_owned(),
    };
    let rect = cx.layout_with(&anchor_key, |r| r).unwrap_or([8.0, 64.0, 40.0, 40.0]);
    let win_h = cx.layout_with("split", |r| r[3]).unwrap_or(crate::SIZE.1);
    let x = (rect[0] + rect[2] + 8.0).max(crate::rail::SIDEBAR_COLLAPSED + 4.0);
    let y = rect[1].clamp(12.0, (win_h - 110.0).max(12.0));

    let content = match target {
        RailHoverTarget::Project(slug) => {
            let Some(e) = rows(s).into_iter().find(|e| e.project.slug == *slug) else { return };
            hover_card_project(k, &e)
        }
        RailHoverTarget::Action(key) => hover_card_action(k, key),
    };
    let card = k
        .elevate(
            col()
                .key("sidebar-rail-hover-card")
                .min_w(140.0)
                .max_w(260.0)
                .px(12.0)
                .py(9.0)
                .radius(12.0)
                .clip_rounded(12.0)
                .fill(k.c.layer_01)
                .border(0.5, k.c.border_muted)
                .child(content),
            &k.elevation.floating,
        )
        .absolute(x, y)
        .inert()
        .a11y_hidden()
        .origin(0.0, 0.5);
    layer.push(theme::motion::appear(card, theme::motion::POPOVER));
}

fn hover_card_project(k: &Kit, e: &Entry) -> El {
    let p = e.project;
    let mut head = row()
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .center_y()
        .child(trunc::cut_plain(text(p.name.clone()).key("rail-hover-name").font(k.ty.ui_medium).color(k.c.text_base), trunc::Mode::End(1)).grow(1.0).shrink().min_w(0.0));
    if p.status == ProjectStatus::Paused {
        head = head.child(text("Paused").font(k.ty.text_xsmall).color(k.c.text_faint).nowrap());
    }
    let mut body = col().w_full().min_w(0.0).gap(3.0).child(head);
    let goal = p.goal.trim();
    if !goal.is_empty() {
        body = body.child(trunc::cut_plain(
            text(goal.to_owned()).key("rail-hover-goal").font(k.ty.caption()).color(k.c.text_faint).wrap_anywhere().w_full().min_w(0.0),
            trunc::Mode::End(2),
        ));
    }
    if let Some(st) = e.status.as_ref() {
        let color = st.tone.color(k);
        let full = st.text();
        let lead_span = Span::new(0, st.lead.len()).color(color).weight(500.0);
        let dot = el().size(7.0, 7.0).radius(3.5).fill(color);
        body = body.child(
            row()
                .key("rail-hover-status")
                .w_full()
                .min_w(0.0)
                .pt(2.0)
                .gap(6.0)
                .center_y()
                .child(dot)
                .child(trunc::cut_plain(rich(full, vec![lead_span]).key("rail-hover-status-text").font(k.ty.caption()).color(k.c.text_muted), trunc::Mode::End(1)).grow(1.0).shrink().min_w(0.0)),
        );
    }
    body
}

fn hover_card_action(k: &Kit, key: &str) -> El {
    let (label, shortcut) = match key {
        "sidebar-new" => ("New project", "⌘N"),
        "sidebar-palette" => ("Quick jump", "⌘K"),
        "sidebar-loom-settings" => ("Loom Settings", "⌘,"),
        _ => ("Action", ""),
    };
    let keycap = row()
        .px(5.0)
        .py(1.0)
        .radius(4.0)
        .fill(k.c.layer_02)
        .border(0.5, k.c.border_muted)
        .child(text(shortcut).font(k.ty.text_xsmall).color(k.c.text_muted));
    row()
        .gap(10.0)
        .center_y()
        .child(text(label).key("rail-hover-action").font(k.ty.ui_medium).color(k.c.text_base))
        .children((!shortcut.is_empty()).then_some(keycap))
}

/// An Adaptive 2-Line Status-First project row: vertically centered 28 pt icon locked to the
/// One-Spine X = 28 pt axis, project name on line 1, live status on line 2 (falling back to the
/// project goal when idle/empty), and the static goal in the row's tooltip. Under the pointer, a
/// Pin (or Unpin) button takes the mark's place; a secondary press opens the row's menu.
fn project_row(s: &UiState, k: &Kit, e: &Entry) -> El {
    let (p, mark, pinned) = (e.project, e.mark, e.pinned);
    let selected = s.current.as_deref() == Some(p.slug.as_str());
    let (_, desc) = project_a11y_parts(e);
    let goal_str = p.goal.trim();
    let lead = row().key("avatar").size(PROJECT_MARK, PROJECT_MARK).center().child(crate::icons::avatar(k, p, PROJECT_MARK)).a11y_hidden();
    let (lines, a11y_sub) = project_row_lines(k, e, selected);
    // One-Spine Invariant: 8 pt sidebar inset + 6 pt row pl = 14 pt left edge of 28 pt icon -> X = 28 pt center.
    let mut base = row().label(format!("{}, {a11y_sub}", p.name)).description(desc).w_full().min_w(0.0).min_h(PROJECT_ROW_MIN_HEIGHT)
        .pl(6.0).pr(8.0).py(10.0).gap(10.0).center_y().radius(k.radius.lg).clip_rounded(k.radius.lg)
        .motion(k.motion.control).hover_group().hover_motion(rune::Anim::INSTANT, rune::Anim::INSTANT).focusable(true).focus_selected(selected);
    if !goal_str.is_empty() { base = attach_help(base, s, goal_str); }
    let mut r = k.interactive(base);
    if selected { r = r.fill(theme::selected_fill(k)); }
    r = r.child(lead).child(lines);
    if let Some(m) = mark { r = r.child(project_row_mark(k, m)); }
    let (slug, sl, menu_slug, verb) = (p.slug.clone(), p.slug.clone(), p.slug.clone(), if pinned { "Unpin" } else { "Pin" });
    let pin = attach_help(theme::icon_button(k, if pinned { &theme::PIN_FILLED } else { &theme::PIN }, format!("{verb} {}", p.name)).row().on_press(move |s: &mut UiState| s.toggle_pin(&sl)).build(), s, if pinned { "Unpin from the top of the sidebar" } else { "Pin to the top of the sidebar" })
        .key(format!("project:{}:pin", p.slug)).focusable(false).group_opacity(0.0, 1.0).pin(None, Some(11.0), Some(4.0), None);
    attach_project_a11y_actions(
        r.child(pin)
            .on_secondary_press(move |s: &mut UiState, at: rune::PointerPress, _: &mut rune::Tx| s.project_menu = Some((menu_slug.clone(), at)))
            .on_press(move |s: &mut UiState, tx: &mut rune::Tx| { tx.instant(); s.select_project(&slug) })
            .role("listitem").key(format!("project:{}", p.slug)),
        &p.slug,
        pinned,
    )
}

/// Room the first line leaves at its end for the Pin button when the row has no mark (the mark's
/// slot and gap leave the same room when it has one).
const PIN_ROOM: f32 = 26.0;

#[cfg(test)]
mod tests {
    use super::*;
    use loom_core::model::{CardStatus, ConvBody, LimitPark, StateKind, SuggestionCard, ThreadState, Wait};
    use rune::TextEdit;

    fn tm(id: &str, title: &str, state: StateKind, reason: &str, updated: i64) -> ThreadMeta {
        let mut t: ThreadMeta = serde_json::from_value(serde_json::json!({
            "id": id, "title": title, "state": "working", "provider": "pi", "native_session_id": "s",
            "model": "opus", "effort": "medium", "kind": "code", "cwd": "/w", "origin": "coordinator",
            "created": 0, "updated": updated
        }))
        .unwrap();
        t.state = ThreadState::from_old(state, reason);
        t
    }

    fn proj(slug: &str, name: &str, created: i64) -> Project {
        serde_json::from_value(serde_json::json!({"id": slug, "slug": slug, "name": name, "created": created})).unwrap()
    }

    #[test]
    fn a_project_not_opened_since_launch_ranks_by_the_flags_the_hub_sent() {
        use loom_core::model::ConvFlags;
        let route = ConvBody::RouteChoice { text: String::new(), attachments: Vec::new(), route: None };
        // Only the hub's flags: its conversation is not loaded.
        let mut v = ProjectView { flags: ConvFlags { unrouted: vec![4], open_cards: vec![2, 7] }, ..ProjectView::default() };
        let st = project_status(Some(&v), None, 10_000).unwrap();
        assert_eq!((st.text().as_str(), st.urgency), ("Waiting on you \u{b7} route your message", 0));
        assert_eq!(unrouted_messages(&v), 1);
        // The conversation of an entry replaces its flag: routed live, it no longer waits.
        v.conv = vec![loom_core::model::ConvEntry { n: 4, ts: 0, body: ConvBody::RouteChoice { text: String::new(), attachments: Vec::new(), route: Some(loom_core::model::Route::AnswerHere) } }];
        assert_eq!(unrouted_messages(&v), 0);
        assert_eq!(project_status(Some(&v), None, 10_000).unwrap().text(), "2 suggestions");
        // Cards the user has had on screen stop counting, flagged or loaded.
        assert_eq!(project_status(Some(&v), Some(2), 10_000).unwrap().text(), "1 suggestion");
        v.conv.push(loom_core::model::ConvEntry { n: 9, ts: 0, body: route });
        assert_eq!(unrouted_messages(&v), 1, "a new entry counts beside the flags");
        assert_eq!(project_status(Some(&v), Some(7), 10_000).unwrap().text(), "Waiting on you \u{b7} route your message");
    }

    fn state(projects: &[(&str, &str, i64)]) -> UiState {
        let mut s = UiState::blank();
        s.harness.fixture = true;
        s.projects = projects.iter().map(|(slug, name, created)| proj(slug, name, *created)).collect();
        s
    }

    fn order(s: &UiState) -> Vec<String> {
        rows(s).iter().map(|e| e.project.slug.clone()).collect()
    }

    #[test]
    fn the_list_sorts_keeps_pins_on_top_and_filters_by_name_or_status() {
        let mut s = state(&[("zeta", "zeta", 30), ("alpha", "\u{c4}lpha", 10), ("beta", "beta", 20), ("gamma", "Gamma", 40)]);
        // By name by default, in any case and with any accent.
        assert_eq!(s.project_sort, ProjectSort::Name);
        assert_eq!(order(&s), ["alpha", "beta", "gamma", "zeta"]);
        // Date created: the newest first, the order before sorting existed.
        s.project_sort = ProjectSort::Created;
        assert_eq!(order(&s), ["gamma", "zeta", "beta", "alpha"]);
        // Recent activity: the hub's figure at launch, then threads and entries as they change.
        s.project_sort = ProjectSort::Recent;
        s.activity.insert("alpha".into(), 500);
        s.views.entry("beta".into()).or_default().threads = vec![tm("t-0001", "A", StateKind::Working, "", 900)];
        assert_eq!(order(&s), ["beta", "alpha", "gamma", "zeta"]);
        // Needs you first: waiting, failed, ... working, then no status; ties by recent activity.
        s.project_sort = ProjectSort::NeedsYou;
        s.views.entry("zeta".into()).or_default().threads = vec![tm("t-0001", "B", StateKind::Failed, "", 5)];
        s.views.entry("gamma".into()).or_default().threads = vec![tm("t-0001", "C", StateKind::WaitingOnYou, "Which one?", 5)];
        assert_eq!(order(&s), ["gamma", "zeta", "beta", "alpha"]);
        // Pinned projects stay on top, in the same order; the same control unpins.
        s.toggle_pin("alpha");
        s.toggle_pin("beta");
        assert_eq!(order(&s), ["beta", "alpha", "gamma", "zeta"]);
        s.toggle_pin("beta");
        assert_eq!(s.pinned, ["alpha"]);
        // The filter narrows both groups: words of the name in any case or accent, the start of a
        // status word, and "paused". Every word must match.
        s.project_filter = TextEdit::new("ALP");
        assert_eq!(order(&s), ["alpha"]);
        s.project_filter = TextEdit::new("wait");
        assert_eq!(order(&s), ["gamma"]);
        s.project_filter = TextEdit::new("fail z");
        assert_eq!(order(&s), ["zeta"]);
        s.project_filter = TextEdit::new("in");
        assert!(order(&s).is_empty(), "\"in\" starts no status word and is in no name: {:?}", order(&s));
        s.projects[2].status = ProjectStatus::Paused;
        s.project_filter = TextEdit::new("pause");
        assert_eq!(order(&s), ["beta"]);
    }

    #[test]
    fn a_live_order_holds_still_while_the_pointer_is_over_the_sidebar() {
        let mut s = state(&[("a", "a", 1), ("b", "b", 2)]);
        s.project_sort = ProjectSort::Recent;
        s.activity = [("a".to_owned(), 10), ("b".to_owned(), 5)].into_iter().collect();
        assert_eq!(order(&s), ["a", "b"]);
        s.sidebar_ui.hover = true;
        s.activity.insert("b".into(), 20);
        assert_eq!(order(&s), ["a", "b"], "nothing moves under the pointer");
        // A new project joins at the end until the pointer leaves.
        s.projects.push(proj("c", "c", 30));
        assert_eq!(order(&s), ["a", "b", "c"]);
        s.sidebar_ui.hover = false;
        assert_eq!(order(&s), ["c", "b", "a"]);
        // A sort the user picks, and a pin, apply at once even under the pointer.
        s.sidebar_ui.hover = true;
        s.project_sort = ProjectSort::Name;
        assert_eq!(order(&s), ["a", "b", "c"]);
        s.project_sort = ProjectSort::Recent;
        assert_eq!(order(&s), ["c", "b", "a"]);
        s.toggle_pin("a");
        assert_eq!(order(&s), ["a", "c", "b"]);
    }

    #[test]
    fn pins_and_the_sort_ride_in_the_saved_prefs() {
        use loom_core::hub::UiEvent;
        let mut s = UiState::blank();
        s.toggle_pin("p");
        s.project_sort = ProjectSort::NeedsYou;
        let prefs = s.prefs();
        assert_eq!((prefs.pinned.as_slice(), prefs.project_sort), (["p".to_owned()].as_slice(), ProjectSort::NeedsYou));
        let mut t = UiState::blank();
        t.apply(UiEvent::UiPrefs(prefs));
        assert_eq!((t.pinned.as_slice(), t.project_sort), (["p".to_owned()].as_slice(), ProjectSort::NeedsYou));
        // A deleted project leaves no pin behind.
        t.apply(UiEvent::ProjectGone { slug: "p".into() });
        assert!(t.pinned.is_empty() && t.prefs().pinned.is_empty());
    }

    fn assert_card_and_waiting_tiers() {
        let card = |n: u64, body: ConvBody| loom_core::model::ConvEntry { n, ts: 0, body };
        let sug = |status| ConvBody::Suggestions(SuggestionCard { text: String::new(), thread: None, items: Vec::new(), status });
        let proposal = ConvBody::Proposal { text: String::new(), status: CardStatus::Open };
        let route = ConvBody::RouteChoice { text: String::new(), attachments: Vec::new(), route: None };
        let mut vc = ProjectView { conv: vec![card(1, proposal), card(2, sug(CardStatus::Open)), card(3, sug(CardStatus::Started))], ..ProjectView::default() };
        let sc = project_status(Some(&vc), None, 10_000).unwrap();
        assert_eq!((sc.text().as_str(), sc.tone), ("2 suggestions", RowTone::Done));
        vc.threads = vec![tm("t-0001", "A", StateKind::Idle, "", 10)];
        assert_eq!(project_status(Some(&vc), None, 10_000).unwrap().text(), "2 suggestions");
        assert_eq!(project_status(Some(&vc), Some(1), 10_000).unwrap().text(), "1 suggestion");
        assert_eq!(project_status(Some(&vc), Some(3), 10_000).unwrap().text(), "Done · 1 thread");
        vc.threads.push(tm("t-0002", "B", StateKind::Queued, "", 20));
        assert_eq!(project_status(Some(&vc), None, 10_000).unwrap().text(), "1 queued");

        let mut vu = ProjectView { conv: vec![card(1, route), card(2, sug(CardStatus::Open))], ..ProjectView::default() };
        let su = project_status(Some(&vu), None, 10_000).unwrap();
        assert_eq!((su.text().as_str(), su.tone), ("Waiting on you · route your message", RowTone::Waiting));
        vu.threads = vec![tm("t-0001", "A", StateKind::ReadyForReview, "", 10)];
        assert_eq!(project_status(Some(&vu), None, 10_000).unwrap().text(), "Waiting on you · route your message · +1 ready");

        let vb = ProjectView { threads: vec![tm("t-0001", "Save template", StateKind::WaitingOnYou, "Blocked", 10)], ..ProjectView::default() };
        assert_eq!(project_status(Some(&vb), None, 10_000).unwrap().text(), "Waiting on you · blocked in Save template");

        let mut v = ProjectView::default();
        let mut t1 = tm("t-0001", "Fix flaky test", StateKind::WaitingOnYou, "Needs permission: Bash", 10);
        if let ThreadState::WaitingOnYou(Wait::Permission { ask, .. }) = &mut t1.state {
            *ask = "allow Bash to run make test".into();
        }
        v.threads = vec![t1, tm("t-0002", "Build UI", StateKind::Working, "", 20)];
        let s = project_status(Some(&v), None, 10_000).unwrap();
        assert_eq!((s.text().as_str(), s.tone), ("Waiting on you · allow Bash to run make test in Fix flaky test", RowTone::Waiting));

        let vq = ProjectView { threads: vec![tm("t-0001", "Audit copy", StateKind::WaitingOnYou, "Which locale list?", 10)], ..ProjectView::default() };
        assert_eq!(project_status(Some(&vq), None, 10_000).unwrap().text(), "Waiting on you · answer \"Which locale list?\" in Audit copy");
    }

    #[test]
    fn project_status_ranks_urgency_and_formats_every_tier() {
        assert_eq!(project_status(None, None, 10_000), None);
        assert_card_and_waiting_tiers();

        let mut vs = ProjectView {
            threads: vec![tm("t-0001", "Audit copy", StateKind::Working, "", 10), tm("t-0002", "Fix UI", StateKind::ReadyForReview, "", 20)],
            ..ProjectView::default()
        };
        vs.stalls.insert("t-0001".into(), loom_core::stall::Stall { tid: "t-0001".into(), kind: loom_core::stall::StallKind::NoProgress, since: 10_000 - 25 * 60 });
        let s = project_status(Some(&vs), None, 10_000).unwrap();
        assert_eq!((s.text().as_str(), s.tone), ("No progress · Audit copy · 25m · +1 ready", RowTone::Waiting));

        let vr = ProjectView {
            threads: vec![tm("t-0001", "Tokenize", StateKind::Working, "", 10), tm("t-0002", "Update schema", StateKind::ReadyForReview, "", 20)],
            ..ProjectView::default()
        };
        let s = project_status(Some(&vr), None, 10_000).unwrap();
        assert_eq!((s.text().as_str(), s.tone), ("Ready for review · Update schema", RowTone::Ready));

        let vw = ProjectView {
            threads: vec![tm("t-0001", "A", StateKind::Working, "", 10), tm("t-0002", "B", StateKind::Working, "", 20), tm("t-0003", "C", StateKind::Queued, "", 30)],
            ..ProjectView::default()
        };
        let s = project_status(Some(&vw), None, 10_000).unwrap();
        assert_eq!((s.text().as_str(), s.tone), ("2 working", RowTone::Working));

        let mut vp = ProjectView::default();
        let mut pt = tm("t-0001", "A", StateKind::WaitingOnYou, "", 10);
        pt.state = ThreadState::WaitingOnYou(Wait::Limit(LimitPark { since: 9_900, resets_at: Some(10_000 + 12 * 60), auto: true }));
        vp.threads = vec![pt];
        let s = project_status(Some(&vp), None, 10_000).unwrap();
        assert_eq!((s.text().as_str(), s.tone), ("Parked on limit · resumes in 12m", RowTone::Done));

        let vd = ProjectView {
            threads: vec![tm("t-0001", "A", StateKind::Resolved, "", 10), tm("t-0002", "B", StateKind::Stopped, "", 20)],
            ..ProjectView::default()
        };
        let s = project_status(Some(&vd), None, 10_000).unwrap();
        assert_eq!((s.text().as_str(), s.tone), ("Done · 2 threads", RowTone::Done));
    }

    #[test]
    fn sidebar_amber_fires_only_for_needs_you_safeguards_on_done_threads() {
        use loom_core::checks::{Check, Evidence, Origin, Seen, Status};
        let guard = |id: u64, status: Status, head: Option<&str>| Check {
            status,
            evidence: head.map(|h| Evidence { text: "evidence text here".into(), turn: 1, head: Some(h.into()), seen: Seen::NotACommand, ..Evidence::default() }),
            ..Check::new(id, "Verify on device", Origin::Agent, 0)
        };

        // Open and Stale safeguards belong to the agent, never amber.
        let mut v = ProjectView::default();
        let mut t1 = tm("t-0001", "Checkout rounding", StateKind::ReadyForReview, "", 10);
        t1.git.head = Some("newhead".into());
        v.threads = vec![t1];
        v.checks.insert("t-0001".into(), vec![guard(1, Status::Open, None), guard(2, Status::Verified, Some("oldhead"))]);
        let st = project_status(Some(&v), None, 10_000).unwrap();
        assert_eq!((st.text().as_str(), st.tone), ("Ready for review · Checkout rounding", RowTone::Ready));

        // Needs you on a ReadyForReview thread turns the sidebar amber.
        v.checks.get_mut("t-0001").unwrap().push(guard(3, Status::NeedsYou, Some("newhead")));
        let st = project_status(Some(&v), None, 10_000).unwrap();
        assert_eq!((st.text().as_str(), st.tone, st.urgency), ("Waiting on you · confirm 1 safeguard in Checkout rounding", RowTone::Waiting, 0));

        // Needs you on an Idle thread (reported done without code changes) also turns amber.
        let mut vi = ProjectView { threads: vec![tm("t-0002", "Device audit", StateKind::Idle, "", 20)], ..ProjectView::default() };
        vi.checks.insert("t-0002".into(), vec![guard(1, Status::NeedsYou, None), guard(2, Status::NeedsYou, None)]);
        let st = project_status(Some(&vi), None, 10_000).unwrap();
        assert_eq!((st.text().as_str(), st.tone), ("Waiting on you · confirm 2 safeguards in Device audit", RowTone::Waiting));

        // While still Working, or once Resolved, Needs you does not turn amber.
        vi.threads[0].state = ThreadState::Working;
        assert_eq!(project_status(Some(&vi), None, 10_000).unwrap().tone, RowTone::Working);
        vi.threads[0].state = ThreadState::from(StateKind::Resolved);
        assert_eq!(project_status(Some(&vi), None, 10_000).unwrap().tone, RowTone::Done);
    }

    fn assert_coord_busy_urgency_tiers() {
        let mut v = ProjectView { busy: true, ..ProjectView::default() };
        let st = project_status(Some(&v), None, 10_000).unwrap();
        assert_eq!((st.text().as_str(), st.tone, st.urgency), ("Coordinator · Thinking…", RowTone::Working, 5));

        v.threads = vec![tm("t-0001", "Checkout rounding", StateKind::Resolved, "", 10)];
        v.coord_status = Some("Checking @t-0001 and PR #240…".into());
        let st = project_status(Some(&v), None, 10_000).unwrap();
        assert_eq!((st.text().as_str(), st.tone, st.urgency), ("Coordinator · Checking Checkout rounding and PR #240…", RowTone::Working, 5));

        v.stream = "Here is the plan".into();
        let st = project_status(Some(&v), None, 10_000).unwrap();
        assert_eq!((st.text().as_str(), st.tone, st.urgency), ("Coordinator · Replying…", RowTone::Working, 5));

        let mut parked = tm("t-0002", "Parked", StateKind::WaitingOnYou, "", 20);
        parked.state = ThreadState::WaitingOnYou(Wait::Limit(LimitPark { since: 9_900, resets_at: Some(10_600), auto: true }));
        let v_lower = ProjectView {
            busy: true,
            threads: vec![parked, tm("t-0003", "Queued", StateKind::Queued, "", 30), tm("t-0004", "Done", StateKind::Resolved, "", 40)],
            ..ProjectView::default()
        };
        let st_lower = project_status(Some(&v_lower), None, 10_000).unwrap();
        assert_eq!((st_lower.lead.as_str(), st_lower.urgency), ("Coordinator", 5));

        let v_working = ProjectView { busy: true, threads: vec![tm("t-0001", "Build", StateKind::Working, "", 10)], ..ProjectView::default() };
        assert_eq!((project_status(Some(&v_working), None, 10_000).unwrap().text().as_str(), project_status(Some(&v_working), None, 10_000).unwrap().urgency), ("1 working", 4));
        let v_ready = ProjectView { busy: true, threads: vec![tm("t-0001", "Build", StateKind::ReadyForReview, "", 10)], ..ProjectView::default() };
        assert_eq!((project_status(Some(&v_ready), None, 10_000).unwrap().text().as_str(), project_status(Some(&v_ready), None, 10_000).unwrap().urgency), ("Ready for review · Build", 3));
        let mut v_stalled = ProjectView { busy: true, threads: vec![tm("t-0001", "Build", StateKind::Working, "", 10)], ..ProjectView::default() };
        v_stalled.stalls.insert("t-0001".into(), loom_core::stall::Stall { tid: "t-0001".into(), kind: loom_core::stall::StallKind::NoProgress, since: 10_000 - 15 * 60 });
        let st_stalled = project_status(Some(&v_stalled), None, 10_000).unwrap();
        assert_eq!((st_stalled.text().as_str(), st_stalled.urgency), ("No progress · Build · 15m", 2));
        let v_failed = ProjectView { busy: true, threads: vec![tm("t-0001", "Build", StateKind::Failed, "", 10)], ..ProjectView::default() };
        let st_failed = project_status(Some(&v_failed), None, 10_000).unwrap();
        assert_eq!((st_failed.text().as_str(), st_failed.urgency), ("Failed · Build", 1));
        let v_waiting = ProjectView { busy: true, threads: vec![tm("t-0001", "Build", StateKind::WaitingOnYou, "Which one?", 10)], ..ProjectView::default() };
        let st_waiting = project_status(Some(&v_waiting), None, 10_000).unwrap();
        assert_eq!((st_waiting.lead.as_str(), st_waiting.urgency), ("Waiting on you", 0));
    }

    fn assert_coord_busy_rendered(s: UiState) {
        let mut rt = rune::App::new(crate::spec()).init(move || s).headless_runtime(crate::SIZE, rune::Env::new(true, 2.0));
        rt.frame(0.0);
        rt.settle_all();
        rt.frame(1.0 / 60.0);

        let find = |rt: &rune::Runtime<UiState>, key: &str| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key));
        let row_busy = find(&rt, "project:p-coord").expect("p-coord sidebar row rendered");
        assert!(row_busy.rect[3] >= PROJECT_ROW_MIN_HEIGHT - 0.5 && row_busy.rect[3] < 68.0, "adaptive 2-line row height must be >= 54 pt and eliminate 68 pt void, got {}", row_busy.rect[3]);
        assert_eq!(row_busy.help.as_deref(), Some("A deliberately long project goal that would otherwise wrap onto two lines when the sidebar row has no status"), "static goal lives in row tooltip");
        let avatar = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("avatar") && e.path.starts_with(&row_busy.path)).expect("28 pt avatar rendered");
        let spine_x = avatar.rect[0] + avatar.rect[2] * 0.5;
        assert!((spine_x - 28.0).abs() < 0.5, "One-Spine invariant: icon center X must be 28 pt, got {spine_x}");
        assert!(find(&rt, "project:p-coord:goal").is_none(), "live status takes line 2 while busy");
        let status_busy = find(&rt, "project:p-coord:status").expect("p-coord status rendered on line2");
        assert!(status_busy.text_cut, "long Coordinator status on line2 must truncate via trunc::end");
        assert_eq!(status_busy.help.as_deref(), Some("Coordinator · Checking a very long status line that must truncate cleanly at the end of line3…"));
        let inside_p_coord = |rt: &rune::Runtime<UiState>, key: &str| {
            let prefix = &find(rt, "project:p-coord").unwrap().path;
            rt.elements().into_iter().any(|e| e.key.as_deref() == Some(key) && e.path.starts_with(prefix))
        };
        assert!(!inside_p_coord(&rt, "dot-scope"), "sidebar row must never mount an animated dot-scope");
        assert!(!inside_p_coord(&rt, "status-mark"), "Coordinator busy must not add a busy mark dot");
        assert!(!crate::scope::animating(&rt.state), "background Coordinator busy status on sidebar must not animate");

        rt.update(|s, _| {
            let v = s.views.get_mut("p-coord").unwrap();
            v.busy = false;
            v.coord_status = None;
        });
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
        let row_idle = find(&rt, "project:p-coord").expect("p-coord sidebar row rendered when idle");
        let _goal_idle = find(&rt, "project:p-coord:goal").expect("p-coord goal falls back onto line2 when idle");
        assert!((row_idle.rect[3] - row_busy.rect[3]).abs() < 0.5, "2-line row height stays stable between busy ({}) and idle ({})", row_busy.rect[3], row_idle.rect[3]);
        assert!(find(&rt, "project:p-coord:status").is_none());
    }

    #[test]
    fn coordinator_busy_status_urgency_order_and_adaptive_two_line_row_height() {
        assert_eq!(PROJECT_ROW_MIN_HEIGHT, 54.0);
        assert_coord_busy_urgency_tiers();

        let mut s = state(&[
            ("p-done", "Done", 1), ("p-queued", "Queued", 2), ("p-coord", "Coord", 3),
            ("p-work", "Work", 4), ("p-ready", "Ready", 5), ("p-fail", "Fail", 6), ("p-wait", "Wait", 7),
        ]);
        s.current = Some("p-done".into());
        s.project_sort = ProjectSort::NeedsYou;
        s.views.insert("p-done".into(), ProjectView { threads: vec![tm("t-1", "D", StateKind::Resolved, "", 10)], ..ProjectView::default() });
        s.views.insert("p-queued".into(), ProjectView { threads: vec![tm("t-1", "Q", StateKind::Queued, "", 10)], ..ProjectView::default() });
        s.views.insert("p-coord".into(), ProjectView { busy: true, coord_status: Some("Checking a very long status line that must truncate cleanly at the end of line3…".into()), ..ProjectView::default() });
        s.views.insert("p-work".into(), ProjectView { threads: vec![tm("t-1", "W", StateKind::Working, "", 10)], ..ProjectView::default() });
        s.views.insert("p-ready".into(), ProjectView { threads: vec![tm("t-1", "R", StateKind::ReadyForReview, "", 10)], ..ProjectView::default() });
        s.views.insert("p-fail".into(), ProjectView { threads: vec![tm("t-1", "F", StateKind::Failed, "", 10)], ..ProjectView::default() });
        s.views.insert("p-wait".into(), ProjectView { threads: vec![tm("t-1", "A", StateKind::WaitingOnYou, "Approve?", 10)], ..ProjectView::default() });
        assert_eq!(order(&s), ["p-wait", "p-fail", "p-ready", "p-work", "p-coord", "p-queued", "p-done"]);

        let expected_order = order(&s);
        s.current = Some("p-coord".into());
        assert_eq!(order(&s), expected_order, "selecting busy Coordinator project must not jump its row");
        let active_row = rows(&s).into_iter().find(|e| e.project.slug == "p-coord").unwrap();
        assert_eq!(active_row.status, None, "active project sidebar row must not duplicate composer-header Coordinator status");
        assert_eq!(active_row.urgency, 5, "selection-independent urgency stays 5 while selected");

        s.current = Some("p-done".into());
        assert_eq!(order(&s), expected_order, "leaving busy Coordinator project must not reorder sidebar");
        s.views.get_mut("p-coord").unwrap().threads = vec![tm("t-done", "Finished", StateKind::Resolved, "", 5)];
        let order_with_done = order(&s);
        assert_eq!(order_with_done, expected_order);
        s.current = Some("p-coord".into());
        assert_eq!(order(&s), order_with_done, "selecting busy project with Done thread must not jump to Done tier");
        s.current = Some("p-done".into());
        s.views.get_mut("p-coord").unwrap().threads.clear();

        s.projects.iter_mut().find(|p| p.slug == "p-coord").unwrap().goal =
            "A deliberately long project goal that would otherwise wrap onto two lines when the sidebar row has no status".into();
        s.views.get_mut("p-coord").unwrap().conv.push(loom_core::model::ConvEntry {
            n: 1,
            ts: 10,
            body: ConvBody::User { text: "Check the PR".into(), attachments: Vec::new() },
        });
        assert_coord_busy_rendered(s);
    }

    #[test]
    fn sidebar_secondary_urgent_counts_keep_failed_stalled_and_ready_visible_behind_waiting() {
        let mut v = ProjectView {
            threads: vec![
                tm("t-1", "Approve Bash command for long checkout migration", StateKind::WaitingOnYou, "Needs permission: Bash", 30),
                tm("t-2", "Broken nightly build", StateKind::Failed, "exit 1", 20),
                tm("t-3", "Ready feature A", StateKind::ReadyForReview, "", 10),
                tm("t-4", "Ready feature B", StateKind::ReadyForReview, "", 5),
            ],
            ..ProjectView::default()
        };
        let st = project_status(Some(&v), None, 10_000).unwrap();
        assert_eq!(st.lead, "Waiting on you");
        assert_eq!(st.secondary.as_deref(), Some("+1 failed · +2 ready"));
        assert!(st.text().ends_with("· +1 failed · +2 ready"), "{}", st.text());

        // When Waiting clears, Failed leads and Ready stays visible as secondary.
        v.threads.remove(0);
        let st2 = project_status(Some(&v), None, 10_000).unwrap();
        assert_eq!(st2.lead, "Failed");
        assert_eq!(st2.secondary.as_deref(), Some("+2 ready"));
    }
}
