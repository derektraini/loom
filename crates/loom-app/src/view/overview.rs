//! The Overview pane: Threads (six groups) | Context | Scheduled. Opening a thread shows it here
//! in place, with a back button.

use crate::state::{OverviewTab, UiState};
use crate::theme;
use crate::trunc;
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
        OverviewTab::Threads => col().w_full().grow(1.0).min_h(0.0).child(super::import::entry(s, k)).child(threads(s, k, v)),
        OverviewTab::Context => super::context::tab(s, k, v),
        OverviewTab::Scheduled => super::scheduled::tab(s, k, v),
    };
    // The project's icon leads the tab row, so the Overview says whose threads these are without
    // a header of its own (and without taking any height).
    let mark = s.project().map(|p| row().key("overview-icon").size(22.0, 22.0).center().role("image").label(format!("{} icon: {}", p.name, crate::icons::spoken(&p.icon))).child(crate::icons::icon(&p.icon, &p.name, 22.0)));
    col().key("overview").w_full().h_full().min_h(0.0).child(row().w_full().px(12.0).pt(12.0).pb(8.0).gap(10.0).center_y().children(mark).child(col().grow(1.0).shrink().child(tabs))).child(body).child(limits(s, k))
}

/// The limits strip: the signed-in account's five-hour and seven-day usage as bars, each with
/// the time until it resets, from the meters the CLI reports on every turn. A CLI that reports
/// no comparable data (pi) is not drawn; if this project uses it, a line says so instead.
fn limits(s: &UiState, k: &Kit) -> El {
    let now = s.now();
    let mut c = col().key("limits").w_full().px(16.0).py(10.0).gap(6.0).border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak).role("group").label("Plan limits");
    let mut any = false;
    for m in &s.limits {
        for (id, name, used, resets) in [("5h", "5h", m.five_hour, m.five_hour_resets_at.or(m.resets_at)), ("7d", "7d", m.seven_day, m.seven_day_resets_at)] {
            let Some(used) = used else { continue };
            any = true;
            // A window whose reset has passed since the CLI last spoke is no longer this full.
            let stale = resets.is_some_and(|r| r <= now);
            let ink = if stale { k.c.text_faint } else if used >= 1.0 { k.c.danger.icon } else if used >= 0.8 { k.c.warning.icon } else { k.c.text_accent };
            let when = match resets {
                Some(_) if stale => "reset since last report".to_owned(),
                Some(r) => format!("resets in {}", crate::strip::countdown(r - now)),
                None => "reset time not reported".to_owned(),
            };
            let pct = format!("{}%", (used.clamp(0.0, 9.99) * 100.0).round() as i32);
            let key = if m.provider == "claude" { format!("limits-{id}") } else { format!("limits-{}-{id}", m.provider) };
            c = c.child(
                row()
                    .key(key.clone())
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .role("meter")
                    .label(format!("{} {name} usage {pct}, {when}", m.provider))
                    .child(text(format!("{} {name}", m.provider)).font(k.ty.text_xsmall_medium).color(k.c.text_muted).w(62.0).nowrap())
                    .child(row().grow(1.0).h(4.0).radius(2.0).fill(k.c.layer_03).child(rune::el().w_frac(used.clamp(0.0, 1.0)).h_full().radius(2.0).fill(ink)))
                    .child(text(pct).font(k.ty.text_xsmall_medium).color(k.c.text_base).w(34.0).align(rune::Align::End).nowrap())
                    .child(text(when).key(format!("{key}-reset")).font(k.ty.text_xsmall).color(k.c.text_faint).w(112.0).nowrap()),
            );
        }
    }
    if !any {
        c = c.child(text("No plan-limit data yet. It appears after the first claude turn.").key("limits-none").font(k.ty.text_xsmall).color(k.c.text_faint).wrap());
    } else if let Some(seen) = s.limits.iter().map(|m| m.seen_at).max() {
        c = c.child(text(format!("As reported by the CLI {}.", if now - seen < 60 { "just now".to_owned() } else { format!("{} ago", theme::age(now, seen)) })).key("limits-seen").font(k.ty.text_xsmall).color(k.c.text_faint));
    }
    // pi parity: say in place that there is nothing to show for it, rather than a made-up bar.
    let uses_pi = s.project().is_some_and(|p| p.threads.provider == "pi" || p.coordinator.provider == "pi") || s.view().is_some_and(|v| v.threads.iter().any(|t| t.provider == "pi"));
    if uses_pi && !s.limits.iter().any(|m| m.provider == "pi") {
        c = c.child(text("pi does not report plan limits, so none are shown for it.").key("limits-pi").font(k.ty.text_xsmall).color(k.c.text_faint).wrap());
    }
    c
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
    // Fan-outs first: their comparison is the way to their attempts.
    if let Some(f) = super::fanout::overview_groups(s, k, v) {
        list = list.child(theme::motion::appear(f, theme::motion::CARD));
        shown += 1;
    }
    // One group per display state, in its order; empty groups are not shown.
    for d in DisplayState::ALL {
        let (group, label) = (d.key(), d.label());
        let mut members: Vec<&ThreadMeta> = v.threads.iter().filter(|t| t.display_state().key() == group).collect();
        if members.is_empty() {
            continue;
        }
        members.sort_by_key(|t| std::cmp::Reverse(t.updated));
        // A parked group takes the warning colour when any of its threads needs a manual resume.
        let ink = theme::state_color(k, members.iter().map(|t| t.display_state()).find(|d| matches!(d, DisplayState::ParkedOnLimit { manual: true })).unwrap_or(d));
        // The count is its own element; the group reads as words: "Waiting on you, 2 threads".
        let said = group_label(label, members.len());
        let mut g = col().key(format!("group:{group}")).w_full().gap(2.0).role("group").label(said.clone()).child(
            row()
                .key(format!("group:{group}:head"))
                .w_full()
                .px(4.0)
                .pb(4.0)
                .gap(6.0)
                .center_y()
                .label(said)
                .child(theme::dot(ink))
                .child(text(label).key(format!("group:{group}:label")).font(k.ty.text_xsmall_medium).color(k.c.text_muted))
                .child(theme::faint(k, loom_core::words::number(members.len())).key(format!("group:{group}:count"))),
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

/// A group header as words: "Waiting on you, 2 threads".
pub fn group_label(label: &str, n: usize) -> String {
    format!("{label}, {}", loom_core::words::plural(n, "thread"))
}

fn thread_row(_s: &UiState, k: &Kit, t: &ThreadMeta, now: i64) -> El {
    let tid = t.id.clone();
    let sub = if let Some(p) = t.limit_park.as_ref().filter(|_| t.state == ThreadState::WaitingOnYou) {
        match (p.resets_at, p.auto) {
            (Some(r), true) if r > now => format!("Parked on the usage limit; resumes in {}", crate::strip::countdown(r - now)),
            (Some(_), true) => "Parked on the usage limit; resuming now".to_owned(),
            _ => "Parked on the usage limit; resume it manually".to_owned(),
        }
    } else if !t.reason.is_empty() && t.state != ThreadState::Resolved {
        t.reason.clone()
    } else if !t.last_report.is_empty() {
        t.last_report.replace('\n', " ")
    } else {
        t.branch.clone().unwrap_or_else(|| "research".into())
    };
    // A branch differs at its end: cut in the middle. Anything else is a preview: cut at the end.
    let is_branch = t.branch.as_deref() == Some(sub.as_str());
    let mut head = row().w_full().gap(8.0).center_y().child(trunc::end(text(t.title.clone()).font(k.ty.ui).color(k.c.text_base), t.title.clone()).grow(1.0).shrink());
    if t.git.ahead > 0 || t.git.dirty {
        head = head.child(theme::faint(k, if t.git.dirty { format!("+{} · uncommitted", t.git.ahead) } else { format!("+{}", loom_core::words::plural(t.git.ahead as usize, "commit")) }));
    }
    head = head.child(theme::faint(k, theme::age(now, t.updated)));
    k.interactive(col().w_full().px(10.0).py(8.0).gap(3.0).radius(k.radius.md).role("button").label(format!("{}, {}", t.title, t.display_state().label())).focusable(true).child(head).child({
        let el = text(sub.clone()).key(format!("thread:{}:sub", t.id)).font(k.ty.text_xsmall).color(k.c.text_muted);
        if is_branch { trunc::middle(el, sub) } else { trunc::end(el, sub) }
    }))
        .press_scale(theme::motion::PRESS_SCALE)
        .on_press_tx(move |s: &mut UiState, tx: &mut rune::Tx| {
            // Thread switching never animates.
            tx.instant();
            s.open_thread(&tid);
        })
        .key(format!("thread:{}", t.id))
}
