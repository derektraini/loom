//! The activity rail of a thread's transcript (DESIGN.md, Activity rail): a 1.5 pt line in the
//! margin left of the column, one dot per entry, muted group labels where the work moves on (the
//! running task-list step, or else the phase), and one moving entry, the head, where the work is now.
//!
//! Each entry draws its own slice of the rail, behind its content and out of flow, so wrapped
//! prose, cards and log cards need no measuring and no row changes height. The line into an
//! entry runs from the entry above's gap down to the entry's dot; the line out runs from the dot
//! to the entry's bottom and shows only once another entry follows. A new segment draws itself
//! on and the new dot pops in as the line reaches it; finished rows never move. Under Reduce
//! Motion everything just appears. The rail is decoration: it is hidden from accessibility, and
//! a failed entry keeps its worded tag beside its red dot.

use crate::theme::{self, motion};
use rune::{Anim, Color, Curve, El, LineCap, LoopSpec, Sequence, Shape, Transition, col, row, text};
use loom_core::activity::Label;
use rune_kit::Kit;

/// The line's width.
pub const LINE: f32 = 1.5;
/// How far left of the column's edge the line runs (the dot's centre).
pub const INSET: f32 = 14.0;
/// A dot's diameter.
pub const DOT: f32 = 8.0;
/// A group label's height, over the entry it names: one caption line, cut with "…".
pub const LABEL_H: f32 = 18.0;
/// Length of the horizontal tick anchoring a group label to the vertical rail line.
const LABEL_TICK: f32 = 6.0;
/// How far the rail's box reaches past the column on each side, to hold the line and the dot.
const REACH: f32 = 32.0;

/// Where an entry's dot sits, as the centre of its first line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Anchor {
    /// A 24 pt tool-run row.
    Run,
    /// Prose: the first line of body text.
    Prose,
    /// A card: its header row.
    Card,
}

impl Anchor {
    fn y(self, r: theme::Rhythm) -> f32 {
        match self {
            Anchor::Run => r.tool_run_h / 2.0,
            Anchor::Prose => r.body_lh / 2.0,
            Anchor::Card => r.card_py + 10.0,
        }
    }
}

/// What an entry's dot says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mark {
    /// Settled work: a quiet dot.
    Quiet,
    /// A failed call or a blocked report: red, beside its worded tag.
    Failed,
    /// Stopped part-way, or waiting on you: amber.
    Waiting,
}

/// How an entry's vertical rail line connects to neighbouring entries in the same turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Join {
    Single,
    Start,
    Middle,
    End,
}

impl Join {
    pub const fn above(self) -> bool {
        matches!(self, Join::Middle | Join::End)
    }
    pub const fn below(self) -> bool {
        matches!(self, Join::Start | Join::Middle)
    }
}

/// Entrance and live-head motion policy for one rail entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RailMotion {
    /// Settled historical entry (no entrance motion).
    Static,
    /// Newly arrived entry with Reduce Motion enabled (instant, no fade).
    FreshReduced,
    /// Newly arrived entry with entrance motion enabled.
    FreshAnimate,
}

/// One entry's slice of the rail.
pub struct Slot<'a> {
    /// Stable for the entry's life: its first transcript item.
    pub key: String,
    pub mark: Mark,
    pub anchor: Anchor,
    pub join: Join,
    /// The running entry: an indigo dot with a soft pulse, and one sweep over its row.
    pub head: bool,
    /// A group label over the entry, where the work moves on: the running task-list step, or
    /// else the phase. A step borrows from the transcript, so it costs no copy per frame.
    pub label: Option<Label<'a>>,
    /// How wide the entry may grow (the column, or the data lane for a table card).
    pub max_w: f32,
    pub rhythm: theme::Rhythm,
    pub motion: RailMotion,
}

impl Slot<'_> {
    /// Draw, pop, blur-in, pulse and sweep are on.
    fn moves(&self) -> bool {
        self.motion == RailMotion::FreshAnimate
    }
}

/// `entry` with its slice of the rail behind it, and its group label over it.
pub fn wrap(k: &Kit, slot: Slot, entry: El) -> El {
    let key = slot.key.clone();
    let mut w = col().key(format!("rail:{key}")).w_full().max_w(slot.max_w).items_center();
    if slot.head && slot.moves() {
        // Behind the content, so the row keeps its pointer and its text stays crisp.
        w = w.child(sweep(k, &key));
    }
    // The line and the dot change only with the entry's place on the rail: a long transcript
    // rebuilds none of them on a frame that changes something else.
    let facts = (slot.mark, slot.anchor, slot.join, slot.head, slot.label.is_some(), slot.moves(), k.dark, slot.rhythm.column.to_bits());
    w = w.child(rune::memo(format!("rail:{key}:deco"), facts, || deco(k, &slot)));
    if let Some(label) = slot.label {
        // One line at a fixed height, aligned with the tool-run text and tucked
        // tightly above its run so it reads as the run's heading rather than floating between
        // entries. A phase's one word always fits, and skips the cut's extra text measure.
        let words = text(label.words()).font(k.ty.text_xsmall_medium).color(k.c.text_faint);
        let words = if let Label::Step(full) = label { crate::trunc::end(words, full) } else { words };
        w = w.child(row().key(format!("rail:{key}:phase")).w_full().max_w(slot.rhythm.column).h(LABEL_H).pl(slot.rhythm.tool_run_px).items_end().child(words));
    }
    let w = w.child(entry);
    match slot.motion {
        RailMotion::FreshAnimate => {
            // The entry itself blurs in, 4 pt low, as its line arrives.
            let enter = Transition::blur(motion::ENTRY_BLUR).combined(Transition::offset(0.0, motion::ENTRY_RISE));
            w.transition(enter).transition_motion(Curve::tween(motion::ENTRY_IN, motion::RAIL_EASE), motion::ease_out(motion::ENTRY_IN * motion::EXIT_RATIO))
        }
        RailMotion::FreshReduced => {
            // Reduce Motion: not even the default fade.
            w.transition_motion(Anim::INSTANT, Anim::INSTANT)
        }
        RailMotion::Static => w,
    }
}

