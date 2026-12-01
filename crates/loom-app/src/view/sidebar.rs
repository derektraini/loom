//! Sidebar: the project list, New project, archived projects, and the CLI status footer.

use crate::state::UiState;
use crate::theme;
use loom_core::hub::Command;
use loom_core::model::{ProjectStatus, ThreadState};
use loom_core::words::plural;
use crate::trunc;
use loom_core::model::Project;
use rune::{El, col, el, row, text};
use rune_kit::Kit;
use rune_kit::shell::{RowStatus, Sidebar, SidebarRow, SidebarSection};

pub fn sidebar(s: &UiState, k: &Kit) -> El {
    let mut sb = Sidebar::new().label("Projects").row_gap(2.0).header(
        SidebarRow::new("New project")
            .icon(&theme::PLUS)
            .detail("⌘N")
            .height(32.0)
            .on_select(|s: &mut UiState, tx| {
                s.new_project.open = true;
                tx.focus_when_shown("np-name", false);
            })
            .build(k)
            .key("sidebar-new"),
    );
    for p in &s.projects {
        let v = s.views.get(&p.slug);
        // A thread Loom will resume by itself after a limit reset is not waiting on the user.
        let waiting = v.is_some_and(|v| v.threads.iter().any(|t| (t.state == ThreadState::Failed || t.state == ThreadState::WaitingOnYou) && !t.limit_park.as_ref().is_some_and(|p| p.auto)));
        // The strip is the one activity surface (R3.9): the row's second line is the project's
        // goal, never what is busy, and there is no wordless busy mark. The attention and unread
        // dots stay: they are navigation between projects, and the strip says what they are about.
        let mark = if waiting {
            Some(Mark::Attention)
        } else if v.is_some_and(|v| v.attention) {
            Some(Mark::Unread)
        } else {
            None
        };
        sb = sb.child(project_row(s, k, p, mark));
    }
    if !s.archived.is_empty() {
        let rows = s.archived.iter().map(|p| {
            let slug = p.slug.clone();
            SidebarRow::new(p.name.clone()).avatar(crate::icons::avatar(p)).height(30.0).detail("Unarchive").on_select(move |s: &mut UiState, _| s.send(Command::Unarchive { slug: slug.clone() })).build(k).key(format!("archived:{}", p.slug))
        });
        sb = sb.section(SidebarSection::new("Archived").key("sidebar-archived").count(s.archived.len()).collapsed(!s.show_archived).on_toggle(|s: &mut UiState, _| s.show_archived = !s.show_archived).rows(rows));
    }
    // Footer: which CLI Loom found, and whether it is signed in. Click to recheck.
    let (label, detail, bad) = match s.claude() {
        _ if !s.probed => ("Checking claude…".to_owned(), String::new(), false),
        Some(p) if p.usable() => (format!("claude {}", p.version.clone().unwrap_or_default().split_whitespace().next().unwrap_or("")), "signed in".to_owned(), false),
        // The full reason is in the banner and in Settings > Advanced; the footer stays short.
        Some(p) => ("claude".to_owned(), if p.path.is_none() { "not found" } else if p.signed_in == Some(false) { "not signed in" } else { "unavailable" }.to_owned(), true),
        None => ("claude".to_owned(), "not found".to_owned(), true),
    };
    let mut footer = SidebarRow::new(label).detail(detail).height(30.0).on_select(|s: &mut UiState, _| {
        s.send(Command::Recheck);
        s.toast("Rechecking the CLIs…");
    });
    if bad {
        footer = footer.status(RowStatus::Attention);
    }
    sb.footer(footer.build(k).key("sidebar-providers")).build(k)
}

/// A project row's height: the name over a goal wrapped to two lines. Every project row has it,
/// with a goal or without, so the list keeps one rhythm.
pub const PROJECT_ROW_HEIGHT: f32 = 60.0;

/// The dot a project row may carry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// Something in the project waits on you.
    Attention,
    /// Something new since you last looked.
    Unread,
}

