//! The activity strip: one line at the bottom of the window, always there, always saying what
//! Loom is doing. The words come from [`crate::strip::model`]; the dither field at the left edge
//! shows the same state without words. Every indeterminate visual in the app is paired with
//! words; this is where the pairing is guaranteed.

use crate::dither;
use crate::state::UiState;
use crate::strip::{self, Chip, Model, Tone};
use crate::theme::{self, motion};
use rune::{Cx, El, Tx, row, text};
use rune_kit::Kit;

pub const HEIGHT: f32 = 28.0;

pub fn strip(s: &UiState, cx: &mut Cx<UiState>, k: &Kit) -> El {
    let m = strip::model(s);
    let reduced = cx.is_reduced_motion();
    s.reduced_motion.set(reduced);
    // Reduce Motion: the field is its mode's still picture, density and colour only.
    let frame = if reduced { dither::Field::at(m.mode).still_frame() } else { s.field.frame() };
    let field = dither::field(frame, k.c.text_muted, k.c.text_accent).key("strip-field").label(strip::mode_label(m.mode));

    let mut line = row().key("strip-line").grow(1.0).shrink().min_w(0.0).h_full().gap(14.0).center_y().clip_fade(0.0, 0.0, 28.0, 0.0);
    if m.quiet() {
        line = line.child(motion::appear(text("All quiet.").key("strip-quiet").font(k.ty.text_xsmall).color(k.c.text_faint).nowrap(), motion::POPOVER));
    }
    if let Some(w) = &m.waiting {
        line = line.child(waiting(k, w));
    }
    if let Some(c) = &m.coordinator {
        line = line.child(motion::appear(text(c.clone()).key("strip-coordinator").font(k.ty.text_xsmall).color(k.c.text_base).nowrap(), motion::POPOVER));
    }
    for c in &m.chips {
        line = line.child(chip(k, c));
    }
    row()
        .key("strip")
        .role("status")
        .label(summary(&m))
        .w_full()
        .h(HEIGHT)
        .fill(k.c.page)
        .pl(18.0)
        .pr(14.0)
        .gap(12.0)
        .center_y()
        .child(field)
        .child(line)
}

fn summary(m: &Model) -> String {
    m.sentences().join(". ")
}

/// The pinned segment: how many things wait on the user, and the first of them. Pressing it
/// opens that thing.
fn waiting(k: &Kit, w: &strip::Waiting) -> El {
    let (slug, tid) = (w.slug.clone(), w.tid.clone());
    let pill = row()
        .key("strip-waiting")
        .h(20.0)
        .px(9.0)
        .gap(6.0)
        .center_y()
        .radius(10.0)
        .fill(k.c.text_accent.alpha(0.14))
        .role("button")
        .label(w.text.clone())
        .focusable(true)
        .child(theme::dot(k.c.text_accent))
        .child(text(w.text.clone()).font(k.ty.text_xsmall_medium).color(k.c.text_accent).nowrap())
        .on_press_tx(move |s: &mut UiState, tx: &mut Tx| open(s, tx, &slug, tid.as_deref()));
    motion::appear(motion::press(pill), motion::POPOVER)
}

/// One thread's statement: its title, what it is doing in words, and how long the turn has run.
fn chip(k: &Kit, c: &Chip) -> El {
    let ink = match c.tone {
        Tone::Normal => k.c.text_base,
        Tone::Muted => k.c.text_muted,
        Tone::Good => k.c.success.icon,
        Tone::Warn => k.c.warning.icon,
    };
    let (slug, tid) = (c.slug.clone(), c.tid.clone());
    let mut r = row().key(format!("strip-chip:{}", c.tid)).h(20.0).gap(6.0).center_y().role("button").label(c.sentence()).focusable(true);
    if c.whole {
        r = r.child(text(c.text.clone()).font(k.ty.text_xsmall_medium).color(ink).nowrap());
    } else {
        r = r.child(text(c.title.clone()).font(k.ty.text_xsmall_medium).color(k.c.text_base).nowrap()).child(text(c.text.clone()).font(k.ty.text_xsmall).color(if c.tone == Tone::Normal { k.c.text_muted } else { ink }).nowrap());
    }
    if let Some(e) = &c.elapsed {
        r = r.child(text(e.clone()).font(k.ty.text_xsmall).color(k.c.text_faint).nowrap());
    }
    let r = r.on_press_tx(move |s: &mut UiState, tx: &mut Tx| open(s, tx, &slug, Some(&tid)));
    motion::appear(motion::press(r), motion::POPOVER)
}

/// Open the project (and thread) a strip segment is about. Switching threads never animates.
fn open(s: &mut UiState, tx: &mut Tx, slug: &str, tid: Option<&str>) {
    tx.instant();
    if s.current.as_deref() != Some(slug) {
        s.select_project(slug);
    }
    s.screen = crate::state::Screen::Main;
    match tid {
        Some(tid) => s.open_thread(tid),
        None => s.open_thread = None,
    }
}
