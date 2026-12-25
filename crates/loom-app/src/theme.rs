//! Loom's look: Warm Linen neutral planes with an Aizome Indigo ladder for accent marks and
//! translucent hairlines, derived through `Kit::from_palette` so every kit component follows it in
//! light and dark. Plus the few icons the kit lacks, density rhythm tokens (Comfortable default /
//! Compact), and small shared element builders.

use loom_core::model::{Density, DisplayState};
use rune::{Color, El, HelpLook, Icon, TextStyle, col, oklch, row, text};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Kit, PaletteSeed};

/// Bundled faces, all SIL OFL 1.1: Allo Variable (UI & reading, with `opsz`, `wght` and `ROND`
/// axes), Geist Mono (variable upright and italic for code, diffs and terminal), and Geist Serif
/// (named places at 20 pt, fresh home hero at 28 pt, `ELSH 0` Regular).
pub const FONTS: &[&[u8]] = &[
    include_bytes!("../../../assets/fonts/AlloVariable.ttf"),
    include_bytes!("../../../assets/fonts/GeistMono-Variable.ttf"),
    include_bytes!("../../../assets/fonts/GeistMono-Italic-Variable.ttf"),
    include_bytes!("../../../assets/fonts/GeistSerif-Variable.ttf"),
];

/// App font slots: Allo Variable for prose and UI, Geist Mono for code, diffs and figures.
pub const FAMILIES: (&str, &str) = ("Allo Variable", "Geist Mono");
/// Editorial serif family for named places (20 pt) and the fresh-home hero (28 pt).
pub const SERIF_FAMILY: &str = "Geist Serif";
/// Allo roundness: empty string uses Allo Variable's default `ROND 50` (Friendly) on Rune's
/// zero-allocation fast path; `'ROND' 0` (Sharp) tightens 11–12 pt badges and captions.
pub const ALLO_ROND_FRIENDLY: &str = "";
pub const ALLO_ROND_SHARP: &str = "'ROND' 0";
/// Allo OpenType features: disambiguated `I/l/1/0` (`ss02`), literal arrows (`'clig' 0`), and
/// tabular numerals (`'tnum' 1`) on UI and compact slots.
pub const ALLO_PROSE_FEATURES: &str = "'ss02' 1, 'clig' 0";
pub const ALLO_TABULAR_FEATURES: &str = "'tnum' 1, 'ss02' 1, 'clig' 0";
pub const PANE_RADIUS: f32 = 18.0;

/// An 8-bit sRGB colour (a terminal's 256-colour and truecolor cells) as Rune's linear colour.
pub fn srgb8(r: u8, g: u8, b: u8) -> Color {
    let ch = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    Color { r: ch(r), g: ch(g), b: ch(b), a: 1.0 }
}

/// A colour as 8-bit sRGB (the inverse of [`srgb8`]), for what a terminal program asks the pane.
pub fn to_srgb8(c: Color) -> [u8; 3] {
    let ch = |v: f32| {
        let v = v.clamp(0.0, 1.0);
        let e = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
        (e * 255.0).round() as u8
    };
    [ch(c.r), ch(c.g), ch(c.b)]
}

fn srgb(hex: &str) -> Color {
    let h = hex.strip_prefix('#').unwrap_or(hex);
    let ch = |i: usize| {
        let v = h.get(i..i + 2).and_then(|s| u8::from_str_radix(s, 16).ok()).unwrap_or(0) as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    Color { r: ch(0), g: ch(2), b: ch(4), a: 1.0 }
}

/// `style` in Geist Mono (fixed-pitch 600-unit cell, default slashed zero, no coding ligatures),
/// for ids, counts, times and branches. Clears Allo-specific variations and features so `ss02`
/// never triggers Geist Mono's alternate `a`.
pub fn mono(style: TextStyle) -> TextStyle {
    TextStyle { family: rune::Family::Mono, variations: "", features: "", ..style }
}

/// Editorial Geist Serif heading style (`ELSH 0` Regular, weight 400) for named places (20 pt) or
/// the fresh-home hero (28 pt). Clears Allo variations and features so `ss02` never triggers Geist
/// Serif's square-dot stylistic set.
pub fn serif_style(k: &Kit, size: f32, line_height: f32, tracking: f32) -> TextStyle {
    TextStyle {
        size,
        weight: 400.0,
        family: rune::Family::Named(SERIF_FAMILY),
        line_height,
        tracking,
        variations: "",
        features: "",
        optical_size: rune::OpticalSize::FontDefault,
        ..k.ty.body_medium
    }
}

/// Fresh-home hero heading: Geist Serif Regular at 28 pt / 34 pt line.
pub fn hero_heading(k: &Kit, s: impl Into<String>) -> El {
    text(s.into()).font(serif_style(k, 28.0, 34.0, -0.55)).color(k.c.text_base)
}

pub fn kit(dark: bool) -> Kit {
    kit_for(dark, Density::Comfortable)
}

pub fn kit_for(dark: bool, density: Density) -> Kit {
    let r = rhythm(density);
    let bg = if dark { srgb(linen_dark::PAGE) } else { srgb(linen_light::PAGE) };
    let fg = if dark { srgb(linen_dark::INK) } else { srgb(linen_light::INK) };
    let accent = if dark { srgb(indigo::SOFT) } else { srgb(indigo::CORE) };
    let mut k = Kit::from_palette(PaletteSeed { bg, fg, accent });
    if dark {
        dark_pass(&mut k);
    } else {
        light_pass(&mut k);
    }
    primary_pass(&mut k);
    // Soft resting card lift (DESIGN.md: raised shadow vocabulary) + multi-layer macOS 26
    // ambient and key shadows for floating panels and modal dialogs, all neutral.
    k.elevation.raised = if dark {
        vec![
            rune::Shadow { y: 1.0, blur: 2.0, color: Color::BLACK.alpha(0.32), ..rune::Shadow::default() },
            rune::Shadow { y: 0.5, spread: 0.0, blur: 0.0, inset: true, color: Color::WHITE.alpha(0.05), ..rune::Shadow::default() },
        ]
    } else {
        vec![
            rune::Shadow { y: 1.0, blur: 2.0, color: Color::BLACK.alpha(0.06), ..rune::Shadow::default() },
            rune::Shadow { spread: 0.5, color: Color::BLACK.alpha(0.07), ..rune::Shadow::default() },
        ]
    };
    let ring = rune::Shadow { spread: 0.5, color: k.c.border_strong, ..rune::Shadow::default() };
    let (amb, key) = if dark { (0.52, 0.36) } else { (0.14, 0.08) };
    k.elevation.floating = vec![
        rune::Shadow { y: 10.0, blur: 28.0, color: Color::BLACK.alpha(amb), ..rune::Shadow::default() },
        rune::Shadow { y: 3.0, blur: 8.0, color: Color::BLACK.alpha(key), ..rune::Shadow::default() },
        ring,
    ];
    let (amb, key) = if dark { (0.58, 0.42) } else { (0.18, 0.11) };
    k.elevation.overlay = vec![
        rune::Shadow { y: 18.0, blur: 44.0, color: Color::BLACK.alpha(amb), ..rune::Shadow::default() },
        rune::Shadow { y: 5.0, blur: 14.0, color: Color::BLACK.alpha(key), ..rune::Shadow::default() },
        ring,
    ];
    k.radius.md = 8.0;
    k.radius.lg = 12.0;
    // Density body typography: 14.5/23.5 in Comfortable, 14/21 in Compact.
    for st in [&mut k.ty.body, &mut k.ty.body_medium] {
        st.size = r.body_size;
        st.line_height = r.body_lh;
    }
    // Allo Variable axes & OpenType features (Friendly default `ROND 50` on 13–14.5 pt, Sharp
    // `ROND 0` on 11–12 pt; `ss02`, `'clig' 0`, and `'tnum' 1` on UI/compact). Geist Mono stays clean.
    for st in [&mut k.ty.body, &mut k.ty.body_medium] { (st.variations, st.features) = (ALLO_ROND_FRIENDLY, ALLO_PROSE_FEATURES); }
    for st in [&mut k.ty.ui, &mut k.ty.ui_medium, &mut k.ty.ui_compact, &mut k.ty.text_small, &mut k.ty.text_small_medium] { (st.variations, st.features) = (ALLO_ROND_FRIENDLY, ALLO_TABULAR_FEATURES); }
    for st in [&mut k.ty.small, &mut k.ty.small_medium, &mut k.ty.text_xsmall, &mut k.ty.text_xsmall_medium] { (st.variations, st.features) = (ALLO_ROND_SHARP, ALLO_TABULAR_FEATURES); }
    (k.ty.mono.variations, k.ty.mono.features) = ("", "");
    // Motion tokens (see `motion`). The kit's control/overlay/disclosure slots are typed as
    // springs; they get the token durations with zero bounce, which is an ease-out in shape.
    k.motion.control = rune::Spring::new(motion::PRESS, 0.0);
    k.motion.overlay = rune::Spring::new(motion::POPOVER, 0.0);
    k.motion.disclosure = rune::Spring::new(motion::PANEL, 0.0);
    k.motion.press = Some((motion::ease_out(motion::PRESS).into(), motion::ease_out(motion::PRESS).into()));
    k
}

/// Warm Linen dark neutral planes and inks.
pub mod linen_dark {
    pub const FRAME: &str = "#131216";
    pub const PAGE: &str = "#1a191d";
    pub const CARD: &str = "#222126";
    pub const BUBBLE: &str = "#292732";
    pub const LIFTED: &str = "#312f3b";
    pub const LAYER4: &str = "#3a3846";
    pub const INK: &str = "#eceae6";
    pub const MUTED: &str = "#a8a5a0";
    pub const FAINT: &str = "#8c8984";
}

/// Warm Linen light neutral planes and inks.
pub mod linen_light {
    pub const SIDEBAR: &str = "#ece9e2";
    pub const PAGE: &str = "#f7f5f0";
    pub const CARD: &str = "#ffffff";
    pub const BUBBLE: &str = "#ebe8f2";
    pub const LIFTED: &str = "#e3dfd6";
    pub const LAYER4: &str = "#d9d5cb";
    pub const INK: &str = "#232220";
    pub const MUTED: &str = "#5c5953";
    pub const FAINT: &str = "#726f68";
}

/// Cobalt-Indigo ladder: the accent marks on Warm Linen planes (links, focus, selection tint,
/// icon tiles, badges, Submit and Contrast fills).
pub mod indigo {
    /// Deep indigo: ink on the pale dark-theme Contrast fill (`>= 10:1`).
    pub const DEEP: &str = "#181a4a";
    /// Light Contrast fill: distinct cobalt-indigo commit fill on Warm Linen light (`white` ink).
    pub const CONTRAST_LIGHT: &str = "#1e2d8a";
    /// Core cobalt-indigo: light accent ink and focus ring, light Submit fill.
    pub const CORE: &str = "#2c45dc";
    /// Bright cobalt-indigo: dark Submit fill.
    pub const BRIGHT: &str = "#3b50df";
    /// Soft cobalt-indigo: dark accent ink (links, running state, tiles).
    pub const SOFT: &str = "#849eff";
    /// Pale cobalt-indigo: dark Contrast fill and dark focus ring.
    pub const PALE: &str = "#bed0ff";
}

fn apply_surface_ramp(k: &mut Kit, page: Color, deep: Color, layers: [Color; 4], raised: Color) {
    let [l1, l2, l3, l4] = layers;
    let c = &mut k.c;
    c.page = page;
    c.bg_base = page;
    c.bg_deep = deep;
    c.layer_01 = l1;
    c.layer_02 = l2;
    c.layer_03 = l3;
    c.layer_04 = l4;
    c.bg_button_neutral = l1;
    c.surface_weak = l1;
    c.surface_base = l2;
    c.surface_raised = raised;
    c.surface_raised_base = raised;
    c.surface_raised_hover = l3;
    c.surface_disabled = l2;
}

fn apply_ink_ramp(k: &mut Kit, ink: Color, muted: Color, faint: Color) {
    let c = &mut k.c;
    c.text_base = ink;
    c.text_strong = ink;
    c.std_text = ink;
    c.icon_base = ink;
    c.text_muted = muted;
    c.text_weak = muted;
    c.icon_muted = muted;
    c.std_icon = muted;
    c.text_faint = faint;
    c.icon_faint = faint;
    c.icon_weaker = faint;
}

fn apply_semantic_tones(k: &mut Kit, success: [Color; 3], warning: [Color; 3], danger: [Color; 3]) {
    let c = &mut k.c;
    (c.success.fg, c.success.icon, c.success.bg, c.success.border) = (success[0], success[0], success[1], success[2]);
    (c.warning.fg, c.warning.icon, c.warning.bg, c.warning.border) = (warning[0], warning[0], warning[1], warning[2]);
    (c.danger.fg, c.danger.icon, c.danger.bg, c.danger.border) = (danger[0], danger[0], danger[1], danger[2]);
}

/// Warm Linen & Cobalt-Indigo dark theme: warm charcoal planes (`#131216` frame, `#1a191d` page,
/// `#222126` card, `#292732` bubble/raised), `#eceae6` warm linen ink, Cobalt-Indigo accents
/// (`#849eff` soft, `#3b50df` bright), pale indigo Contrast buttons (`#bed0ff` with `#181a4a` ink),
/// and translucent ink seams.
fn dark_pass(k: &mut Kit) {
    let deep = srgb(linen_dark::FRAME);
    let page = srgb(linen_dark::PAGE);
    let l1 = srgb(linen_dark::CARD);
    let l2 = srgb(linen_dark::BUBBLE);
    let l3 = srgb(linen_dark::LIFTED);
    let l4 = srgb(linen_dark::LAYER4);
    let ink = srgb(linen_dark::INK);
    let muted = srgb(linen_dark::MUTED);
    let faint = srgb(linen_dark::FAINT);
    apply_surface_ramp(k, page, deep, [l1, l2, l3, l4], l2);
    apply_ink_ramp(k, ink, muted, faint);
    let c = &mut k.c;
    let deep_indigo = srgb(indigo::DEEP);
    c.bg_contrast = srgb(indigo::PALE);
    c.text_contrast = deep_indigo;
    c.icon_contrast = deep_indigo;
    c.contrast_hover = Color::WHITE.alpha(0.24);
    c.contrast_pressed = deep_indigo.alpha(0.14);
    // Translucent seams blend naturally over every Warm Linen plane.
    c.border_weak = ink.alpha(0.07);
    c.border_muted = ink.alpha(0.12);
    c.border_base = ink.alpha(0.12);
    c.std_border = ink.alpha(0.12);
    c.border_strong = ink.alpha(0.22);
    c.border_focus = srgb(indigo::PALE);
    c.hover = ink.alpha(0.055);
    c.pressed = ink.alpha(0.10);
    // 45% black scrim separates dark dialogs from the page text (DESIGN.md).
    c.scrim = Color::BLACK.alpha(0.45);
    apply_semantic_tones(
        k,
        [srgb("#6ad496"), srgb("#6ad496").alpha(0.15), srgb("#6ad496").alpha(0.32)],
        [srgb("#f0bd52"), srgb("#f0bd52").alpha(0.16), srgb("#f0bd52").alpha(0.34)],
        [srgb("#ff8e92"), srgb("#ff8e92").alpha(0.16), srgb("#ff8e92").alpha(0.34)],
    );
}

/// The primary send action (`Submit`): an indigo fill with white ink so thread Send, Steer and
/// Queue stay distinct from Contrast commit actions (pale indigo in dark, deep indigo in light).
fn primary_pass(k: &mut Kit) {
    let c = &mut k.c;
    c.bg_icon_button_contrast = primary_fill(k.dark);
    c.submit_fg = Color::WHITE;
    c.submit_icon = c.submit_fg;
    c.submit_hover = Color::WHITE.alpha(0.10);
    c.submit_highlight = Color::WHITE.alpha(0.18);
}

/// The primary send button's fill: bright indigo in dark, core indigo in light, so white ink
/// keeps >= 5.9:1 in both themes.
pub fn primary_fill(dark: bool) -> Color {
    if dark { srgb(indigo::BRIGHT) } else { srgb(indigo::CORE) }
}

/// The docked queue rail's fill: halfway (in OKLab L) between the frame and the page.
pub fn rail(k: &Kit) -> Color {
    let [ld, ..] = k.c.bg_deep.to_oklab();
    let [lp, a, b, _] = k.c.bg_base.to_oklab();
    Color::from_oklab([(ld + lp) / 2.0, a, b, 1.0])
}

/// Subtle backdrop scrim for light-mode floating drawers (such as the narrow-window Needs-you
/// panel), separating white foreground cards from the white transcript behind them without the
/// full modal scrim weight.
pub fn float_scrim(k: &Kit) -> Option<Color> {
    (!k.dark).then(|| Color::BLACK.alpha(0.12))
}

/// The fill of a selected row or active focus frame: a low tint of Loom Indigo.
pub fn selected_fill(k: &Kit) -> Color {
    k.c.text_accent.alpha(if k.dark { 0.16 } else { 0.09 })
}

/// Opt-in calibrated editorial Veridian (`oklch(0.74 0.13 158)` dark / `oklch(0.46 0.11 158)`
/// light) scoped strictly to the active 22 pt composer Working/Thinking Strand dot bed when the
/// user opts in under Loom Settings › Advanced. All global chrome, Send buttons, links, and focus
/// rings stay in Loom Indigo.
pub fn veridian_strand(dark: bool) -> Color {
    if dark { oklch(0.74, 0.13, 158.0) } else { oklch(0.46, 0.11, 158.0) }
}

/// The ink of a tool call's status: passed in Ready Green, failed in Failed Red, running in
/// Loom Indigo, interrupted in Waiting Amber.
pub fn tool_ink(k: &Kit, status: loom_core::model::ToolStatus) -> Color {
    use loom_core::model::ToolStatus;
    match status {
        ToolStatus::Error => k.c.danger.icon,
        ToolStatus::Running => k.c.text_accent,
        ToolStatus::Interrupted => k.c.warning.icon,
        ToolStatus::Ok => k.c.success.icon,
    }
}

/// Value Inks (DESIGN.md, Colors > Value inks): the data-typing colours of a log row's values and
/// its `info` level. Like the project marks they are never thread state, and they only appear
/// inside a log card's recessed well, where each keeps WCAG 4.5:1 on [`log_well`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ValueInks {
    /// Strings, ids and labels (`component=PricingTable`).
    pub string: Color,
    /// Numbers, durations, sizes and ratios (`timeout=5923ms`).
    pub number: Color,
    /// Routes, URLs and paths (`route=/api/render`).
    pub path: Color,
    /// The `info` level word.
    pub info: Color,
}

