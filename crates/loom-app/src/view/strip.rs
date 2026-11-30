//! The activity strip: one line at the bottom of the window, always there, always saying what
//! Loom is doing. The words come from [`crate::strip::model`]; the dither field at the left edge
//! shows the same state without words. Every indeterminate visual in the app is paired with
//! words; this is where the pairing is guaranteed.
//!
//! When the line runs out of room, [`crate::strip::fit`] decides what stays: whole segments in
//! priority order, then one "+N more" summary that opens the Overview. Nothing is clipped
//! mid-word; the right-edge fade is the last resort and a fitted strip keeps clear of it.

use crate::dither;
use crate::state::{Screen, UiState};
use crate::strip::{self, Chip, Model, Segment, Tone};
use crate::theme::{self, motion};
use crate::trunc;
use rune::{Cx, El, TextStyle, Tx, row, text};
use rune_kit::Kit;

pub const HEIGHT: f32 = 28.0;
/// Space between two segments.
const GAP: f32 = 14.0;
/// The fade mask at the line's right edge. The fit keeps every segment out of it.
const FADE: f32 = 28.0;
/// Strip padding and the field's slot, left of the line.
const PAD_L: f32 = 18.0;
const PAD_R: f32 = 14.0;
const FIELD_GAP: f32 = 12.0;
/// Inside a chip: the gap between its texts.
const CHIP_GAP: f32 = 6.0;
/// Inside a pill (waiting, "+N more"): side padding, the dot and its gap.
const PILL_PX: f32 = 9.0;
const DOT: f32 = 8.0;
/// Measured widths are exact; this keeps a rounding difference from ever reaching a glyph.
const MARGIN: f32 = 2.0;

pub fn strip(s: &UiState, cx: &mut Cx<UiState>, k: &Kit) -> El {
    let m = strip::model(s);
    let reduced = cx.is_reduced_motion();
    s.reduced_motion.set(reduced);
    // Reduce Motion: the field is its mode's still picture, density and colour only.
    let frame = if reduced { dither::Field::at(m.mode).still_frame() } else { s.field.frame() };
    // At strip size the field draws coarse density blocks: density, not texture, is what reads.
    let field = dither::strip_field(frame, k.c.text_muted, k.c.text_accent).key("strip-field").label(strip::mode_label(m.mode)).help(strip::mode_label(m.mode));

    let mut line = row().key("strip-line").grow(1.0).shrink().min_w(0.0).h_full().gap(GAP).center_y().clip_fade(0.0, 0.0, FADE, 0.0);
    if m.quiet() {
        line = line.child(motion::appear(text("All quiet.").key("strip-quiet").font(k.ty.text_xsmall).color(k.c.text_faint).nowrap(), motion::POPOVER));
    } else {
        // The room the line has, from the strip's laid-out width (the first frame has none yet
        // and shows everything; the next one fits).
        let budget = cx.layout_size("strip").map_or(f32::INFINITY, |[w, _]| w - PAD_L - PAD_R - dither::W - FIELD_GAP - FADE);
        let segments = m.segments();
        let widths: Vec<f32> = segments.iter().map(|sg| width(k, sg)).collect();
        let fit = strip::fit(&widths, budget, GAP, |n| more_width(k, n));
        for sg in &segments[..fit.keep] {
            let squeeze = fit.squeeze.filter(|_| fit.keep == 1);
            line = line.child(match sg {
                Segment::Waiting(w) => waiting(k, w, squeeze),
                Segment::Coordinator(c) => coordinator(k, c, squeeze),
                Segment::Chip(c) => chip(k, c, squeeze),
            });
        }
        if fit.more > 0 {
            line = line.child(more(k, &segments[fit.keep..]));
        }
    }
    row()
        .key("strip")
        .role("status")
        .label(summary(&m))
        .w_full()
        .h(HEIGHT)
        .fill(k.c.page)
        .pl(PAD_L)
        .pr(PAD_R)
        .gap(FIELD_GAP)
        .center_y()
        .child(field)
        .child(line)
}

/// Everything the strip says, the dropped segments included: what a screen reader hears.
fn summary(m: &Model) -> String {
    m.sentences().join(". ")
}

fn measure(t: &str, style: TextStyle) -> f32 {
    rune::text::measure(t, &[], style, None).0
}

/// A segment's width as drawn, from Rune's own text measurement.
fn width(k: &Kit, sg: &Segment) -> f32 {
    MARGIN
        + match sg {
            Segment::Waiting(w) => 2.0 * PILL_PX + DOT + CHIP_GAP + measure(&w.text, k.ty.text_xsmall_medium),
            Segment::Coordinator(c) => measure(c, k.ty.text_xsmall),
            Segment::Chip(c) => {
                let words = if c.whole { measure(&c.text, k.ty.text_xsmall_medium) } else { measure(&c.title, k.ty.text_xsmall_medium) + CHIP_GAP + measure(&c.text, k.ty.text_xsmall) };
                words + c.elapsed.as_ref().map_or(0.0, |e| CHIP_GAP + measure(e, k.ty.text_xsmall))
            }
        }
}

fn more_words(n: usize) -> String {
    format!("+{} more", loom_core::words::number(n))
}

fn more_width(k: &Kit, n: usize) -> f32 {
    MARGIN + 2.0 * PILL_PX + measure(&more_words(n), k.ty.text_xsmall_medium)
}

/// A row cut to `squeeze` points: only a segment that cannot fit alone gets one.
fn squeezed(r: El, squeeze: Option<f32>) -> El {
    match squeeze {
        Some(w) => r.max_w(w).min_w(0.0).shrink(),
        None => r,
    }
}