/// What a project row's second line says: the goal, or (without one) how many threads are open.
pub fn project_subtitle(p: &Project, open_threads: usize) -> String {
    if !p.goal.trim().is_empty() {
        return p.goal.trim().to_owned();
    }
    match open_threads {
        0 => "No open threads".to_owned(),
        n => plural(n, "open thread"),
    }
}

/// A project row. The kit's `SidebarRow` takes its subtitle as a string and cuts it to one line
/// itself, so this builds the same row (inset, radius, hover and press overlays, selection fill,
/// the list's keyboard behaviour, its accessible name) with the goal wrapped to two lines
/// through the one truncation component, its whole text a hover away while it is cut.
fn project_row(s: &UiState, k: &Kit, p: &Project, mark: Option<Mark>) -> El {
    let c = &k.c;
    let selected = s.current.as_deref() == Some(p.slug.as_str());
    let open = s.views.get(&p.slug).map(|v| v.threads.iter().filter(|t| t.state != ThreadState::Resolved).count()).unwrap_or(0);
    let sub = project_subtitle(p, open);
    let paused = p.status == ProjectStatus::Paused;
    let ink = if selected { c.text_base } else { c.text_muted };
    let mut said: Vec<String> = vec![];
    if paused {
        said.push("Paused".to_owned());
    }
    match mark {
        Some(Mark::Attention) => said.push(rune::labels::label(rune::Label::NeedsAttention).into()),
        Some(Mark::Unread) => said.push(rune::labels::label(rune::Label::Unread).into()),
        None => {}
    }
    let slug = p.slug.clone();
    let font = rune::TextStyle { weight: 500.0, ..k.ty.ui_compact };
    let name = trunc::end(text(p.name.clone()).key("label").font(font).color(ink), p.name.clone()).grow(1.0).shrink().a11y_hidden();
    let lead = row().key("avatar").size(16.0, 16.0).center().child(crate::icons::avatar(p)).a11y_hidden();
    let mut first = row().key("line1").w_full().gap(6.0).center_y().child(lead).child(name);
    if paused {
        // A status word beside the name: the goal stays where it is.
        first = first.child(text("Paused").key(format!("project:{}:paused", p.slug)).font(k.ty.small).color(c.text_faint).a11y_hidden());
    }
    let goal = trunc::wrap(text(sub.clone()).key(format!("project:{}:goal", p.slug)).font(k.ty.caption()).color(c.text_faint).wrap().w_full(), sub.clone());
    let second = row().key("line2").w_full().pl(16.0 + 6.0).child(goal);
    let mut r = row()
        .label(format!("{}, {sub}", p.name))
        .description(said.join(", "))
        .w_full()
        .h(PROJECT_ROW_HEIGHT)
        .pl(8.0)
        .pr(8.0)
        .gap(6.0)
        .center_y()
        .radius(k.radius.md)
        .motion(k.motion.control)
        .hover_group()
        .hover_motion(rune::Anim::INSTANT, rune::Anim::INSTANT)
        .focusable(true)
        .focus_selected(selected);
    r = k.interactive(r);
    if selected {
        r = r.fill(c.pressed);
    }
    r = r.child(col().key("lines").grow(1.0).shrink().min_w(0.0).gap(1.0).child(first).child(second));
    if let Some(m) = mark {
        let color = match m {
            Mark::Attention => c.warning.icon,
            Mark::Unread => c.bg_accent,
        };
        let dot = el().size(7.0, 7.0).radius(3.5).fill(color);
        // A wordless dot says what it means on hover (the row's description says it aloud).
        let means = match m {
            Mark::Attention => "Something here is waiting on you",
            Mark::Unread => "New activity since you last looked",
        };
        r = r.child(row().key("status").size(20.0, 20.0).center().help(means).child(row().key("status-mark").size(20.0, 20.0).center().child(dot).a11y_hidden()));
    }
    r.on_press_tx(move |s: &mut UiState, tx: &mut rune::Tx| {
        // Switching projects (and with it threads) never animates.
        tx.instant();
        s.select_project(&slug)
    })
    .role("listitem")
    .key(format!("project:{}", p.slug))
}