pub fn value_inks(k: &Kit) -> ValueInks {
    if k.dark {
        ValueInks { string: oklch(0.78, 0.12, 150.0), number: oklch(0.77, 0.12, 60.0), path: oklch(0.76, 0.11, 310.0), info: oklch(0.72, 0.1, 250.0) }
    } else {
        ValueInks { string: oklch(0.45, 0.11, 150.0), number: oklch(0.48, 0.13, 50.0), path: oklch(0.39, 0.16, 310.0), info: oklch(0.46, 0.12, 250.0) }
    }
}

/// The recessed well a log card's filter bar and rows sit in: one tonal step on the far side of
/// the card from the raised layers, the frame (`bg_deep`) in dark and the surface step (`layer_02`)
/// in light, so the well reads inset in both themes.
pub fn log_well(k: &Kit) -> Color {
    if k.dark { k.c.bg_deep } else { k.c.layer_02 }
}

/// Faint Ink on the recessed well (timestamps, keys, separators, counts).
pub fn log_faint(k: &Kit) -> Color {
    if k.dark { k.c.text_faint } else { k.c.text_faint.mix(k.c.text_muted, 0.25) }
}

/// A log row's severity ink: Waiting Amber for warn, Failed Red for error, none for info (its
/// level word takes [`ValueInks::info`] and its gutter stays empty).
pub fn severity_ink(k: &Kit, level: loom_core::logstream::LogLevel) -> Option<Color> {
    use loom_core::logstream::LogLevel;
    match level {
        LogLevel::Info => None,
        LogLevel::Warn => Some(k.c.warning.icon),
        LogLevel::Error => Some(k.c.danger.icon),
    }
}

/// The hairline between two turns of a conversation: drawn above every user message but the
/// first, so each ask and its answer read as one block. No margin: the transcripts are
/// virtualized lists, which draw their rows by height and gap alone, so a margin would put every
/// layout read under it (such as the selection boxes the Cite chip sits on) out of step with
/// what is drawn. In Comfortable density, asymmetric top/bottom padding inside the row yields
/// ~28 pt of total turn separation (`10 + 6 + 1 + 1 + 10 = 28 pt`) with zero row margins.
pub fn turn_rule_for(k: &Kit, r: Rhythm, key: String) -> El {
    if r.turn_rule_pt == 0.0 && r.turn_rule_pb == 0.0 {
        return rune::el().key(key).w_full().max_w(r.column).h(1.0).fill(k.c.border_weak).a11y_hidden();
    }
    col()
        .key(key)
        .w_full()
        .max_w(r.column)
        .pt(r.turn_rule_pt)
        .pb(r.turn_rule_pb)
        .a11y_hidden()
        .child(rune::el().w_full().h(1.0).fill(k.c.border_weak))
}

pub fn turn_rule(k: &Kit, key: String) -> El {
    turn_rule_for(k, COMFORTABLE, key)
}

/// The bottom terminal pane (DESIGN.md, Layout > Terminal pane).
///
/// The grid is Geist Mono 12 pt on a 16 pt cell; columns are as wide as the font's `0`.
pub const TERM_FONT: f32 = 12.0;
pub const TERM_CELL_H: f32 = 16.0;
/// Grid padding: 10 pt at the sides, 6 pt above the first row.
pub const TERM_PAD_X: f32 = 10.0;
pub const TERM_PAD_TOP: f32 = 6.0;
/// The pane's one-row header.
pub const TERM_HEADER: f32 = 32.0;
/// Pane heights, header included: default, minimum, and the drag height under which a release
/// closes the pane. The page above always keeps `TERM_PAGE_KEEP` (composer and last turn).
pub const TERM_HEIGHT: f32 = 280.0;
pub const TERM_MIN: f32 = 120.0;
pub const TERM_CLOSE_BELOW: f32 = 80.0;
pub const TERM_PAGE_KEEP: f32 = 220.0;
/// The gap between the centre page and the pane.
pub const TERM_GAP: f32 = 8.0;

/// The grid's text style.
pub fn term_style() -> TextStyle {
    mono(TextStyle::new(TERM_FONT, 400.0).lh(TERM_CELL_H))
}

/// The terminal's colours: Ink on the pane plane, the 16 ANSI slots mapped onto Loom's value and
/// state inks (bright is one ladder step), the selection tint and the Focus Indigo cursor. Every
/// ANSI slot keeps 4.5:1 on the plane in both themes
/// (`the_terminal_palette_meets_contrast_in_both_themes`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TermPalette {
    pub fg: Color,
    pub bg: Color,
    pub ansi: [Color; 16],
    pub selection: Color,
    pub cursor: Color,
    /// The glyph under a focused block cursor.
    pub cursor_text: Color,
}

