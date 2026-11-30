//! The window: sidebar · conversation · Overview pane, plus full-window Settings and Review pages.

pub mod context;
pub mod conversation;
pub mod fanout;
pub mod import;
pub mod new_project;
pub mod overview;
pub mod prompts;
pub mod review;
pub mod scheduled;
pub mod settings;
pub mod sidebar;
pub mod strip;
pub mod thread;
pub mod todos;

use crate::state::{Confirm, Screen, UiState};
use crate::theme;
use crate::trunc;
use loom_core::hub::Command;
use rune::{Cx, El, col, row, text};
use rune_kit::shell::{self, Page, SplitView, Toolbar};
use rune_kit::{Button, ButtonVariant, Dialog, Kit, Toast, ToastRegion};

pub fn view(s: &UiState, cx: &mut Cx<UiState>) -> El {
    let k = theme::kit(cx.system_dark());
    // One house tooltip for every `.help` in the app (R4.14).
    cx.help_look(theme::help_look(&k));
    let mut layer: Vec<El> = Vec::new();
    let body = match s.screen {
        Screen::Settings if s.project().is_some() => settings::page(s, cx, &k, &mut layer),
        Screen::Review if s.review.is_some() => review::page(s, cx, &k),
        Screen::Compare if s.compare.is_some() => fanout::page(s, cx, &k),
        _ => main_screen(s, cx, &k, &mut layer),
    };
    // The activity strip sits under every screen, one line tall, always visible.
    let body = col().w_full().h_full().min_h(0.0).child(col().w_full().grow(1.0).min_h(0.0).child(body)).child(strip::strip(s, cx, &k));
    launch_mark(s, &k, &mut layer);
    new_project::dialog(s, &k, &mut layer);
    fanout::dialog(s, &k, &mut layer);
    import::dialog(s, &k, &mut layer);
    // ---- phase 3 lane A (Q1 handoff, Q2 fan-out, Q3 import): add above this line ----
    // ----
    prompts::picker(s, &k, &mut layer);
    // ---- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line ----
    confirm_dialog(s, &k, &mut layer);
    if !s.toasts.is_empty() {
        let mut region = ToastRegion::new();
        for t in &s.toasts {
            let id = t.id;
            region = region.toast(Toast::new(format!("toast:{id}"), t.text.clone()).on_close(move |s: &mut UiState| s.toasts.retain(|x| x.id != id)).build(&k));
        }
        layer.push(region.build(&k));
    }
    rune_kit::root(body, layer)
}

/// The toolbar's title on every screen: the project's name, cut at the end when the toolbar is
/// narrow, with the whole name as tooltip (the kit's own title would cut it with none).
fn toolbar_title(s: &UiState, k: &Kit) -> El {
    let title = s.project().map(|p| p.name.clone()).unwrap_or_else(|| "Loom".to_owned());
    trunc::end(text(title.clone()).key("title").font(k.ty.ui_medium).color(k.c.text_base), title)
}

/// A full-window surface (Compare, Review, Settings) in the main screen's chrome (R6.24): the
/// titlebar row is the main screen's (the project's name in the middle, nothing beside the
/// traffic lights); Back, the surface's title and its own actions sit in a content header row
/// below it. Escape goes back as before (`on_key`).
pub fn surface(cx: &mut Cx<UiState>, s: &UiState, k: &Kit, back: El, title: String, actions: Vec<El>, body: El) -> El {
    let heading = trunc::end(text(title.clone()).key("page-title").font(k.ty.ui_medium).color(k.c.text_base), title);
    let header = row().key("page-header").w_full().px(12.0).pb(6.0).gap(8.0).center_y().child(back).child(col().grow(1.0).shrink().min_w(0.0).child(heading)).children(actions);
    let content = col().w_full().h_full().min_h(0.0).child(header).child(col().w_full().grow(1.0).min_h(0.0).child(body));
    Page::new(content).center(toolbar_title(s, k)).titlebar_inset(cx.titlebar_inset()).frame_inset(8.0).toolbar_in_panel().build(k)
}

