//! Sidebar: the project list, New project, archived projects, and the CLI status footer.

use crate::state::UiState;
use crate::theme;
use loom_core::hub::Command;
use loom_core::model::{ProjectStatus, ThreadState};
use loom_core::words::plural;
use rune::El;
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
        let slug = p.slug.clone();
        let v = s.views.get(&p.slug);
        let working = v.is_some_and(|v| v.busy || v.threads.iter().any(|t| t.state == ThreadState::Working));
        // A thread Loom will resume by itself after a limit reset is not waiting on the user.
        let waiting = v.is_some_and(|v| v.threads.iter().any(|t| t.state == ThreadState::WaitingOnYou && !t.limit_park.as_ref().is_some_and(|p| p.auto)));
        let running = v.map(|v| v.threads.iter().filter(|t| t.state == ThreadState::Working).count()).unwrap_or(0);
        let subtitle = match p.status {
            ProjectStatus::Paused => "Paused".to_owned(),
            // The busy mark is never left to speak for itself: the row says what is busy.
            // The goal is passed whole: the row cuts it to the room it has (R3 gives it two lines).
            _ if working && !waiting && running > 0 => format!("{} working", plural(running, "thread")),
            _ if working && !waiting => "Coordinator is thinking…".to_owned(),
            _ if !p.goal.is_empty() => p.goal.clone(),
            _ => match v.map(|v| v.threads.iter().filter(|t| t.state != ThreadState::Resolved).count()).unwrap_or(0) {
                0 => "No open threads".to_owned(),
                n => plural(n, "open thread"),
            },
        };
        // The project's icon sits in the row's 16 point leading slot: the row keeps its height and
        // every project's text starts at the same place (the New project row's icon lines up too).
        let mut row = SidebarRow::new(p.name.clone()).avatar(crate::icons::avatar(p)).height(44.0).subtitle(subtitle).selected(s.current.as_deref() == Some(p.slug.as_str())).on_select(move |s: &mut UiState, tx| {
            // Switching projects (and with it threads) never animates.
            tx.instant();
            s.select_project(&slug)
        });
        if waiting {
            row = row.status(RowStatus::Attention);
        } else if working {
            // Busy is drawn in the app's own dither language, beside the words in the subtitle.
            row = row.status(RowStatus::Other(crate::dither::field(super::thread::live_frame(s), k.c.text_muted, k.c.text_accent).size(20.0, 8.0).a11y_hidden()));
        } else if v.is_some_and(|v| v.attention) {
            row = row.status(RowStatus::Unread);
        }
        sb = sb.child(row.build(k).key(format!("project:{}", p.slug)));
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