pub fn terminal_palette(k: &Kit) -> TermPalette {
    let ansi = if k.dark {
        [
            oklch(0.64, 0.01, 265.0),  // black: Faint-step grey, so it still reads
            srgb("#ff8e92"),           // red: Failed
            srgb("#6ad496"),           // green: Ready
            srgb("#f0bd52"),           // yellow: Waiting
            oklch(0.72, 0.1, 250.0),   // blue: Value Info
            oklch(0.76, 0.11, 310.0),  // magenta: Value Path
            oklch(0.78, 0.09, 200.0),  // cyan
            oklch(0.78, 0.008, 265.0), // white: Muted
            oklch(0.7, 0.01, 265.0),   // bright black
            oklch(0.8, 0.12, 20.0),    // bright red
            oklch(0.85, 0.13, 150.0),  // bright green
            oklch(0.88, 0.12, 85.0),   // bright yellow
            oklch(0.8, 0.1, 250.0),    // bright blue
            oklch(0.83, 0.1, 310.0),   // bright magenta
            oklch(0.86, 0.08, 200.0),  // bright cyan
            srgb(linen_dark::INK),     // bright white: Ink
        ]
    } else {
        [
            srgb(linen_light::INK),    // black: Ink
            srgb("#a62b33"),           // red: Failed
            srgb("#126a3d"),           // green: Ready
            srgb("#8d5200"),           // yellow: Waiting
            oklch(0.46, 0.12, 250.0),  // blue: Value Info
            oklch(0.47, 0.15, 310.0),  // magenta: Value Path
            oklch(0.47, 0.08, 200.0),  // cyan
            oklch(0.5, 0.01, 265.0),   // white: Faint-step grey, so it still reads
            oklch(0.42, 0.01, 265.0),  // bright black
            oklch(0.45, 0.17, 25.0),   // bright red
            oklch(0.42, 0.12, 150.0),  // bright green
            oklch(0.47, 0.12, 65.0),   // bright yellow
            oklch(0.4, 0.14, 255.0),   // bright blue
            oklch(0.42, 0.17, 310.0),  // bright magenta
            oklch(0.42, 0.08, 200.0),  // bright cyan
            oklch(0.36, 0.01, 265.0),  // bright white: Muted step
        ]
    };
    // The terminal's plane is the docked rail's tone, a recessed tool plane beside the page.
    let bg = rail(k);
    TermPalette { fg: k.c.text_base, bg, ansi, selection: selected_fill(k), cursor: k.c.border_focus, cursor_text: bg }
}

/// Warm Linen & Cobalt-Indigo light theme: warm paper planes (`#ece9e2` sidebar, `#f7f5f0` page,
/// `#ffffff` card, `#ebe8f2` indigo-tinted bubble/well), `#232220` warm charcoal ink, `#2c45dc`
/// Cobalt-Indigo accent, `#1e2d8a` Contrast buttons (with white ink), and translucent ink seams.
fn light_pass(k: &mut Kit) {
    let deep = srgb(linen_light::SIDEBAR);
    let page = srgb(linen_light::PAGE);
    let l1 = srgb(linen_light::CARD);
    let l2 = srgb(linen_light::BUBBLE);
    let l3 = srgb(linen_light::LIFTED);
    let l4 = srgb(linen_light::LAYER4);
    let ink = srgb(linen_light::INK);
    let muted = srgb(linen_light::MUTED);
    let faint = srgb(linen_light::FAINT);
    apply_surface_ramp(k, page, deep, [l1, l2, l3, l4], l1);
    apply_ink_ramp(k, ink, muted, faint);
    let c = &mut k.c;
    c.bg_contrast = srgb(indigo::CONTRAST_LIGHT);
    c.text_contrast = Color::WHITE;
    c.icon_contrast = Color::WHITE;
    // Translucent seams blend naturally over every Warm Linen plane.
    c.border_weak = ink.alpha(0.08);
    c.border_muted = ink.alpha(0.13);
    c.border_base = ink.alpha(0.13);
    c.std_border = ink.alpha(0.13);
    c.border_strong = ink.alpha(0.24);
    c.border_focus = srgb(indigo::CORE);
    c.hover = ink.alpha(0.045);
    c.pressed = ink.alpha(0.08);
    // 28% black scrim lifts light modal overlays cleanly off the page (DESIGN.md).
    c.scrim = Color::BLACK.alpha(0.28);
    // Solid white switch knob matches NSSwitch in light, on and off.
    c.knob = Color::WHITE;
    c.knob_on = Color::WHITE;
    apply_semantic_tones(
        k,
        [srgb("#126a3d"), srgb("#d9f0e4"), srgb("#126a3d").alpha(0.28)],
        [srgb("#8d5200"), srgb("#f6ecd3"), srgb("#8d5200").alpha(0.28)],
        [srgb("#a62b33"), srgb("#f6dde0"), srgb("#a62b33").alpha(0.28)],
    );
    k.metrics.switch_look = Some(rune_kit::SwitchLook { knob_depth: false, ..rune_kit::SwitchLook::kit(k) });
}

/// Kit tokens for [`rune_kit::SegmentedControl`].
///
/// Rune's `SegmentedControl` paints its groove track with `layer_01` and its active segment thumb
/// with `bg_base`. Both themes remap those slots so the active thumb lifts softly above a recessed
/// groove instead of inverting into a dark hole or grey cutout:
/// - Dark: recessed `bg_deep` (`#131216`) groove, lifted `layer_02` (`#292732`) thumb, subtle
///   `border_weak` seams (no harsh `border_strong` cage).
/// - Light: recessed `layer_02` groove, lifted `layer_01` (`#ffffff`) thumb, `border_weak` /
///   `border_muted` seams.
pub fn segmented_kit(k: &Kit) -> Kit {
    let mut sk = k.clone();
    if k.dark {
        sk.c.layer_01 = k.c.bg_deep;
        sk.c.bg_base = k.c.layer_02;
        sk.c.border_base = k.c.border_weak;
        sk.c.border_strong = k.c.border_weak;
    } else {
        sk.c.layer_01 = k.c.layer_02;
        sk.c.bg_base = k.c.layer_01;
        sk.c.border_base = k.c.border_weak;
        sk.c.border_strong = k.c.border_muted;
    }
    sk
}

/// Loom's motion tokens. Ease-out for entrances, ease-in-out for movement on screen, linear only
/// for constant motion, never ease-in. Nothing in the UI runs past 300 ms except the launch
/// mark, the first-project moment and a completion's band.
///
/// Frequency budget: keyboard-initiated actions and thread switching are instant
/// (`Tx::instant`); hover is the runtime's near-instant default; cards, chips, toasts and state
/// changes get [`motion::appear`]. Everything re-triggerable is state-driven (presence, the dither
/// field), so it retargets mid-flight. Springs are left to drags (the kit's pane resize).
pub mod motion {
    use rune::{Curve, Easing, El, Transition};

    /// `cubic-bezier(0.23, 1, 0.32, 1)`: entrances and exits.
    pub const EASE_OUT: Easing = Easing::cubic(0.23, 1.0, 0.32, 1.0);

    /// Press feedback: 100-160 ms.
    pub const PRESS: f32 = 0.12;
    /// Popovers, cards, chips: 125-200 ms.
    pub const POPOVER: f32 = 0.16;
    pub const CARD: f32 = 0.18;
    /// Panels: 200-300 ms.
    pub const PANEL: f32 = 0.24;
    /// Exits run about 20% faster than entrances.
    pub const EXIT_RATIO: f32 = 0.8;
    /// Pressable elements shrink to this while held.
    pub const PRESS_SCALE: f32 = 0.97;
    /// Entrances start from this scale and zero opacity; never from nothing.
    pub const ENTER_SCALE: f32 = 0.95;
    /// The launch letter-mark's whole fade (under 300 ms).
    pub const LAUNCH: f64 = 0.28;
    /// The first project's name materialising: one of the two delight moments. Capped at half
    /// a second (critique: 900 ms of watching a label appear is a loading screen).
    pub const MATERIALIZE: f64 = 0.5;
    /// A tooltip waits this long under a resting pointer before it shows.
    pub const HELP_DELAY: f64 = 0.45;
    /// For this long after one tooltip hides, the next one shows at once (moving along a row of
    /// icon buttons reads each label without waiting again).
    pub const HELP_SKIP: f64 = 0.6;

    /// The activity rail in a thread's transcript (DESIGN.md, Activity rail), on the curve the
    /// AffectUI Agent Activity Log uses: `cubic-bezier(0.32, 0.72, 0.24, 1)`.
    pub const RAIL_EASE: Easing = Easing::cubic(0.32, 0.72, 0.24, 1.0);
    /// A new rail segment draws itself down to the new entry's dot.
    pub const RAIL_DRAW: f32 = 0.36;
    /// The new dot pops in as the line reaches it: 160 ms, held 288 ms.
    pub const DOT_POP: f32 = 0.16;
    pub const DOT_DELAY: f32 = 0.288;
    /// The dot's pop starts from this scale (AffectUI's 0.3; Rune floors a small scale at 0.5).
    pub const DOT_POP_SCALE: f32 = 0.5;
    /// A new entry blurs in: 240 ms, from a 4 pt blur, 4 pt low.
    pub const ENTRY_IN: f32 = 0.24;
    pub const ENTRY_BLUR: f32 = 4.0;
    pub const ENTRY_RISE: f32 = 4.0;
    /// The head entry's ring: 1.4 s ease-out, scale 1 to 2.6, opacity 0.35 to 0, looping.
    pub const HEAD_PULSE: f64 = 1.4;
    pub const HEAD_RING: &[rune::Beat] = &[
        rune::Beat::new(0.0).scale(1.0).opacity(0.35),
        rune::Beat::new(HEAD_PULSE).scale(2.6).opacity(0.0).easing(EASE_OUT),
    ];
    /// One light sweep over the head entry's row when it becomes the head: 560 ms, once.
    pub const HEAD_SWEEP: f64 = 0.56;

    pub const fn ease_out(duration: f32) -> Curve {
        Curve::tween(duration, EASE_OUT)
    }

    /// The standard entrance for a card, chip or segment: scale 0.95 + opacity 0 up to rest,
    /// and out again a little faster. Under Reduce Motion Rune reduces it to a short crossfade.
    pub fn appear(e: El, duration: f32) -> El {
        e.transition(Transition::scale(ENTER_SCALE).combined(Transition::opacity())).transition_motion(ease_out(duration), ease_out(duration * EXIT_RATIO))
    }

    /// Press feedback for anything pressable: scale to 0.97, transform only.
    pub fn press(e: El) -> El {
        e.press_scale(PRESS_SCALE).press_motion(ease_out(PRESS), ease_out(PRESS))
    }

    /// Staggered entrance delay for the `i`-th row of a group (30-80 ms apart, never uniform,
    /// capped so a long list never holds back input).
    pub fn stagger(i: usize) -> f32 {
        const STEPS: [f32; 6] = [0.0, 0.04, 0.075, 0.125, 0.16, 0.21];
        STEPS[i.min(STEPS.len() - 1)]
    }
}

macro_rules! icon {
    ($name:ident, $id:literal, $body:literal) => {
        pub static $name: Icon = Icon { name: $id, view: 16.0, body: $body };
    };
}