fn main_screen(s: &UiState, cx: &mut Cx<UiState>, k: &Kit, layer: &mut Vec<El>) -> El {
    let has_project = s.project().is_some();
    let mut toolbar = Toolbar::new().center(toolbar_title(s, k));
    if has_project {
        let open = s.inspector.is_open();
        let attention = s.view().is_some_and(|v| v.attention);
        let toggle = theme::icon_button(k, &shell::INSPECTOR, if open { "Hide overview" } else { "Show overview" })
            .expanded(open)
            .on_press(|s: &mut UiState| {
                s.toggle_rail();
                if let Some(v) = s.view_mut() {
                    v.attention = false;
                }
            })
            .build()
            .key("overview-toggle");
        // The dot: something needs you and the Overview is closed.
        let toggle = row().child(toggle).children(attention.then(|| theme::dot(k.c.text_accent).key("overview-dot").pin(None, Some(3.0), Some(3.0), None)));
        let gear = theme::icon_button(k, &theme::GEAR, "Project settings")
            .on_press(|s: &mut UiState| {
                s.load_settings_drafts();
                s.screen = Screen::Settings;
            })
            .build()
            .key("settings-open");
        toolbar = toolbar.trailing(gear).trailing(toggle);
    }
    let main = conversation::pane(s, k, layer);
    // At the window's width, the coordinator pane yields first, then the rail, then the sidebar
    // (R6.22). The panes keep their chosen widths; only what is drawn is fitted.
    let window = cx.layout_with("split", |r| r[2].round()).unwrap_or(crate::SIZE.0);
    let open = |p: &rune_kit::shell::PaneState| p.is_open().then(|| (p.width(), p.min_width()));
    let (sw, rw) = crate::rail::fit(window, open(&s.sidebar), if has_project { open(&s.inspector) } else { None });
    let side = if s.sidebar.is_open() { crate::rail::drawn(&s.sidebar, sw) } else { s.sidebar };
    let rail = if s.inspector.is_open() { crate::rail::drawn(&s.inspector, rw) } else { s.inspector };
    let mut split = SplitView::new(main).sidebar(&side, |s: &mut UiState| &mut s.sidebar, sidebar::sidebar(s, k));
    if has_project {
        split = split.inspector(&rail, |s: &mut UiState| &mut s.inspector, overview::pane(s, k, layer));
    }
    split.toolbar(toolbar).titlebar_inset(cx.titlebar_inset()).frame_inset(8.0).toolbar_in_panel().sidebar_padding(14.0, 8.0).reduced_motion(cx.is_reduced_motion()).build(k)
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

fn confirm_dialog(s: &UiState, k: &Kit, layer: &mut Vec<El>) {
    let close = |s: &mut UiState| s.confirm = None;
    match &s.confirm {
        Some(Confirm::Delete { slug, name, worktrees, remove_worktrees }) => {
            let (slug, remove) = (slug.clone(), *remove_worktrees);
            let mut body = col().w_full().padding(16.0).gap(12.0).child(
                text("This removes the project's conversation, memory, library and thread transcripts from this Mac. Branches are always kept.")
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .wrap(),
            );
            if *worktrees > 0 {
                body = body.child(
                    rune_kit::Checkbox::new(remove)
                        .label(format!("Also remove {} (dirty ones are kept)", loom_core::words::plural(*worktrees, "clean thread worktree")))
                        .on_toggle(|s: &mut UiState| {
                            if let Some(Confirm::Delete { remove_worktrees, .. }) = &mut s.confirm {
                                *remove_worktrees = !*remove_worktrees;
                            }
                        })
                        .build(k)
                        .key("confirm-worktrees"),
                );
            }
            let actions = row()
                .w_full()
                .gap(8.0)
                .justify_end()
                .child(Button::new("Cancel").variant(ButtonVariant::Ghost).on_press(close).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("confirm-cancel"))
                .child(
                    Button::new("Delete project")
                        .variant(ButtonVariant::Danger)
                        .on_press(move |s: &mut UiState| {
                            s.send(Command::Delete { slug: slug.clone(), remove_worktrees: remove });
                            s.confirm = None;
                            s.screen = Screen::Main;
                        })
                        .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
                        .key("confirm-delete"),
                );
            Dialog::new("confirm", format!("Delete \"{name}\"?")).open(true).width(460.0).fit().on_close(close).child(body.child(actions)).build(k, layer);
        }
        Some(Confirm::Replace { slug, paths, names }) => {
            let (slug, paths) = (slug.clone(), paths.clone());
            let list = names.iter().take(6).map(|n| n.trim_start_matches("files/").to_owned()).collect::<Vec<_>>().join(", ");
            let body = col().w_full().padding(16.0).gap(12.0).child(text(format!("Already in the library: {list}. Replace with the new copies?")).font(k.ty.small).color(k.c.text_muted).wrap()).child(
                row().w_full().gap(8.0).justify_end().child(Button::new("Keep existing").variant(ButtonVariant::Ghost).on_press(close).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("confirm-cancel")).child(
                    Button::new("Replace")
                        .variant(ButtonVariant::Contrast)
                        .on_press(move |s: &mut UiState| {
                            s.send(Command::AddLibrary { slug: slug.clone(), paths: paths.clone(), replace: true });
                            s.confirm = None;
                        })
                        .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
                        .key("confirm-replace"),
                ),
            );
            Dialog::new("confirm", "Replace existing files?").open(!names.is_empty()).width(460.0).fit().on_close(close).child(body).build(k, layer);
        }
        None => {}
    }
}
