//! The Overview pane: Threads (six groups) | Context | Scheduled. Opening a thread shows it here
//! in place, with a back button.

use crate::state::{OverviewTab, UiState};
use crate::theme;
use loom_core::model::*;
use rune::{El, ScrollSpec, col, row, text};
use rune_kit::{Kit, SegmentedControl};

pub fn pane(s: &UiState, k: &Kit, layer: &mut Vec<El>) -> El {
    if let Some(tid) = s.open_thread.as_deref() {
        if s.thread(tid).is_some() {
            return super::thread::view(s, k, tid, layer);
        }
    }
    let Some(v) = s.view() else { return col() };
    let selected = match s.tab {
        OverviewTab::Threads => 0,
        OverviewTab::Context => 1,
        OverviewTab::Scheduled => 2,
    };
    let open = v.threads.iter().filter(|t| t.state != ThreadState::Resolved).count();
    let tabs = SegmentedControl::new(&[format!("Threads{}", if open > 0 { format!(" {open}") } else { String::new() }), "Context".to_owned(), "Scheduled".to_owned()], Some(selected))
        .label("Overview")
        .width(None)
        .as_tabs()
        .on_pick(|s: &mut UiState, i, _| {
            s.tab = [OverviewTab::Threads, OverviewTab::Context, OverviewTab::Scheduled][i.min(2)];
        })
        .build(k)
        .key("overview-tabs");
    let body = match s.tab {
        OverviewTab::Threads => threads(s, k, v),
        OverviewTab::Context => super::context::tab(s, k, v),
        OverviewTab::Scheduled => super::scheduled::tab(s, k, v),
    };
    col().key("overview").w_full().h_full().min_h(0.0).child(col().w_full().px(12.0).pt(12.0).pb(8.0).child(tabs)).child(body)
}

fn threads(s: &UiState, k: &Kit, v: &crate::state::ProjectView) -> El {
    let now = s.now();
    let mut list = col().key("overview-threads").w_full().px(12.0).pb(16.0).gap(14.0);
    if v.threads.is_empty() {
        return col().w_full().grow(1.0).center().padding(24.0).gap(6.0).key("overview-empty").child(crate::dither::loom_illustration(96.0, 60.0, k.c.text_faint)).child(text("No threads yet").font(k.ty.ui_medium).color(k.c.text_base)).child(
            text("Describe work in the conversation and it is handed to a thread. Each thread is its own session, with its own branch for code.").font(k.ty.small).color(k.c.text_muted).wrap().align(rune::Align::Center),
        );
    }
    let mut shown = 0;
    for (group, label) in GROUPS {
        let mut members: Vec<&ThreadMeta> = v.threads.iter().filter(|t| t.state.group() == group).collect();
        if members.is_empty() {
            continue;
        }
        members.sort_by_key(|t| std::cmp::Reverse(t.updated));
        let ink = theme::state_color(k, members[0].state);
        let mut g = col().key(format!("group:{group}")).w_full().gap(2.0).role("group").label(label).child(
            row().w_full().px(4.0).pb(4.0).gap(6.0).center_y().child(theme::dot(ink)).child(text(label).font(k.ty.text_xsmall_medium).color(k.c.text_muted)).child(theme::faint(k, members.len().to_string())),
        );
        for t in members {
            g = g.child(thread_row(s, k, t, now));
        }
        // Groups arrive a beat apart when the pane is opened by hand (hub updates land at once).
        list = list.child(theme::motion::appear(g, theme::motion::CARD).enter_delay(theme::motion::stagger(shown)));
        shown += 1;
    }
    k.scroll_bar(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).child(list))
}

fn thread_row(_s: &UiState, k: &Kit, t: &ThreadMeta, now: i64) -> El {
    let tid = t.id.clone();
    let sub = if !t.reason.is_empty() && t.state != ThreadState::Resolved {
        t.reason.clone()
    } else if !t.last_report.is_empty() {
        t.last_report.replace('\n', " ")
    } else {
        t.branch.clone().unwrap_or_else(|| "research".into())
    };
    let mut head = row().w_full().gap(8.0).center_y().child(text(t.title.clone()).font(k.ty.ui).color(k.c.text_base).truncate().grow(1.0).shrink());
    if t.state == ThreadState::Queued {
        head = head.child(theme::pill(k, "queued", k.c.text_muted));
    }
    if t.git.ahead > 0 || t.git.dirty {
        head = head.child(theme::faint(k, if t.git.dirty { format!("+{} · uncommitted", t.git.ahead) } else { format!("+{} commit{}", t.git.ahead, if t.git.ahead == 1 { "" } else { "s" }) }));
    }
    head = head.child(theme::faint(k, theme::age(now, t.updated)));
    k.interactive(col().w_full().px(10.0).py(8.0).gap(3.0).radius(k.radius.md).role("button").label(format!("{}, {}", t.title, t.state.label())).focusable(true).child(head).child(text(clip(&sub, 110)).font(k.ty.text_xsmall).color(k.c.text_muted).truncate()))
        .press_scale(theme::motion::PRESS_SCALE)
        .on_press_tx(move |s: &mut UiState, tx: &mut rune::Tx| {
            // Thread switching never animates.
            tx.instant();
            s.open_thread(&tid);
        })
        .key(format!("thread:{}", t.id))
}