icon!(SEND, "loom-send", r#"<path d="M8 12.5V3.5M4 7.5L8 3.5L12 7.5" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(STOP, "loom-stop", r#"<rect x="4" y="4" width="8" height="8" rx="1.75" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round" fill="none"/>"#);
icon!(GEAR, "loom-gear", r#"<circle cx="8" cy="8" r="2.2" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M8 2.2V3.6M8 12.4V13.8M2.2 8H3.6M12.4 8H13.8M3.9 3.9L4.9 4.9M11.1 11.1L12.1 12.1M12.1 3.9L11.1 4.9M4.9 11.1L3.9 12.1" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/><circle cx="8" cy="8" r="4.6" stroke="currentColor" stroke-width="1.2" fill="none"/>"#);
icon!(SLIDERS, "loom-sliders", r#"<path d="M3 5H13M3 11H13" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/><circle cx="6" cy="5" r="1.6" fill="currentColor"/><circle cx="10.5" cy="11" r="1.6" fill="currentColor"/>"#);
// Two arcs turning back on themselves: Loom Dev's Rebuild & Relaunch.
icon!(REBUILD, "loom-rebuild", r#"<path d="M12.5 6.5A4.75 4.75 0 0 0 3.6 6M3.5 9.5A4.75 4.75 0 0 0 12.4 10" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" fill="none"/><path d="M3.25 3.25V6.25H6.25M12.75 12.75V9.75H9.75" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(PLUS, "loom-plus", r#"<path d="M8 3.5V12.5M3.5 8H12.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#);
icon!(BACK, "loom-back", r#"<path d="M9.5 3.5L5 8L9.5 12.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(BACK_ARROW, "loom-back-arrow", r#"<path d="M12.5 8H3.5M7.5 4L3.5 8L7.5 12" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
// The coordinator: one hub, the place every thread is woven from.
icon!(HUB, "loom-hub", r#"<circle cx="8" cy="8" r="2" fill="currentColor"/><circle cx="8" cy="8" r="5.25" stroke="currentColor" stroke-width="1.2" fill="none"/>"#);
icon!(BRANCH, "loom-branch", r#"<circle cx="5" cy="4" r="1.4" stroke="currentColor" stroke-width="1.2" fill="none"/><circle cx="5" cy="12" r="1.4" stroke="currentColor" stroke-width="1.2" fill="none"/><circle cx="11" cy="6" r="1.4" stroke="currentColor" stroke-width="1.2" fill="none"/><path d="M5 5.4V10.6M11 7.4C11 9.5 9 9.5 5.6 10.8" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" fill="none"/>"#);
icon!(CHEVRON, "loom-chevron", r#"<path d="M6.5 3.5L11 8L6.5 12.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
// The same chevron turned down: an open disclosure (a plan section).
icon!(CHEVRON_DOWN, "loom-chevron-down", r#"<path d="M3.5 6.5L8 11L12.5 6.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(ARROW, "loom-arrow", r#"<path d="M3.5 8H12.5M8.5 4L12.5 8L8.5 12" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(ARROW_DOWN, "loom-arrow-down", r#"<path d="M8 3.5V12.5M4 8.5L8 12.5L12 8.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(THREAD, "loom-thread", r#"<path d="M4 3.5V9.5C4 10.6 4.9 11.5 6 11.5H12M4 6.5H9.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" fill="none"/>"#);
icon!(CLOCK, "loom-clock", r#"<circle cx="8" cy="8" r="5" stroke="currentColor" stroke-width="1.2" fill="none"/><path d="M8 5.2V8L10 9.5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" fill="none"/>"#);
icon!(PAUSE, "loom-pause", r#"<path d="M5.5 4V12M10.5 4V12" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
icon!(PLAY, "loom-play", r#"<path d="M5.5 3.9V12.1C5.5 12.6 6 12.9 6.4 12.6L12.3 8.5C12.7 8.2 12.7 7.8 12.3 7.5L6.4 3.4C6 3.1 5.5 3.4 5.5 3.9Z" fill="currentColor"/>"#);
icon!(STAGE, "loom-stage", r#"<path d="M4.25 4.2V11.8L9.75 8Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" fill="none"/><path d="M11.75 4.2V11.8" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#);
icon!(WARN, "loom-warn", r#"<path d="M8 2.8L14 12.8H2Z" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round" fill="none"/><path d="M8 6.5V9.3" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/><circle cx="8" cy="11" r="0.8" fill="currentColor"/>"#);
icon!(DOTS, "loom-dots", r#"<circle cx="3.5" cy="8" r="1.2" fill="currentColor"/><circle cx="8" cy="8" r="1.2" fill="currentColor"/><circle cx="12.5" cy="8" r="1.2" fill="currentColor"/>"#);
icon!(TRASH, "loom-trash", r#"<path d="M3.5 4.5H12.5M6.5 4.5V3H9.5V4.5M5 4.5L5.5 13H10.5L11 4.5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
// Quiet reports metadata badge: bell with a diagonal slash.
icon!(BELL_SLASH, "loom-bell-slash", r#"<path d="M6.2 4.1A3.2 3.2 0 0 1 11.2 6.8V9.5L12.3 11H10.8M4.8 7.5V9.5L3.7 11H9M6.7 12.6A1.5 1.5 0 0 0 9.3 12.6M2.8 2.8L13.2 13.2" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(REVEAL, "loom-reveal", r#"<path d="M6.5 3.5H3.5V12.5H12.5V9.5M9 3.5H12.5V7M12.5 3.5L7.5 8.5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
// A page with its corner folded: the kind tile of a file that is not a picture (the Files tab),
// like Finder's generic document. Drawn for the 28 pt tile, where the 0.75 stroke is 1.3 pt; the
// page's lower half is left clear for the extension (`kind_label`).
icon!(DOCUMENT, "loom-document", r#"<path d="M3.75 1H9.75L13.5 4.75V13.75C13.5 14.44 12.94 15 12.25 15H3.75C3.06 15 2.5 14.44 2.5 13.75V2.25C2.5 1.56 3.06 1 3.75 1Z" fill="currentColor" fill-opacity="0.08" stroke="currentColor" stroke-width="0.75" stroke-linejoin="round"/><path d="M9.75 1V3.75C9.75 4.3 10.2 4.75 10.75 4.75H13.5" stroke="currentColor" stroke-width="0.75" stroke-linejoin="round" fill="none"/>"#);
// T2.3: a note on agent prose (a speech bubble with a line of text).
icon!(ANNOTATE, "loom-annotate", r#"<path d="M3.5 4.5C3.5 3.9 3.9 3.5 4.5 3.5H11.5C12.1 3.5 12.5 3.9 12.5 4.5V9.5C12.5 10.1 12.1 10.5 11.5 10.5H7L4.5 12.5V10.5C3.9 10.5 3.5 10.1 3.5 9.5Z" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round" fill="none"/><path d="M6 7H10" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/>"#);
// Opening quotation marks: the floating Cite chip over a text selection.
icon!(QUOTE, "loom-quote", r#"<path d="M3.6 10.4C3.6 7.7 4.6 5.8 6.6 4.6M9.1 10.4C9.1 7.7 10.1 5.8 12.1 4.6" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" fill="none"/><circle cx="5.3" cy="10.3" r="1.75" fill="currentColor"/><circle cx="10.8" cy="10.3" r="1.75" fill="currentColor"/>"#);
// A question, asked of you (how Loom works: it asks when a thread needs you).
icon!(ASK, "loom-ask", r#"<circle cx="8" cy="8" r="5.5" stroke="currentColor" stroke-width="1.2" fill="none"/><path d="M6.5 6.6C6.5 5.8 7.2 5.2 8 5.2C8.8 5.2 9.5 5.8 9.5 6.6C9.5 7.4 8.6 7.7 8.1 8.3V8.8" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/><circle cx="8" cy="10.8" r="0.75" fill="currentColor"/>"#);
// A step's state (plan and thread rails, safeguard rows) and an open checkbox.
// An icon is tinted as one shape, so a mark on a filled shape is cut OUT of it (one path, even-odd
// fill: the outline of the mark is a hole), never painted white on top, where it would vanish.
// The filled shapes match the outer edge of their outline siblings (the 5.6 ring, the 2.4 box).
icon!(STEP_DONE, "loom-step-done", r#"<path fill-rule="evenodd" fill="currentColor" d="M8 2.4A5.6 5.6 0 1 1 8 13.6A5.6 5.6 0 1 1 8 2.4ZM5.08 8.74L6.73 10.34A0.75 0.75 0 0 0 7.8 10.31L10.95 6.91A0.75 0.75 0 0 0 9.85 5.89L7.22 8.73L6.12 7.66A0.75 0.75 0 0 0 5.08 8.74Z"/>"#);
icon!(STEP_FAILED, "loom-step-failed", r#"<path fill-rule="evenodd" fill="currentColor" d="M8 2.4A5.6 5.6 0 1 1 8 13.6A5.6 5.6 0 1 1 8 2.4ZM6.3 10.76L8 9.06L9.7 10.76L10.76 9.7L9.06 8L10.76 6.3L9.7 5.24L8 6.94L6.3 5.24L5.24 6.3L6.94 8L5.24 9.7Z"/>"#);
icon!(STEP_PENDING, "loom-step-pending", r#"<circle cx="8" cy="8" r="5" stroke="currentColor" stroke-width="1.2" fill="none"/>"#);
icon!(STEP_ACTIVE, "loom-step-active", r#"<circle cx="8" cy="8" r="5" stroke="currentColor" stroke-width="1.2" fill="none"/><circle cx="8" cy="8" r="2.2" fill="currentColor"/>"#);
icon!(BOX_OPEN, "loom-box-open", r#"<rect x="3" y="3" width="10" height="10" rx="2.2" stroke="currentColor" stroke-width="1.2" fill="none"/>"#);
icon!(LOCK, "loom-lock", r#"<rect x="3.5" y="7.2" width="9" height="6.2" rx="1.6" stroke="currentColor" stroke-width="1.35" fill="none"/><path d="M5.5 7.2V5.4a2.5 2.5 0 0 1 5 0v1.8" stroke="currentColor" stroke-width="1.35" fill="none"/>"#);
icon!(USER, "loom-user", r#"<circle cx="8" cy="5.5" r="2.4" stroke="currentColor" stroke-width="1.35" fill="none"/><path d="M3.5 13c.7-2.2 2.3-3.2 4.5-3.2s3.8 1 4.5 3.2" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" fill="none"/>"#);
// The sidebar: a pushpin (pin a project to the top; filled once pinned), the filter field's
// narrowing lines, and the Sort button's two opposed arrows.
icon!(PIN, "loom-pin", r#"<path d="M5.75 2.75H10.25M6.75 2.75V6.5L4.5 9.25H11.5L9.25 6.5V2.75M8 9.25V13.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(PIN_FILLED, "loom-pin-filled", r#"<path d="M6.1 2.1H9.9A0.65 0.65 0 0 1 9.9 3.4H9.9V6.27L12 8.84A0.65 0.65 0 0 1 11.5 9.9H8.65V13.5A0.65 0.65 0 0 1 7.35 13.5V9.9H4.5A0.65 0.65 0 0 1 4 8.84L6.1 6.27V3.4A0.65 0.65 0 0 1 6.1 2.1Z" fill="currentColor"/>"#);
icon!(FILTER, "loom-filter", r#"<path d="M3 4.5H13M5 8H11M7 11.5H9" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#);
// Two links of a chain: a land-order hold ("After Login form").
icon!(CHAIN, "loom-chain", r#"<path d="M6.3 9.7L9.7 6.3M7.2 4.8L8.5 3.5A2.9 2.9 0 0 1 12.5 7.5L11.2 8.8M8.8 11.2L7.5 12.5A2.9 2.9 0 0 1 3.5 8.5L4.8 7.2" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(SORT, "loom-sort", r#"<path d="M5.5 12.5V3.5M3 6L5.5 3.5L8 6M10.5 3.5V12.5M8 10L10.5 12.5L13 10" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(CHECK, "loom-check", r#"<path d="M3.5 8.4L6.3 11.2L12.5 4.8" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(SHIELD, "loom-shield", r#"<path d="M8 1.8L13.4 3.6V7.4C13.4 10.7 11.1 13.1 8 14.2C4.9 13.1 2.6 10.7 2.6 7.4V3.6L8 1.8Z" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round" fill="none"/>"#);
icon!(MINUS, "loom-minus", r#"<path d="M3.5 8H12.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#);
// The bottom terminal pane (toolbar button, View › Terminal, palette): a prompt chevron and a
// cursor bar in a rounded window. CLEAR empties its screen (a window and a sweep).
icon!(CLEAR, "loom-clear", r#"<rect x="2.25" y="3" width="11.5" height="10" rx="2.25" stroke="currentColor" stroke-width="1.2" fill="none"/><path d="M6 10.5L10 5.5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" fill="none"/>"#);
icon!(TERMINAL, "loom-terminal", r#"<rect x="2.25" y="3" width="11.5" height="10" rx="2.25" stroke="currentColor" stroke-width="1.2" fill="none"/><path d="M5 6.4L6.9 8.1L5 9.8M8.4 9.9H11" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(FOLDER, "loom-folder", r#"<path d="M2.5 4.5A1.5 1.5 0 0 1 4 3H6.4L7.8 4.5H12A1.5 1.5 0 0 1 13.5 6V11.5A1.5 1.5 0 0 1 12 13H4A1.5 1.5 0 0 1 2.5 11.5Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" fill="none"/>"#);
icon!(WIFI_OFF, "loom-wifi-off", r#"<path d="M2.5 2.5L13.5 13.5M5.5 10.2A3.8 3.8 0 0 1 10.5 10.2M3 7.5A7.2 7.2 0 0 1 7 5.9" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" fill="none"/><circle cx="8" cy="12.5" r="0.85" fill="currentColor"/>"#);
icon!(EDIT, "loom-edit", r#"<path d="M10.2 3.3L12.7 5.8L6 12.5L3.2 12.8L3.5 10Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" fill="none"/>"#);
// Proactive Ideas light bulb (16x16 duotone geometric): idle silhouette + lit-ray active variant.
icon!(LIGHTBULB, "loom-lightbulb", r#"<path d="M5.6 10.2C4.3 9.3 3.6 7.9 3.6 6.4A4.4 4.4 0 1 1 12.4 6.4C12.4 7.9 11.7 9.3 10.4 10.2L10 11.2H6Z" fill="currentColor" fill-opacity="0.14" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round"/><path d="M6.2 12.8H9.8M6.9 14.2H9.1" stroke="currentColor" stroke-width="1.25" stroke-linecap="round"/>"#);
icon!(LIGHTBULB_LIT, "loom-lightbulb-lit", r#"<path d="M5.9 10.8C4.8 10 4.2 8.8 4.2 7.5A3.8 3.8 0 1 1 11.8 7.5C11.8 8.8 11.2 10 10.1 10.8L9.8 11.7H6.2Z" fill="currentColor" fill-opacity="0.22" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round"/><path d="M6.4 13.1H9.6M7 14.4H9M8 1.3V2.3M3.2 3.2L4 4M12.8 3.2L12 4M1.5 7.4H2.5M13.5 7.4H14.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round"/>"#);
// Prompt improvement ("Depth Slip"): clean 4-point sparkle + companion star.
icon!(IMPROVE, "loom-improve", r#"<path d="M7.5 1.8L8.9 5.6L12.7 7L8.9 8.4L7.5 12.2L6.1 8.4L2.3 7L6.1 5.6Z" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" fill="none"/><path d="M12.6 10.6L13.1 12.1L14.6 12.6L13.1 13.1L12.6 14.6L12.1 13.1L10.6 12.6L12.1 12.1Z" fill="currentColor"/>"#);
// Compact usage bars icon for the Coordinator usage trigger when footer space is tight.
icon!(USAGE_BARS, "loom-usage-bars", r#"<path d="M3.5 12.5V8.5M8 12.5V3.5M12.5 12.5V6" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#);
// Cross-project Coordinator messaging (opposed horizontal arrows ⇄).
icon!(EXCHANGE, "loom-exchange", r#"<path d="M3 5.5H13M10.5 3L13 5.5L10.5 8M13 10.5H3M5.5 8L3 10.5L5.5 13" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);

/// The house tooltip, set once for the window (`Cx::help_look` in `view::view`): the raised
/// layer with a hairline edge, small type, a short delay and then instant along a row, fading
/// in with the popover token from the entrance scale (out a little faster).
pub fn help_look(k: &Kit) -> HelpLook {
    use motion::*;
    HelpLook::system(k.dark)
        .fill(k.c.surface_raised)
        .ink(k.c.text_base)
        .ring(1.0, k.alpha(k.c.std_border, 0.5))
        .radius(k.radius.md)
        .padding(8.0, 5.0)
        .font(k.ty.text_xsmall)
        .delay(HELP_DELAY)
        .skip_delay(HELP_SKIP)
        .on_focus(true)
        .fade(POPOVER as f64, (POPOVER * EXIT_RATIO) as f64, ENTER_SCALE)
}

/// The one way to make an icon-only button: its label is both its accessible name and its
/// tooltip, so no icon is ever guesswork. Chain what the button does and `.build()` it (press
/// feedback included). `scripts/check_tooltips.py` fails on an `IconButton::new(` anywhere else.
pub fn icon_button<'k>(k: &'k Kit, icon: &'static Icon, label: impl Into<String>) -> IconBtn<'k> {
    let label = label.into();
    IconBtn { k, b: IconButton::new(icon).variant(IconButtonVariant::GhostMuted).label(label.clone()).help(label) }
}

/// Accessible square hit target for row-level icon buttons (32 × 32 pt, keeping the 16 pt glyph
/// and `k.radius.md` corners so row density and 40 pt strips stay intact).
pub const ROW_ICON_HIT: f32 = 32.0;

/// An icon-only button on its way to being built (see [`icon_button`]).
pub struct IconBtn<'k> {
    k: &'k Kit,
    b: IconButton,
}

impl IconBtn<'_> {
    pub fn variant(mut self, v: IconButtonVariant) -> Self {
        self.b = self.b.variant(v);
        self
    }
    pub fn control_size(mut self, s: ControlSize) -> Self {
        self.b = self.b.control_size(s);
        self
    }
    pub fn side(mut self, px: f32) -> Self {
        self.b = self.b.side(px);
        self
    }
    /// Comfortable 32 × 32 pt hit target for row-level icon buttons (Fitts's law).
    pub fn row(self) -> Self {
        self.side(ROW_ICON_HIT)
    }
    pub fn small(self) -> Self {
        self.control_size(ControlSize::Small)
    }
    pub fn disabled(mut self, d: bool) -> Self {
        self.b = self.b.disabled(d);
        self
    }
    pub fn expanded(mut self, on: bool) -> Self {
        self.b = self.b.expanded(on);
        self
    }
    /// A tooltip that says more than the label (a shortcut, say). The label stays the name.
    pub fn help(mut self, text: impl Into<String>) -> Self {
        self.b = self.b.help(text);
        self
    }
    pub fn on_press<M>(mut self, handler: impl rune::IntoPressHandler<M>) -> Self {
        self.b = self.b.on_press(handler);
        self
    }
    pub fn build(self) -> El {
        self.b.build(self.k).press_scale(motion::PRESS_SCALE)
    }
}

/// The colour that names a thread state everywhere (dot, pill, group header), and the only
/// place a state gets one. Five colours in all: accent (something runs), warning (the user is
/// needed), danger (the turn failed), success (ready to review), neutral (nothing asked of anyone). A park Loom will not
/// resume by itself needs the user, so it takes the warning colour.
pub fn state_color(k: &Kit, st: DisplayState) -> Color {
    match st {
        DisplayState::Working | DisplayState::Merging => k.c.text_accent,
        DisplayState::WaitingOnYou | DisplayState::ParkedOnLimit { manual: true } => k.c.warning.icon,
        DisplayState::Failed => k.c.danger.icon,
        DisplayState::ReadyForReview => k.c.success.icon,
        DisplayState::ParkedOnLimit { manual: false } | DisplayState::Queued | DisplayState::Stopped | DisplayState::Done => k.c.text_muted,
    }
}

/// The words and colour for a thread's state pill.
pub fn state_pill(k: &Kit, t: &loom_core::model::ThreadMeta) -> (&'static str, Color) {
    let d = t.display_state();
    (d.label(), state_color(k, d))
}

pub fn dot(c: Color) -> El {
    rune::el().size(8.0, 8.0).radius(4.0).fill(c).a11y_hidden()
}

/// A small rounded label: thread state, origin badge, counts.
pub fn pill(k: &Kit, label: impl Into<String>, ink: Color) -> El {
    row().h(20.0).px(8.0).center().radius(10.0).fill(ink.alpha(0.13)).child(text(label.into()).font(k.ty.text_xsmall_medium).color(ink))
}

/// A structured metadata badge (a thread's model, its branch): an optional 12 pt icon and the value
/// in Tech, on a borderless tinted chip (tone only, zero 1 pt cage).
pub fn meta_badge(k: &Kit, icon: Option<&'static rune::Icon>, value: El) -> El {
    let mut r = row().h(20.0).px(6.0).gap(4.0).center_y().radius(6.0).fill(k.c.hover).min_w(0.0);
    if let Some(i) = icon {
        r = r.child(rune::icon(i, 12.0).color(k.c.text_faint).a11y_hidden());
    }
    r.child(value)
}

/// [`meta_badge`] in one of the Value Inks (DESIGN.md, Emphasis inks): the chip a low tint of
/// `ink`, its icon in `ink`. The caller sets the value's text in `ink` too.
pub fn inked_badge(k: &Kit, icon: Option<&'static rune::Icon>, value: El, ink: Color) -> El {
    let mut r = row().h(20.0).px(6.0).gap(4.0).center_y().radius(6.0).fill(ink.alpha(if k.dark { 0.14 } else { 0.10 })).min_w(0.0);
    if let Some(i) = icon {
        r = r.child(rune::icon(i, 12.0).color(ink).a11y_hidden());
    }
    r.child(value)
}

/// Mix 2 card anchor: a concentric 28 × 28 pt rounded semantic icon tile (8 pt radius) that sits
/// at the top-left of neutral lifted cards in place of thin vertical bars.
pub fn state_tile(k: &Kit, icon: &'static rune::Icon, ink: Color) -> El {
    let bg = if k.dark { ink.alpha(0.16) } else { ink.alpha(0.13) };
    row().size(28.0, 28.0).center().radius(k.radius.md).fill(bg).child(rune::icon(icon, 16.0).color(ink).a11y_hidden()).a11y_hidden()
}

/// Subtle static dot-matrix woven mesh drawn inside a verified 28 × 28 pt Ready Green semantic
/// shield tile (Callback 03 · Woven Mail). Alternating warp/weft dot parities sit at low alpha
/// and attenuate softly behind the central 16 pt shield silhouette; zero animation, no border.
pub fn woven_mail_mesh_shape(size: [f32; 2], ink: Color, dark: bool) -> rune::Shape {
    let mut shape = rune::Shape::new();
    if size[0] <= 0.0 || size[1] <= 0.0 {
        return shape;
    }
    let pitch = 3.5_f32;
    let cols = ((size[0] - 4.0) / pitch).floor().max(1.0) as usize;
    let rows = ((size[1] - 4.0) / pitch).floor().max(1.0) as usize;
    let (cx0, cy0) = (size[0] / 2.0, size[1] / 2.0);
    let (ox, oy) = ((cols as f32 - 1.0) / 2.0, (rows as f32 - 1.0) / 2.0);
    let max_r = (size[0].min(size[1]) * 0.5).max(1.0);
    let (hi_a, lo_a) = if dark { (0.18_f32, 0.085_f32) } else { (0.16_f32, 0.075_f32) };
    for j in 0..rows {
        for i in 0..cols {
            let cx = cx0 + (i as f32 - ox) * pitch;
            let cy = cy0 + (j as f32 - oy) * pitch;
            let dist = (cx - cx0).hypot(cy - cy0) / max_r;
            // Attenuate slightly in the very center behind the 16 pt shield strokes so the glyph
            // silhouette stays razor-crisp, while keeping corners inside the 8 pt tile radius.
            if dist > 1.06 {
                continue;
            }
            let center_clear = 0.52 + 0.48 * (dist / 0.55).clamp(0.0, 1.0);
            let warp = (i + j).is_multiple_of(2);
            let r = if warp { 0.78 } else { 0.56 };
            let alpha = (if warp { hi_a } else { lo_a }) * center_clear;
            shape = shape.rounded_rect([cx - r, cy - r, 2.0 * r, 2.0 * r], r, ink.alpha(ink.a * alpha));
        }
    }
    shape
}

/// Concentric 28 × 28 pt semantic shield tile with a static Woven Mail dot-matrix micro-mesh
/// behind the centered 16 pt icon, used when all Safeguards on a thread are verified. Identical
/// 28 × 28 pt geometry to [`state_tile`] (zero CLS, zero animation, no outer border).
pub fn woven_mail_tile(k: &Kit, icon: &'static rune::Icon, ink: Color) -> El {
    let bg = if k.dark { ink.alpha(0.16) } else { ink.alpha(0.13) };
    let dark = k.dark;
    let mesh = rune::canvas_with(move |size, _| woven_mail_mesh_shape(size, ink, dark))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .inert()
        .a11y_hidden();
    row()
        .size(28.0, 28.0)
        .center()
        .radius(k.radius.md)
        .clip_rounded(k.radius.md)
        .fill(bg)
        .child(mesh)
        .child(rune::icon(icon, 16.0).color(ink).a11y_hidden())
        .a11y_hidden()
}

/// The composer's target pill: what this composer sends to ("Coordinator", or "Thread").
/// The coordinator's is neutral; a thread's takes the accent tint, the ink of what is selected.
pub fn target_pill(k: &Kit, icon: &'static rune::Icon, label: impl Into<String>, ink: Color, tint: Color) -> El {
    let label = label.into();
    row().h(20.0).pl(6.0).pr(8.0).gap(4.0).center_y().radius(10.0).fill(tint).label(format!("To {label}")).child(rune::icon(icon, 12.0).color(ink).a11y_hidden()).child(text(label).font(k.ty.text_xsmall_medium).color(ink).nowrap())
}

pub fn muted(k: &Kit, s: impl Into<String>) -> El {
    text(s.into()).font(k.ty.small).color(k.c.text_muted)
}

/// Technical metadata (an id, a count, a time, a branch): `faint` in Geist Mono.
pub fn tech(k: &Kit, s: impl Into<String>) -> El {
    text(s.into()).font(mono(k.ty.text_xsmall)).color(k.c.text_faint)
}

/// The extension inside a document tile ("MD", "JSON"): Tech's face, at the size that leaves
/// four letters clear of the tile's page edges (five a step smaller).
pub fn kind_label(k: &Kit, letters: usize) -> TextStyle {
    mono(TextStyle { size: if letters > 4 { 5.0 } else { 6.0 }, line_height: 8.0, ..k.ty.text_xsmall_medium })
}

pub fn faint(k: &Kit, s: impl Into<String>) -> El {
    text(s.into()).font(k.ty.text_xsmall).color(k.c.text_faint)
}

/// The soft edge on a scrolling list where its content continues past the viewport, so a row
/// is never cut bare mid-glyph at the edge (Rune's `scroll_edge_fade`; no fade at an end).
pub const SCROLL_FADE: f32 = 20.0;

// The page both centre views share (DESIGN.md, The One Page Rule): the coordinator conversation
// and an open thread put every block through the same column, gutters and rhythm, so a flip
// between them changes words and signals, never the layout.

/// Reading density tokens for Coordinator and Thread conversations (Comfortable default vs. Compact).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rhythm {
    pub column: f32,
    pub gutter: f32,
    pub list_pad: f32,
    pub body_size: f32,
    pub body_lh: f32,
    pub entry_gap: f32,
    pub io_gap_extra: f32,
    pub turn_rule_pt: f32,
    pub turn_rule_pb: f32,
    pub bubble_py: f32,
    pub bubble_px: f32,
    pub bubble_max_w: f32,
    pub card_py: f32,
    pub card_px: f32,
    pub card_radius: f32,
    pub tool_run_h: f32,
    pub tool_run_px: f32,
    pub composer_pt: f32,
    pub composer_btn_h: f32,
    pub composer_btn_size: ControlSize,
    pub dock_pb: f32,
}

/// Comfortable default reading rhythm (Option 1).
pub const COMFORTABLE: Rhythm = Rhythm {
    column: 720.0,
    gutter: 32.0,
    list_pad: 24.0,
    body_size: 14.5,
    body_lh: 23.5,
    entry_gap: 10.0,
    io_gap_extra: 8.0,
    turn_rule_pt: 6.0,
    turn_rule_pb: 1.0,
    bubble_py: 12.0,
    bubble_px: 18.0,
    bubble_max_w: 720.0 * 0.78,
    card_py: 14.0,
    card_px: 18.0,
    card_radius: 14.0,
    tool_run_h: 28.0,
    tool_run_px: 10.0,
    composer_pt: 12.0,
    composer_btn_h: 28.0,
    composer_btn_size: ControlSize::Large,
    dock_pb: 20.0,
};

/// Compact reading rhythm (opt-in toggle in Loom Settings > General).
pub const COMPACT: Rhythm = Rhythm {
    column: 760.0,
    gutter: 24.0,
    list_pad: 20.0,
    body_size: 14.0,
    body_lh: 21.0,
    entry_gap: 14.0,
    io_gap_extra: 0.0,
    turn_rule_pt: 0.0,
    turn_rule_pb: 0.0,
    bubble_py: 9.0,
    bubble_px: 14.0,
    bubble_max_w: 760.0 * 0.82,
    card_py: 10.0,
    card_px: 14.0,
    card_radius: 12.0,
    tool_run_h: 24.0,
    tool_run_px: 6.0,
    composer_pt: 6.0,
    composer_btn_h: 24.0,
    composer_btn_size: ControlSize::Regular,
    dock_pb: 16.0,
};

/// Resolve the active [`Rhythm`] from the user's density preference.
pub const fn rhythm(density: Density) -> Rhythm {
    match density {
        Density::Comfortable => COMFORTABLE,
        Density::Compact => COMPACT,
    }
}

/// Resolve the active [`Rhythm`] from a [`Kit`] constructed via [`kit_for`].
pub fn rhythm_from_kit(k: &Kit) -> Rhythm {
    if k.ty.body.size > 14.25 { COMFORTABLE } else { COMPACT }
}

/// The page's default column (Comfortable): reading content is never wider.
pub const COLUMN: f32 = 720.0;
/// The page's default side gutters (Comfortable).
pub const GUTTER: f32 = 32.0;
/// Canonical horizontal inset inside cards, composers, user bubbles, and inline banners
/// (DESIGN.md: `spacing.card = 14px`). Every stacked row inside a card or composer shares this
/// exact vertical rail.
pub const CARD_PAD: f32 = 14.0;
/// Canonical horizontal inset for dialogs, modal sheets, Review blocks, and queue section headers.
pub const SHEET_PAD: f32 = 16.0;
/// Outer horizontal inset for cards inside the docked queue rail.
pub const RAIL_PAD: f32 = 12.0;
/// Internal horizontal padding of a resting transparent composer trigger button
/// (`view/model_deck.rs`), subtracted from [`CARD_PAD`] on the leading edge of composer action
/// rows so the visible label text ("Gemini 4 Argon", "Claude Opus 5.5") sits on the exact
/// [`CARD_PAD`] rail as the composer text and image tiles above it.
pub const TRIGGER_PAD_X: f32 = 5.0;
/// The default intra-turn gap between transcript entries (Comfortable).
pub const ENTRY_GAP: f32 = 10.0;
/// Above and below a transcript (Comfortable).
pub const LIST_PAD: f32 = 24.0;
/// A user message's bubble (Comfortable): at most 78% of the column, inset [`BUBBLE_INSET`] from its left.
pub const BUBBLE: f32 = COLUMN * 0.78;
pub const BUBBLE_INSET: f32 = 56.0;

/// `inner` on the shared page for density `r`: as wide as the pane allows up to `r.column`,
/// centred, with `r.gutter` at each side.
pub fn page_for(r: Rhythm, inner: El) -> El {
    col().w_full().items_center().px(r.gutter).child(inner.w_full().max_w(r.column))
}

/// `inner` on the shared page (Comfortable defaults).
pub fn page(inner: El) -> El {
    page_for(COMFORTABLE, inner)
}

/// The data lane (DESIGN.md, The One Column Rule): a log card or a table card may widen to
/// this on a wide pane, on the column's centre line. Prose, bubbles and every other card keep
/// to `r.column`.
pub const WIDE: f32 = 1040.0;

/// A transcript on the shared page for density `r`: as wide as the pane allows up to [`WIDE`],
/// centred, with `r.gutter` at each side, every entry centred in it.
pub fn lane_for(r: Rhythm, list: El) -> El {
    col().w_full().items_center().px(r.gutter).child(list.w_full().max_w(WIDE).items_center())
}

pub fn lane(list: El) -> El {
    lane_for(COMFORTABLE, list)
}

/// The notices over a transcript (paused, stuck, a stalled thread, a park): on the page, 8 pt
/// apart, 12 pt under what is above them and 10 pt over the transcript, in both centre views.
pub fn banner_slot_for(r: Rhythm, banners: El) -> El {
    page_for(r, banners.gap(8.0)).pt(12.0).pb(10.0)
}

pub fn banner_slot(banners: El) -> El {
    banner_slot_for(COMFORTABLE, banners)
}

/// The dock under a transcript (queued messages, the status line, citations and the composer):
/// on the page, 6 pt apart and `r.dock_pb` above the pane's bottom edge, in both centre views.
pub fn dock_for(r: Rhythm, inner: El) -> El {
    page_for(r, inner.gap(6.0)).pb(r.dock_pb)
}

pub fn dock(inner: El) -> El {
    dock_for(COMFORTABLE, inner)
}

/// A lifted conversation/thread card whose corner radius follows the active density (`14 pt` in
/// Comfortable, `12 pt` in Compact).
pub fn conv_card(k: &Kit, r: Rhythm) -> El {
    k.elevate(col().w_full().radius(r.card_radius).fill(k.c.layer_01), &k.elevation.raised)
}

/// The thread strip under the toolbar: 24 pt controls with 8 pt above and below them.
pub const STRIP: f32 = 40.0;

/// Secondary button variant on cards: `Outline` in both themes so secondary actions read crisply
/// on lifted neutral cards and active indigo selection tints alike.
pub const SECONDARY_BUTTON: rune_kit::ButtonVariant = rune_kit::ButtonVariant::Outline;

pub fn heading(k: &Kit, s: impl Into<String>) -> El {
    text(s.into()).font(k.ty.body_medium).color(k.c.text_base)
}

/// The label over a control that is not a kit `Field` (a segmented control, a group of add
/// buttons): the Field label's own type, so every label in a form is the same size.
pub fn field_label(k: &Kit) -> TextStyle {
    TextStyle { line_height: 16.0, ..k.ty.ui_medium }
}

/// The corner radius of a surface set `padding` inside one with corners of `outer`, so both curves
/// share a centre (DESIGN.md, The Concentric Corner Rule): `outer - padding`, never under
/// `floor` and never over `outer`. Use it when a filled or bordered surface sits inside another.
pub fn concentric_radius(outer: f32, padding: f32, floor: f32) -> f32 {
    (outer - padding).max(floor).min(outer)
}

/// A calm tonal card surface (tone + lift, zero harsh 1 pt cage).
pub fn card(k: &Kit) -> El {
    col().w_full().radius(k.radius.lg).fill(k.c.layer_01)
}

/// A card at rest in the conversation or queue: tonal card with the soft Raised lift (DESIGN.md,
/// soft card lift). Tone and lift separate it without a heavy 1 pt border.
pub fn lifted_card(k: &Kit) -> El {
    k.elevate(card(k), &k.elevation.raised)
}

/// A full-width inline banner (paused, CLI missing, coordinator stuck).
pub fn banner(k: &Kit, ink: Color, message: impl Into<String>, action: Option<El>) -> El {
    banner_el(k, ink, text(message.into()).font(k.ty.caption()).color(k.c.text_base).wrap().grow(1.0).shrink().min_w(0.0), action)
}

/// [`banner`] with its words already built: a raw error that must break inside a long token.
pub fn banner_el(k: &Kit, ink: Color, words: El, action: Option<El>) -> El {
    banner_icon(k, &WARN, ink, words, action)
}

/// Same as [`banner_el`] with a caller-supplied 16 pt leading icon (for example `CLOCK` on a
/// pending model switch).
pub fn banner_icon(k: &Kit, icon: &'static rune::Icon, ink: Color, words: El, action: Option<El>) -> El {
    let mut r = row()
        .w_full()
        .px(CARD_PAD)
        .py(9.0)
        .gap(10.0)
        .center_y()
        .radius(k.radius.md)
        .fill(ink.alpha(0.1))
        .border(1.0, ink.alpha(0.3))
        .role("status")
        .child(rune::icon(icon, 16.0).color(ink))
        .child(words);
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
        1_000_000..=999_999_999 => format!("{:.2}M", n as f64 / 1_000_000.0),
        _ => format!("{:.2}B", n as f64 / 1_000_000_000.0),
    }
}

/// Format an unsigned integer with thousands commas (e.g. `1234567` → `"1,234,567"`).
pub fn comma_u64(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) { out.push(','); }
        out.push(c);
    }
    out
}

/// Format a USD dollar amount with thousands commas (e.g. `2710.93` → `"$2,710.93"`).
pub fn format_usd(amount: f64, decimals: usize) -> String {
    let raw = format!("{:.decimals$}", amount.abs());
    let (whole, frac) = raw.split_once('.').map_or((raw.as_str(), None), |(w, f)| (w, Some(f)));
    let whole_fmt = whole.parse::<u64>().map(comma_u64).unwrap_or_else(|_| whole.to_owned());
    let sign = if amount < 0.0 { "-" } else { "" };
    match frac { Some(f) => format!("{sign}${whole_fmt}.{f}"), None => format!("{sign}${whole_fmt}") }
}

pub fn bytes(n: u64) -> String {
    match n {
        0..=1023 => format!("{n} B"),
        1024..=1_048_575 => format!("{:.1} KB", n as f64 / 1024.0),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

pub fn contrast(a: Color, b: Color) -> f32 {
    let (la, lb) = (a.luminance(), b.luminance());
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::motion::*;
    use rune::Easing;

    /// The light theme's measured hierarchy (phase 4, R5.20): what the light-palette test reads,
    /// for light and dark alike. Contrast is the WCAG ratio; a lightness step is the OKLab L
    /// distance between two surfaces.
    #[derive(Clone, Copy, Debug)]
    struct Hierarchy {
        /// Base, muted and faint text on the page (the main pane).
        pub text_on_page: [f32; 3],
        /// Base, muted and faint text on a card.
        pub text_on_card: [f32; 3],
        /// Page to sidebar, page to card, card to the raised layer above it.
        pub steps: [f32; 3],
        /// The three panes: sidebar (frame) to queue rail, and queue rail to centre page.
        pub panes: [f32; 2],
    }

    fn hierarchy(k: &super::Kit) -> Hierarchy {
        let c = &k.c;
        let l = |x: super::Color| x.to_oklab()[0];
        let texts = |bg: super::Color| [super::contrast(c.text_base, bg), super::contrast(c.text_muted, bg), super::contrast(c.text_faint, bg)];
        Hierarchy {
            text_on_page: texts(c.bg_base),
            text_on_card: texts(c.layer_01),
            steps: [(l(c.bg_base) - l(c.bg_deep)).abs(), (l(c.layer_01) - l(c.bg_base)).abs(), (l(c.layer_02) - l(c.layer_01)).abs()],
            panes: [(l(super::rail(k)) - l(c.bg_deep)).abs(), (l(c.bg_base) - l(super::rail(k))).abs()],
        }
    }

    #[test]
    fn the_terminal_palette_meets_contrast_in_both_themes() {
        for dark in [true, false] {
            let k = super::kit(dark);
            let p = super::terminal_palette(&k);
            let ink = super::contrast(p.fg, p.bg);
            eprintln!("ink on the terminal plane: {ink:.2}:1 (dark={dark})");
            assert!(ink >= 7.0, "ink on the plane is {ink:.2}:1 (dark={dark})");
            for (i, c) in p.ansi.iter().enumerate() {
                let r = super::contrast(*c, p.bg);
                eprintln!("ANSI {i}: {r:.2}:1 (dark={dark})");
                assert!(r >= 4.5, "ANSI {i} is {r:.2}:1 on the terminal plane (dark={dark})");
            }
            // The glyph under a focused block cursor reads on it.
            assert!(super::contrast(p.cursor_text, p.cursor) >= 4.5, "cursor glyph (dark={dark})");
            // Bright slots differ from their base slots.
            for i in 0..8 {
                assert_ne!(p.ansi[i], p.ansi[i + 8], "bright {i} is its own step (dark={dark})");
            }
        }
    }

    #[test]
    fn srgb8_round_trips_through_the_linear_colour() {
        for v in [0u8, 1, 8, 24, 128, 200, 255] {
            assert_eq!(super::to_srgb8(super::srgb8(v, 255 - v, v / 2)), [v, 255 - v, v / 2]);
        }
    }

    #[test]
    fn nested_corners_follow_the_outer_curve() {
        use super::concentric_radius as c;
        // A control 4 pt inside a 10 pt card follows its curve at 6 pt.
        assert_eq!(c(10.0, 4.0, 2.0), 6.0);
        // Deeper inside, the inner corner keeps the floor instead of going square.
        assert_eq!(c(10.0, 10.0, 4.0), 4.0);
        assert_eq!(c(7.0, 12.0, 0.0), 0.0);
        // Flush (no padding): the same radius.
        assert_eq!(c(10.0, 0.0, 4.0), 10.0);
        // Never rounder than the outer corner, whatever the floor.
        assert_eq!(c(7.0, 0.0, 9.0), 7.0);
    }

    #[test]
    fn motion_tokens_match_the_design_rules() {
        // Ease-out for entrances; never ease-in.
        assert_eq!(EASE_OUT, Easing::cubic(0.23, 1.0, 0.32, 1.0));
        // Durations: press 100-160 ms, popovers and cards 125-200 ms, panels 200-300 ms.
        assert!((0.10..=0.16).contains(&PRESS));
        assert!((0.125..=0.2).contains(&POPOVER) && (0.125..=0.2).contains(&CARD));
        assert!((0.2..=0.3).contains(&PANEL));
        const { assert!(LAUNCH < 0.3, "the launch mark is under 300 ms") };
        // The first-project moment is capped at half a second (R4.16); its ease is unchanged.
        assert_eq!(MATERIALIZE, 0.5);
        // Tooltips: a short wait, then instant along a row.
        assert!((0.3..=0.7).contains(&HELP_DELAY) && HELP_SKIP > 0.0);
        // Nothing but the two delight moments and a completion runs past 300 ms.
        for d in [PRESS, POPOVER, CARD, PANEL] {
            assert!(d <= 0.3);
        }
        assert_eq!(PRESS_SCALE, 0.97);
        assert_eq!(ENTER_SCALE, 0.95);
        assert!((EXIT_RATIO - 0.8).abs() < 1e-6, "exits about 20% faster");
        // Stagger: 30-80 ms between rows, not uniform, and bounded so input never waits.
        let gaps: Vec<f32> = (1..6).map(|i| stagger(i) - stagger(i - 1)).collect();
        assert!(gaps.iter().all(|g| (0.03..=0.08).contains(g)), "{gaps:?}");
        assert!(gaps.windows(2).any(|w| (w[0] - w[1]).abs() > 0.004), "non-uniform: {gaps:?}");
        assert_eq!(stagger(40), stagger(5));
        // The kit's springs carry the token durations with no bounce.
        let k = super::kit(false);
        assert_eq!(k.motion.overlay, rune::Spring::new(POPOVER, 0.0));
        assert_eq!(k.motion.disclosure, rune::Spring::new(PANEL, 0.0));
        assert!(k.motion.press.is_some());
    }

    #[test]
    fn the_light_theme_keeps_at_least_the_dark_themes_hierarchy() {
        let (light, dark) = (hierarchy(&super::kit(false)), hierarchy(&super::kit(true)));
        println!("light {light:?}\ndark  {dark:?}");
        // Warm Linen dark (#1a191d/#eceae6) and light (#f7f5f0/#232220) keep AAA base ink
        // (>= 14:1), >= 6:1 muted, >= 4.5:1 faint on the page, and light meets or exceeds dark on
        // card ink tiers.
        assert!(light.text_on_page[0] >= 14.0 && dark.text_on_page[0] >= 14.0, "base on page: L={:.2} D={:.2}", light.text_on_page[0], dark.text_on_page[0]);
        assert!(light.text_on_page[1] >= 6.0 && dark.text_on_page[1] >= 6.0, "muted on page: L={:.2} D={:.2}", light.text_on_page[1], dark.text_on_page[1]);
        assert!(light.text_on_page[2] >= 4.5 && dark.text_on_page[2] >= 4.5, "faint on page: L={:.2} D={:.2}", light.text_on_page[2], dark.text_on_page[2]);
        assert!(light.text_on_card[0] >= dark.text_on_card[0], "base on card: L={:.2} < D={:.2}", light.text_on_card[0], dark.text_on_card[0]);
        assert!(light.text_on_card[1] >= dark.text_on_card[1], "muted on card: L={:.2} < D={:.2}", light.text_on_card[1], dark.text_on_card[1]);
        assert!(light.text_on_card[2] >= dark.text_on_card[2], "faint on card: L={:.2} < D={:.2}", light.text_on_card[2], dark.text_on_card[2]);
        assert!(light.steps[0] >= 0.03 && dark.steps[0] >= 0.03, "page to sidebar: L={:.3} D={:.3}", light.steps[0], dark.steps[0]);
        assert!(light.steps[1] >= 0.02 && dark.steps[1] >= 0.03, "page to card: L={:.3} D={:.3}", light.steps[1], dark.steps[1]);
        assert!(light.steps[2] >= 0.025 && dark.steps[2] >= 0.025, "card to raised/well: L={:.3} D={:.3}", light.steps[2], dark.steps[2]);
        assert!(light.panes.iter().all(|&d| d >= 0.015) && dark.panes.iter().all(|&d| d >= 0.015), "panes: L={:?} D={:?}", light.panes, dark.panes);
        let kl = super::kit(false);
        let kd = super::kit(true);
        assert!(super::contrast(kl.c.text_muted, kl.c.bg_deep) >= 5.5, "light muted on sidebar");
        assert!(super::contrast(kd.c.text_contrast, kd.c.bg_contrast) >= 10.0, "dark Contrast button");
    }

    fn oklab_de(a: super::Color, b: super::Color) -> f32 {
        let [la, aa, ba, _] = a.to_oklab();
        let [lb, ab, bb, _] = b.to_oklab();
        ((la - lb).powi(2) + (aa - ab).powi(2) + (ba - bb).powi(2)).sqrt()
    }

    #[test]
    fn warm_linen_and_aizome_indigo_palette_meets_wcag_and_uses_translucent_seams() {
        let kd = super::kit(true);
        let kl = super::kit(false);
        // Exact Warm Linen & Cobalt-Indigo Option C hex tokens.
        assert_eq!(super::to_srgb8(kd.c.bg_deep), [0x13, 0x12, 0x16]);
        assert_eq!(super::to_srgb8(kd.c.bg_base), [0x1a, 0x19, 0x1d]);
        assert_eq!(super::to_srgb8(kd.c.layer_01), [0x22, 0x21, 0x26]);
        assert_eq!(super::to_srgb8(kd.c.layer_02), [0x29, 0x27, 0x32]);
        assert_eq!(super::to_srgb8(kd.c.layer_03), [0x31, 0x2f, 0x3b]);
        assert_eq!(super::to_srgb8(kd.c.text_base), [0xec, 0xea, 0xe6]);
        assert_eq!(super::to_srgb8(kd.c.text_accent), [0x84, 0x9e, 0xff]);
        assert_eq!(super::to_srgb8(super::primary_fill(true)), [0x3b, 0x50, 0xdf]);
        assert_eq!(super::to_srgb8(kd.c.bg_contrast), [0xbe, 0xd0, 0xff]);
        assert_eq!(super::to_srgb8(kd.c.text_contrast), [0x18, 0x1a, 0x4a]);
        assert_eq!(super::to_srgb8(kd.c.border_focus), [0xbe, 0xd0, 0xff]);

        assert_eq!(super::to_srgb8(kl.c.bg_deep), [0xec, 0xe9, 0xe2]);
        assert_eq!(super::to_srgb8(kl.c.bg_base), [0xf7, 0xf5, 0xf0]);
        assert_eq!(super::to_srgb8(kl.c.layer_01), [0xff, 0xff, 0xff]);
        assert_eq!(super::to_srgb8(kl.c.layer_02), [0xeb, 0xe8, 0xf2]);
        assert_eq!(super::to_srgb8(kl.c.layer_03), [0xe3, 0xdf, 0xd6]);
        assert_eq!(super::to_srgb8(kl.c.text_base), [0x23, 0x22, 0x20]);
        assert_eq!(super::to_srgb8(kl.c.text_accent), [0x2c, 0x45, 0xdc]);
        assert_eq!(super::to_srgb8(super::primary_fill(false)), [0x2c, 0x45, 0xdc]);
        assert_eq!(super::to_srgb8(kl.c.bg_contrast), [0x1e, 0x2d, 0x8a]);
        assert_eq!(super::to_srgb8(kl.c.text_contrast), [0xff, 0xff, 0xff]);
        assert_eq!(super::to_srgb8(kl.c.border_focus), [0x2c, 0x45, 0xdc]);

        // Contrast checks on page, card, bubble, primary, and contrast buttons in both themes (SG-1).
        for (name, k) in [("dark", &kd), ("light", &kl)] {
            assert!(super::contrast(k.c.text_base, k.c.bg_base) >= 14.0, "{name}: base ink on page");
            assert!(super::contrast(k.c.text_base, k.c.layer_02) >= 12.0, "{name}: ink on bubble");
            assert!(super::contrast(k.c.text_accent, k.c.bg_base) >= 6.0, "{name}: cobalt-indigo on page");
            assert!(super::contrast(k.c.text_accent, k.c.layer_01) >= 6.0, "{name}: cobalt-indigo on card");
            assert!(super::contrast(k.c.submit_fg, k.c.bg_icon_button_contrast) >= 5.5, "{name}: white on primary fill");
            // Translucent seams (alpha < 1.0, > 0.0).
            for (seam, col) in [
                ("border_weak", k.c.border_weak),
                ("border_muted", k.c.border_muted),
                ("border_base", k.c.border_base),
                ("border_strong", k.c.border_strong),
            ] {
                assert!(col.a > 0.0 && col.a < 1.0, "{name} {seam} must be translucent, got a={}", col.a);
            }
        }
        assert!(super::contrast(kd.c.text_contrast, kd.c.bg_contrast) >= 10.0, "dark Contrast >= 10:1");
        assert!(super::contrast(kl.c.text_contrast, kl.c.bg_contrast) >= 10.0, "light Contrast >= 10:1");

        // OKLab perceptual separation assertions (SG-1).
        let de_core_muted = oklab_de(super::srgb(super::indigo::CORE), super::srgb(super::linen_light::MUTED));
        let de_contrast_ink = oklab_de(super::srgb(super::indigo::CONTRAST_LIGHT), super::srgb(super::linen_light::INK));
        let de_soft_dark_muted = oklab_de(super::srgb(super::indigo::SOFT), super::srgb(super::linen_dark::MUTED));
        assert!(de_core_muted >= 0.22, "OKLab dE(CORE, MUTED) = {de_core_muted:.4} (< 0.22)");
        assert!(de_contrast_ink >= 0.17, "OKLab dE(CONTRAST_LIGHT, INK) = {de_contrast_ink:.4} (< 0.17)");
        assert!(de_soft_dark_muted >= 0.15, "OKLab dE(SOFT, DARK_MUTED) = {de_soft_dark_muted:.4} (< 0.15)");

        // Comfortable & Compact density rhythms and typography.
        let kc = super::kit_for(true, super::Density::Comfortable);
        let km = super::kit_for(true, super::Density::Compact);
        assert_eq!((kc.ty.body.size, kc.ty.body.line_height), (14.5, 23.5));
        assert_eq!((km.ty.body.size, km.ty.body.line_height), (14.0, 21.0));
        let rc = super::rhythm(super::Density::Comfortable);
        let turn_sep = rc.entry_gap + rc.turn_rule_pt + 1.0 + rc.turn_rule_pb + rc.entry_gap;
        assert_eq!(turn_sep, 28.0, "Comfortable asymmetric turn_rule yields 28 pt turn separation");
        assert_eq!(rc.entry_gap + rc.io_gap_extra, 18.0, "Comfortable I->O gap is 18 pt");
    }

    /// Every log ink (Value Inks, the severities, the row's base and faint text) reads at 4.5:1
    /// on the recessed well in both themes, and the well steps away from the card.
    #[test]
    fn log_inks_read_on_the_recessed_well() {
        for dark in [true, false] {
            let k = super::kit(dark);
            let well = super::log_well(&k);
            let v = super::value_inks(&k);
            let inks = [("string", v.string), ("number", v.number), ("path", v.path), ("info", v.info), ("warn", k.c.warning.icon), ("error", k.c.danger.icon), ("accent", k.c.text_accent), ("base", k.c.text_base), ("muted", k.c.text_muted)];
            let low: Vec<String> = inks.iter().map(|(n, c)| (n, super::contrast(*c, well))).filter(|(_, r)| *r < 4.5).map(|(n, r)| format!("{n} {r:.2}")).collect();
            assert!(low.is_empty(), "dark={dark}: {low:?}");
            // Faint (timestamps, keys, separators) keeps at least the 4:1 of faint on a card.
            assert!(super::contrast(super::log_faint(&k), well) >= 4.1, "dark={dark}: faint {:.2}", super::contrast(super::log_faint(&k), well));
            let l = |x: rune::Color| x.to_oklab()[0];
            assert!((l(k.c.layer_01) - l(well)).abs() >= 0.03, "dark={dark}: well step");
            // Inset: darker than the card in both themes.
            assert!(l(well) < l(k.c.layer_01), "dark={dark}: the well is recessed");
        }
    }

    /// The three panes are three planes in both themes: sidebar, queue rail and centre each a
    /// visible OKLab step apart, and cards lift above the page in both light and dark.
    #[test]
    fn the_three_panes_step_apart_in_both_themes() {
        for dark in [true, false] {
            let k = super::kit(dark);
            let h = hierarchy(&k);
            assert!(h.steps[0] >= 0.03, "dark={dark}: page to sidebar {:.3}", h.steps[0]);
            assert!(h.panes.iter().all(|&d| d >= 0.015), "dark={dark}: panes {:?}", h.panes);
            let l = |x: rune::Color| x.to_oklab()[0];
            let (deep, page, card) = (l(k.c.bg_deep), l(k.c.bg_base), l(k.c.layer_01));
            // The frame sits below the page and lifted cards sit above the page in both themes.
            assert!(deep < page && card > page, "dark={dark}: deep {deep:.3} page {page:.3} card {card:.3}");
            // White ink on the indigo primary fill reads at body size.
            assert!(super::contrast(k.c.submit_fg, k.c.bg_icon_button_contrast) >= 4.5, "dark={dark}: primary ink");
        }
    }

    /// F-03: In Light mode, `segmented_kit` gives `SegmentedControl` a recessed grey track
    /// (`layer_01`) and a lifted white Card (`#ffffff`) active thumb (`bg_base`), with legible
    /// ink contrast on both planes.
    #[test]
    fn light_segmented_kit_lifts_active_thumb_above_recessed_track() {
        let light = super::kit(false);
        let sk = super::segmented_kit(&light);
        let l = |x: rune::Color| x.to_oklab()[0];
        assert_eq!(sk.c.bg_base, light.c.layer_01, "active segment thumb is white Card (#ffffff)");
        assert_eq!(sk.c.layer_01, light.c.layer_02, "groove track is recessed raised-light grey");
        assert!(l(sk.c.bg_base) > l(sk.c.layer_01) + 0.04, "active thumb lifts cleanly above track");
        assert!(super::contrast(sk.c.text_base, sk.c.bg_base) >= 12.0, "active ink contrast");
        assert!(super::contrast(sk.c.text_muted, sk.c.layer_01) >= 5.0, "inactive ink contrast");
    }

    #[test]
    fn dark_segmented_kit_lifts_active_thumb_above_recessed_track() {
        let dark = super::kit(true);
        let sk = super::segmented_kit(&dark);
        let l = |x: rune::Color| x.to_oklab()[0];
        assert_eq!(sk.c.layer_01, dark.c.bg_deep, "groove track is recessed bg_deep (#131216)");
        assert_eq!(sk.c.bg_base, dark.c.layer_02, "active segment thumb lifts to layer_02 (#292732)");
        assert_eq!(sk.c.border_base, dark.c.border_weak, "groove seam uses subtle border_weak");
        assert_eq!(sk.c.border_strong, dark.c.border_weak, "active thumb avoids bright border_strong cage");
        assert!(l(sk.c.bg_base) > l(sk.c.layer_01), "active thumb lifts above recessed groove in OKLab L");
        assert!(super::contrast(sk.c.text_base, sk.c.bg_base) >= 12.0, "active ink contrast >= 12:1");
        assert!(super::contrast(sk.c.text_muted, sk.c.layer_01) >= 5.0, "inactive ink contrast >= 5:1");
    }

    #[test]
    fn allo_and_geist_typography_tokens_stay_isolated_per_family() {
        assert_eq!(super::FAMILIES, ("Allo Variable", "Geist Mono"));
        assert_eq!(super::SERIF_FAMILY, "Geist Serif");
        let k = super::kit(true);
        // Friendly core on 13–14 pt prose & UI; Sharp micro-labels on 11–12 pt tiers.
        for st in [k.ty.body, k.ty.body_medium] {
            assert_eq!(st.variations, super::ALLO_ROND_FRIENDLY);
            assert_eq!(st.features, super::ALLO_PROSE_FEATURES);
        }
        for st in [k.ty.ui, k.ty.ui_medium, k.ty.ui_compact, k.ty.text_small, k.ty.text_small_medium] {
            assert_eq!(st.variations, super::ALLO_ROND_FRIENDLY);
            assert_eq!(st.features, super::ALLO_TABULAR_FEATURES);
        }
        for st in [k.ty.small, k.ty.small_medium, k.ty.text_xsmall, k.ty.text_xsmall_medium, k.ty.caption()] {
            assert_eq!(st.variations, super::ALLO_ROND_SHARP);
            assert_eq!(st.features, super::ALLO_TABULAR_FEATURES);
        }
        // Geist Serif Regular (ELSH 0, weight 400) and Geist Mono never inherit Allo's ss02/ROND.
        let place = super::serif_style(&k, 20.0, 24.0, -0.35);
        assert_eq!(place.family, rune::Family::Named(super::SERIF_FAMILY));
        assert_eq!(place.weight, 400.0);
        assert_eq!(place.variations, "");
        assert_eq!(place.features, "");
        assert_eq!(place.optical_size, rune::OpticalSize::FontDefault);
        for m in [k.ty.mono, super::mono(k.ty.text_xsmall), super::term_style()] {
            assert_eq!(m.family, rune::Family::Mono);
            assert_eq!(m.variations, "");
            assert_eq!(m.features, "");
        }
    }

    #[test]
    fn veridian_and_strand_state_inks_meet_wcag_aa_in_dark_and_light() {
        for dark in [true, false] {
            let k = super::kit(dark);
            let veridian = super::veridian_strand(dark);
            for (name, ink) in [
                ("veridian", veridian),
                ("ready", k.c.success.icon),
                ("failed", k.c.danger.icon),
                ("waiting", k.c.warning.icon),
            ] {
                let on_page = super::contrast(ink, k.c.bg_base);
                let on_card = super::contrast(ink, k.c.layer_01);
                assert!(on_page >= 4.5, "dark={dark} {name} on page: {on_page:.2} < 4.5");
                assert!(on_card >= 4.5, "dark={dark} {name} on card: {on_card:.2} < 4.5");
            }
            // Global chrome tokens remain Loom Indigo, unaffected by veridian_strand.
            assert_ne!(veridian, k.c.text_accent, "dark={dark}: veridian is opt-in and distinct from Loom Indigo");
            assert_eq!(k.c.bg_icon_button_contrast, super::primary_fill(dark), "dark={dark}: Send button stays Loom Indigo");
        }
    }

    #[test]
    fn woven_mail_mesh_draws_static_low_alpha_dot_matrix_in_28pt_tile() {
        for dark in [true, false] {
            let k = super::kit(dark);
            assert!(super::woven_mail_mesh_shape([0.0, 28.0], k.c.success.icon, dark).is_empty());
            let mesh = super::woven_mail_mesh_shape([28.0, 28.0], k.c.success.icon, dark);
            assert!(mesh.ops.len() >= 25 && mesh.ops.len() <= 64, "dark={dark}: expected subtle 7x7 dot matrix, got {}", mesh.ops.len());
        }
    }

    #[test]
    fn srgb_literals_are_valid_hex_and_roundtrip() {
        assert_eq!(super::to_srgb8(super::srgb("#4d51cf")), [0x4d, 0x51, 0xcf]);
        assert_eq!(super::to_srgb8(super::srgb("#ffffff")), [0xff, 0xff, 0xff]);
        assert_eq!(super::to_srgb8(super::srgb("#000000")), [0x00, 0x00, 0x00]);
        let src = include_str!("theme.rs");
        let prod = src.split("#[cfg(test)]").next().unwrap();
        let mut count = 0usize;
        let mut rest = prod;
        while let Some(i) = rest.find("srgb(\"") {
            rest = &rest[i + 6..];
            let end = rest.find('"').unwrap();
            let lit = &rest[..end];
            let hex = lit.strip_prefix('#').unwrap_or_else(|| panic!("srgb literal missing '#': {lit:?}"));
            assert_eq!(hex.len(), 6, "srgb literal must be 6 hex digits: {lit:?}");
            for off in [0, 2, 4] {
                assert!(u8::from_str_radix(&hex[off..off + 2], 16).is_ok(), "bad hex byte in {lit:?}");
            }
            count += 1;
            rest = &rest[end + 1..];
        }
        assert!(count > 0, "expected srgb literals in theme.rs");
    }
}
