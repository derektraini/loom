//! Review: what a thread changed against its pinned base, with a guarded local merge.
//! Loom never pushes. The merge button is only live when the main checkout is clean and on base.

use crate::state::{Screen, UiState};
use crate::theme;
use loom_core::hub::Command;
use loom_core::model::ThreadState;
use rune::{Cx, El, Tx, col, row, text};
use rune_kit::diff::DiffView;
use rune_kit::shell::Page;
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};

pub fn page(s: &UiState, cx: &mut Cx<UiState>, k: &Kit) -> El {
    let Some(r) = &s.review else { return col() };
    let slug = s.current.clone().unwrap_or_default();
    let t = s.thread(&r.tid);
    let title = t.map(|t| t.title.clone()).unwrap_or_else(|| r.tid.clone());
    let state = t.map(|t| t.state).unwrap_or(ThreadState::Idle);
    let base = t.and_then(|t| t.base.clone()).unwrap_or_else(|| "base".into());
    let landing = state == ThreadState::Landing;
    let merged = state == ThreadState::Resolved;

    let back = Button::new("Back").variant(ButtonVariant::Ghost).icon(&theme::BACK).on_press(|s: &mut UiState| s.screen = Screen::Main).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("review-back");
    let (a, b, c) = (slug.clone(), slug.clone(), slug.clone());
    let (ta, tb, tc) = (r.tid.clone(), r.tid.clone(), r.tid.clone());
    let cmd = r.merge_cmd.clone();
    let can_merge = r.blocker.is_none() && !r.empty && !landing && !merged;
    let merge = Button::new(if landing { "Merging…".to_owned() } else if merged { "Merged".to_owned() } else { format!("Merge into {base}") })
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Small)
        .disabled(!can_merge)
        .on_press(move |s: &mut UiState| s.send(Command::Merge { slug: a.clone(), tid: ta.clone() }))
        .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
        .key("review-merge");
    let copy = Button::new("Copy merge command").variant(ButtonVariant::Outline).control_size(ControlSize::Small).disabled(cmd.is_empty()).on_press_tx(move |s: &mut UiState, tx: &mut Tx| {
        tx.copy(cmd.clone());
        s.toast("Merge command copied");
    })
    .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
    .key("review-copy");
    let conflict = t.is_some_and(|t| t.reason.starts_with("Merge conflict"));
    let fix = Button::new(if conflict { "Ask thread to rebase" } else { "Ask thread to fix" }).variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |s: &mut UiState| {
        if conflict {
            s.send(Command::AskRebase { slug: b.clone(), tid: tb.clone() });
        }
        s.screen = Screen::Main;
        s.open_thread(&tb);
    })
    .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
    .key("review-fix");
    let refresh = Button::new("Refresh").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| s.send(Command::LoadReview { slug: c.clone(), tid: tc.clone() })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("review-refresh");

    let files = s.diff.files();
    let (adds, dels): (usize, usize) = files.iter().fold((0, 0), |(a, d), f| (a + f.additions(), d + f.deletions()));
    let summary = row()
        .w_full()
        .px(20.0)
        .py(10.0)
        .gap(8.0)
        .center_y()
        .child(theme::pill(k, state.label(), theme::state_color(k, state)))
        .child(theme::muted(k, format!("{} file{} changed · +{adds} −{dels} · never pushed", files.len(), if files.len() == 1 { "" } else { "s" })).grow(1.0).shrink().truncate())
        .child(fix)
        .child(copy)
        .child(merge)
        .key("review-summary");

    let mut body = col().key("review").w_full().h_full().min_h(0.0).child(summary);
    if let Some(why) = &r.blocker {
        if !merged {
            body = body.child(col().w_full().px(20.0).pb(10.0).child(theme::banner(k, k.c.warning.icon, format!("In-app merge is unavailable: {why} You can still copy the merge command."), None).key("review-blocker")));
        }
    }
    if conflict {
        if let Some(t) = t {
            body = body.child(col().w_full().px(20.0).pb(10.0).child(theme::banner(k, k.c.danger.icon, format!("{}. The merge was aborted and {base} is unchanged.", t.reason), None).key("review-conflict")));
        }
    }
    body = if r.empty {
        body.child(col().key("review-empty").w_full().grow(1.0).center().gap(6.0).child(crate::dither::loom_illustration(96.0, 60.0, k.c.text_faint)).child(text("No changes").font(k.ty.ui_medium).color(k.c.text_base)).child(theme::muted(k, "This thread has not changed any files relative to its base.")))
    } else {
        body.child(col().w_full().grow(1.0).min_h(0.0).child(DiffView::new(|s: &UiState| &s.diff, |s: &mut UiState| &mut s.diff).key("review-diff").scroll_bar(true).build(s, k)))
    };
    Page::new(body).title(format!("Review · {title}")).leading(back).trailing(refresh).titlebar_inset(cx.titlebar_inset()).frame_inset(8.0).toolbar_in_panel().build(k)
}
