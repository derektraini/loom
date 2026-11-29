//! Loom's look: a quiet neutral palette with one indigo accent, derived through `Kit::from_palette`
//! so every kit component follows it in light and dark. Plus the few icons the kit lacks and
//! small shared element builders.

use loom_core::model::ThreadState;
use rune::{Color, El, Icon, col, oklch, row, text};
use rune_kit::{Kit, PaletteSeed};

pub fn kit(dark: bool) -> Kit {
    let seed = if dark {
        PaletteSeed { bg: oklch(0.2, 0.006, 275.0), fg: oklch(0.94, 0.004, 275.0), accent: oklch(0.72, 0.13, 282.0) }
    } else {
        PaletteSeed { bg: oklch(0.988, 0.002, 275.0), fg: oklch(0.24, 0.012, 275.0), accent: oklch(0.52, 0.17, 282.0) }
    };
    let mut k = Kit::from_palette(seed);
    k.radius.md = 7.0;
    k.radius.lg = 10.0;
    k
}

macro_rules! icon {
    ($name:ident, $id:literal, $body:literal) => {
        pub static $name: Icon = Icon { name: $id, view: 16.0, body: $body };
    };
}

icon!(SEND, "loom-send", r#"<path d="M8 12.5V3.5M4 7.5L8 3.5L12 7.5" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(STOP, "loom-stop", r#"<rect x="4.5" y="4.5" width="7" height="7" rx="1.5" fill="currentColor"/>"#);
icon!(GEAR, "loom-gear", r#"<path d="M3 5H13M3 11H13" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/><circle cx="6" cy="5" r="1.6" fill="currentColor"/><circle cx="10.5" cy="11" r="1.6" fill="currentColor"/>"#);
icon!(PLUS, "loom-plus", r#"<path d="M8 3.5V12.5M3.5 8H12.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#);
icon!(BACK, "loom-back", r#"<path d="M9.5 3.5L5 8L9.5 12.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(ARROW, "loom-arrow", r#"<path d="M3.5 8H12.5M8.5 4L12.5 8L8.5 12" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(THREAD, "loom-thread", r#"<path d="M4 3.5V9.5C4 10.6 4.9 11.5 6 11.5H12M4 6.5H9.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" fill="none"/>"#);
icon!(CLOCK, "loom-clock", r#"<circle cx="8" cy="8" r="5" stroke="currentColor" stroke-width="1.2" fill="none"/><path d="M8 5.2V8L10 9.5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" fill="none"/>"#);
icon!(PAUSE, "loom-pause", r#"<path d="M5.5 4V12M10.5 4V12" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
icon!(WARN, "loom-warn", r#"<path d="M8 2.8L14 12.8H2Z" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round" fill="none"/><path d="M8 6.5V9.3" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/><circle cx="8" cy="11" r="0.8" fill="currentColor"/>"#);
icon!(DOTS, "loom-dots", r#"<circle cx="3.5" cy="8" r="1.2" fill="currentColor"/><circle cx="8" cy="8" r="1.2" fill="currentColor"/><circle cx="12.5" cy="8" r="1.2" fill="currentColor"/>"#);
icon!(TRASH, "loom-trash", r#"<path d="M3.5 4.5H12.5M6.5 4.5V3H9.5V4.5M5 4.5L5.5 13H10.5L11 4.5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(REVEAL, "loom-reveal", r#"<path d="M6.5 3.5H3.5V12.5H12.5V9.5M9 3.5H12.5V7M12.5 3.5L7.5 8.5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);

/// The colour that names a thread state everywhere (dot, pill, group header).
pub fn state_color(k: &Kit, st: ThreadState) -> Color {
    match st {
        ThreadState::Working => k.c.text_accent,
        ThreadState::Queued => k.c.text_faint,
        ThreadState::WaitingOnYou => k.c.warning.icon,
        ThreadState::ReadyForReview => k.c.success.icon,
        ThreadState::Landing => k.c.info.icon,
        ThreadState::Idle => k.c.text_muted,
        ThreadState::Resolved => k.c.text_faint,
    }
}

pub fn dot(c: Color) -> El {
    rune::el().size(8.0, 8.0).radius(4.0).fill(c).a11y_hidden()
}

/// A small rounded label: thread state, origin badge, counts.
pub fn pill(k: &Kit, label: impl Into<String>, ink: Color) -> El {
    row().h(20.0).px(8.0).center().radius(10.0).fill(ink.alpha(0.13)).child(text(label).font(k.ty.text_xsmall_medium).color(ink))
}

pub fn muted(k: &Kit, s: impl Into<String>) -> El {
    text(s).font(k.ty.small).color(k.c.text_muted)
}

pub fn faint(k: &Kit, s: impl Into<String>) -> El {
    text(s).font(k.ty.text_xsmall).color(k.c.text_faint)
}

pub fn heading(k: &Kit, s: impl Into<String>) -> El {
    text(s).font(k.ty.body_medium).color(k.c.text_base)
}

/// A bordered card surface.
pub fn card(k: &Kit) -> El {
    col().w_full().radius(k.radius.lg).fill(k.c.layer_01).border(1.0, k.c.border_weak)
}

/// A full-width inline banner (paused, CLI missing, coordinator stuck).
pub fn banner(k: &Kit, ink: Color, message: impl Into<String>, action: Option<El>) -> El {
    let mut r = row()
        .w_full()
        .px(14.0)
        .py(9.0)
        .gap(10.0)
        .center_y()
        .radius(k.radius.md)
        .fill(ink.alpha(0.1))
        .border(1.0, ink.alpha(0.3))
        .role("status")
        .child(rune::icon(&WARN, 16.0).color(ink))
        .child(text(message).font(k.ty.small).color(k.c.text_base).wrap().grow(1.0).shrink());
    if let Some(a) = action {
        r = r.child(a);
    }
    r
}

pub fn age(now: i64, then: i64) -> String {
    loom_core::coordinator::prompt::age(now, then)
}

pub fn tokens(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{:.1}k", n as f64 / 1_000.0),
        _ => format!("{:.2}M", n as f64 / 1_000_000.0),
    }
}

pub fn bytes(n: u64) -> String {
    match n {
        0..=1023 => format!("{n} B"),
        1024..=1_048_575 => format!("{:.1} KB", n as f64 / 1024.0),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}