/// The entry's line segments and dot, out of flow behind it. It spans the entry and [`REACH`]
/// to each side, from the gap above down; inside, a box as wide as the column and the reach on
/// both sides sits on the centre line, so the rail keeps to the column's edge even beside an
/// entry in the wider data lane.
fn deco(k: &Kit, slot: &Slot) -> El {
    let key = &slot.key;
    let r = slot.rhythm;
    let dot_y = r.entry_gap + slot.anchor.y(r) + if slot.label.is_some() { LABEL_H } else { 0.0 };
    let line = k.c.border_base;
    let x = REACH - INSET;
    let mut b = col().w_full().max_w(r.column + 2.0 * REACH).h_full();
    if slot.join.above() {
        // Into this entry: from the gap above down to the dot, the last part of a new segment.
        let seg = segment(line, x).key(format!("rail:{key}:in")).pin(Some(0.0), Some(0.0), Some(0.0), None).h(dot_y);
        b = b.child(if slot.moves() { draws(seg, motion::RAIL_DRAW / 3.0, motion::RAIL_DRAW * 2.0 / 3.0) } else { seg });
        if slot.label.is_some() {
            // Subtle horizontal tick connecting the vertical rail line to the group label's
            // midline so the phase reads as anchored to the rail rather than floating in the gap.
            let label_y = r.entry_gap + LABEL_H / 2.0;
            let tick = tick_mark(line, x, label_y).key(format!("rail:{key}:tick")).pin(Some(0.0), Some(0.0), Some(0.0), None).h(r.entry_gap + LABEL_H);
            b = b.child(if slot.moves() { draws(tick, motion::DOT_POP, motion::DOT_DELAY) } else { tick });
        }
    }
    if slot.join.below() {
        // On from the dot to the entry's bottom: mounts when the next entry arrives, and draws
        // first, so the whole new segment reads as one line travelling down.
        let seg = segment(line, x).key(format!("rail:{key}:out")).pin(Some(0.0), Some(dot_y), Some(0.0), Some(0.0));
        b = b.child(if slot.moves() { draws(seg, motion::RAIL_DRAW * 2.0 / 3.0, 0.0) } else { seg });
    }
    let ink = match (slot.mark, slot.head) {
        (Mark::Failed, _) => k.c.danger.icon,
        (_, true) => k.c.text_accent,
        (Mark::Waiting, _) => k.c.warning.icon,
        (Mark::Quiet, _) => k.c.text_faint,
    };
    let (dx, dy) = (x - DOT / 2.0, dot_y - DOT / 2.0);
    if slot.head && slot.moves() {
        // The ring sits under the dot and breathes out from it, on its own clock.
        b = b.child(rune::el().key(format!("rail:{key}:ring")).size(DOT, DOT).radius(DOT / 2.0).fill(k.c.text_accent).absolute(dx, dy).looping(LoopSpec::sequence(Sequence::new(motion::HEAD_RING).repeating())));
    }
    let mut d = theme::dot(ink).key(format!("rail:{key}:dot")).absolute(dx, dy);
    if slot.moves() {
        // A new dot pops in as the line reaches it.
        d = d.transition(Transition::scale(motion::DOT_POP_SCALE).allow_small_scale().combined(Transition::opacity())).transition_motion(Curve::tween(motion::DOT_POP, motion::RAIL_EASE), Anim::INSTANT).enter_delay(motion::DOT_DELAY);
    }
    col().key(format!("rail:{key}:deco")).pin(Some(-REACH), Some(-r.entry_gap), Some(-REACH), Some(0.0)).items_center().a11y_hidden().child(b.child(d))
}

/// A vertical line at `x`, as tall as its canvas.
fn segment(color: Color, x: f32) -> El {
    rune::canvas_with(move |size, _| Shape::new().line([x, 0.0], [x, size[1]], LINE, LineCap::Butt, color))
}

/// A short horizontal tick from the rail line at `(x, y)` toward a group label.
fn tick_mark(color: Color, x: f32, y: f32) -> El {
    rune::canvas_with(move |_, _| Shape::new().line([x, y], [x + LABEL_TICK, y], LINE, LineCap::Round, color))
}

/// A segment that draws itself on over `secs`, after `delay`.
fn draws(seg: El, secs: f32, delay: f32) -> El {
    seg.transition(Transition::draw()).transition_motion(Curve::tween(secs, motion::RAIL_EASE), Anim::INSTANT).enter_delay(delay)
}

/// One soft band of light across the head's row, once (a new head key plays it again).
fn sweep(k: &Kit, key: &str) -> El {
    let glow = k.c.text_accent.alpha(if k.dark { 0.10 } else { 0.07 });
    let band = rune::el()
        .key(format!("rail:{key}:sweep"))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .linear_gradient(std::f32::consts::FRAC_PI_2, [(0.0, Color::TRANSPARENT), (0.5, glow), (1.0, Color::TRANSPARENT)])
        .looping(LoopSpec::slide(motion::HEAD_SWEEP, [-1.0, 0.0], [1.0, 0.0]).easing(motion::RAIL_EASE))
        .loop_times(1);
    rune::el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).clip_rounded(k.radius.sm).a11y_hidden().child(band)
}