/// The pinned segment: how many things wait on the user, and the first of them. Pressing it
/// opens that thing. Squeezed, the words end-truncate: the thread's title is at their end.
fn waiting(k: &Kit, w: &strip::Waiting, squeeze: Option<f32>) -> El {
    let (slug, tid) = (w.slug.clone(), w.tid.clone());
    let mut words = text(w.text.clone()).font(k.ty.text_xsmall_medium).color(k.c.text_accent).nowrap();
    if squeeze.is_some() {
        words = trunc::end(words, w.text.clone()).shrink().min_w(0.0);
    }
    let pill = row()
        .key("strip-waiting")
        .h(20.0)
        .px(PILL_PX)
        .gap(CHIP_GAP)
        .center_y()
        .radius(10.0)
        .fill(k.c.text_accent.alpha(0.14))
        .role("button")
        .label(w.text.clone())
        .focusable(true)
        .child(theme::dot(k.c.text_accent))
        .child(words)
        .on_press_tx(move |s: &mut UiState, tx: &mut Tx| open(s, tx, &slug, tid.as_deref()));
    motion::appear(motion::press(squeezed(pill, squeeze)), motion::POPOVER)
}

fn coordinator(k: &Kit, c: &str, squeeze: Option<f32>) -> El {
    let mut t = text(c.to_owned()).key("strip-coordinator").font(k.ty.text_xsmall).color(k.c.text_base).nowrap();
    if let Some(w) = squeeze {
        t = trunc::end(t, c.to_owned()).max_w(w).shrink().min_w(0.0);
    }
    motion::appear(t, motion::POPOVER)
}

/// One thread's statement: its title, what it is doing in words, and how long the turn has run.
/// Squeezed, the title end-truncates and the verb stays whole.
fn chip(k: &Kit, c: &Chip, squeeze: Option<f32>) -> El {
    let ink = match c.tone {
        Tone::Normal => k.c.text_base,
        Tone::Muted => k.c.text_muted,
        Tone::Good => k.c.success.icon,
        Tone::Warn => k.c.warning.icon,
    };
    let (slug, tid) = (c.slug.clone(), c.tid.clone());
    let title = |t: String| {
        let el = text(t).font(k.ty.text_xsmall_medium).color(k.c.text_base).nowrap();
        if squeeze.is_some() { trunc::end(el, c.title.clone()).shrink().min_w(0.0) } else { el }
    };
    let mut r = row().key(format!("strip-chip:{}", c.tid)).h(20.0).gap(CHIP_GAP).center_y().role("button").label(c.sentence()).focusable(true);
    match (c.whole, squeeze.and(c.text.find(&c.title))) {
        // A whole sentence that names the thread, cut to the room there is: only the title
        // inside it may shrink.
        (true, Some(at)) => {
            let (lead, rest) = (c.text[..at].trim_end(), c.text[at + c.title.len()..].trim_start());
            r = r.gap(3.5);
            if !lead.is_empty() {
                r = r.child(text(lead.to_owned()).font(k.ty.text_xsmall_medium).color(ink).nowrap());
            }
            r = r.child(title(c.title.clone()).color(ink));
            if !rest.is_empty() {
                r = r.child(text(rest.to_owned()).font(k.ty.text_xsmall_medium).color(ink).nowrap());
            }
        }
        (true, None) => r = r.child(text(c.text.clone()).font(k.ty.text_xsmall_medium).color(ink).nowrap()),
        (false, _) => r = r.child(title(c.title.clone())).child(text(c.text.clone()).font(k.ty.text_xsmall).color(if c.tone == Tone::Normal { k.c.text_muted } else { ink }).nowrap()),
    }
    if let Some(e) = &c.elapsed {
        r = r.child(text(e.clone()).font(k.ty.text_xsmall).color(k.c.text_faint).nowrap());
    }
    let r = r.on_press_tx(move |s: &mut UiState, tx: &mut Tx| open(s, tx, &slug, Some(&tid)));
    motion::appear(motion::press(squeezed(r, squeeze)), motion::POPOVER)
}

/// What did not fit, as one segment: "+2 more". Pressing it opens the Overview, where every
/// thread and its state is listed; the dropped sentences are its label and its tooltip.
fn more(k: &Kit, dropped: &[Segment]) -> El {
    let said: Vec<String> = dropped.iter().map(Segment::sentence).collect();
    let words = more_words(dropped.len());
    let pill = row()
        .key("strip-more")
        .h(20.0)
        .px(PILL_PX)
        .center_y()
        .radius(10.0)
        .fill(k.c.layer_02)
        .role("button")
        .label(format!("{} more: {}", loom_core::words::number(dropped.len()), said.join(". ")))
        .help(said.join("\n"))
        .focusable(true)
        .child(text(words).font(k.ty.text_xsmall_medium).color(k.c.text_muted).nowrap())
        .on_press_tx(|s: &mut UiState, tx: &mut Tx| {
            tx.instant();
            s.screen = Screen::Main;
            s.rail.opened(&mut s.inspector);
        });
    motion::appear(motion::press(pill), motion::POPOVER)
}

/// Open the project (and thread) a strip segment is about. Switching threads never animates.
fn open(s: &mut UiState, tx: &mut Tx, slug: &str, tid: Option<&str>) {
    tx.instant();
    if s.current.as_deref() != Some(slug) {
        s.select_project(slug);
    }
    s.screen = Screen::Main;
    match tid {
        Some(tid) => s.open_thread(tid),
        None => s.open_thread = None,
    }
}
