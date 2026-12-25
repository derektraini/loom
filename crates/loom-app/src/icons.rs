//! Project icons: 32 curated pure-Rust `rune::Icon` 16 pt stroke symbols × 10 curated OKLCH
//! identity tints (Symbols-only — Letter-mark and Dither tile options are dropped from the picker
//! and legacy `letter-*` / `tile-*` ids migrate losslessly in `loom_core::icons`).
//!
//! Duotone Soft Tile: `16%` tint fill (`14%` in light) + `28%` border (`26%` in light) + crisp
//! symbol ink meeting >= 4.5:1 WCAG AA contrast in both Dark and Light themes.

use crate::state::UiState;
use crate::theme;
use crate::view::dialog::Dialog;
use loom_core::hub::{Command, ProjectEdit};
use loom_core::icons::{self as set, SYMBOLS, TINTS};
use loom_core::model::Project;
use rune::{Color, El, Icon, Tx, col, el, oklch, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, TextInput};

macro_rules! glyph {
    ($name:ident, $id:literal, $inner:literal) => {
        static $name: Icon = Icon {
            name: $id,
            view: 16.0,
            body: concat!(
                r#"<g fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round">"#,
                $inner,
                "</g>"
            ),
        };
    };
}

// 32 Curated Vector Symbols (16x16 viewBox, 1.45 pt stroke)
glyph!(G_HOME,     "proj-home",     r#"<path d="M2.5 7.5L8 3l5.5 4.5M4 6.5V13h3V9.5h2V13h3V6.5"/>"#);
glyph!(G_TERMINAL, "proj-terminal", r#"<rect x="2" y="3" width="12" height="10" rx="2"/><path d="M4.8 6.5L7 8.5 4.8 10.5M8.5 10.5H11"/>"#);
glyph!(G_CODE,     "proj-code",     r#"<path d="M5.5 5L2.5 8l3 3M10.5 5l3 3-3 3M9 3.5l-2 9"/>"#);
glyph!(G_CUBE,     "proj-cube",     r#"<path d="M8 2.2L13 5v6l-5 2.8L3 11V5l5-2.8zM3 5l5 2.8L13 5M8 7.8v6"/>"#);
glyph!(G_LAYERS,   "proj-layers",   r#"<path d="M8 2.5L13.5 5.5 8 8.5 2.5 5.5 8 2.5zM2.5 8.5L8 11.5l5.5-3M2.5 11.2L8 14l5.5-2.8"/>"#);
glyph!(G_GLOBE,    "proj-globe",    r#"<circle cx="8" cy="8" r="5.5"/><path d="M2.7 8h10.6M8 2.5c1.8 1.6 1.8 9.4 0 11M8 2.5c-1.8 1.6-1.8 9.4 0 11"/>"#);
glyph!(G_BOLT,     "proj-bolt",     r#"<path d="M9 2L3.5 9h4.3L7 14l5.5-7H8.2L9 2z"/>"#);
glyph!(G_SPARKLES, "proj-sparkles", r#"<path d="M8 2.5l1.2 3.3 3.3 1.2-3.3 1.2L8 11.5 6.8 8.2 3.5 7l3.3-1.2L8 2.5zM12.5 11l.6 1.4 1.4.6-1.4.6-.6 1.4-.6-1.4-1.4-.6 1.4-.6.6-1.4z"/>"#);

glyph!(G_ROCKET,   "proj-rocket",   r#"<path d="M9.5 6.5L13 3c-2.5 0-5 1-6.5 2.5L5 7l4 4 1.5-1.5C12 8 13 5.5 13 3M5 7L2.8 7.8 5 10M9 11l-.8 2.2L6 11M3.5 12.5L5 11"/>"#);
glyph!(G_FOLDER,   "proj-folder",   r#"<path d="M2.5 4.5A1.5 1.5 0 014 3h2.4l1.4 1.5H12A1.5 1.5 0 0113.5 6v5.5A1.5 1.5 0 0112 13H4a1.5 1.5 0 01-1.5-1.5v-7z"/>"#);
glyph!(G_BOOK,     "proj-book",     r#"<path d="M2.5 3.5h4A1.5 1.5 0 018 5v8a1.5 1.5 0 00-1.5-1.5h-4v-8zM13.5 3.5h-4A1.5 1.5 0 008 5v8a1.5 1.5 0 011.5-1.5h4v-8z"/>"#);
glyph!(G_SHIELD,   "proj-shield",   r#"<path d="M8 2.3l4.8 1.8v3.6c0 3.1-2 5.2-4.8 6.1-2.8-.9-4.8-3-4.8-6.1V4.1L8 2.3z"/>"#);
glyph!(G_DATABASE, "proj-database", r#"<ellipse cx="8" cy="4.2" rx="4.8" ry="1.8"/><path d="M3.2 4.2v7.6c0 1 2.1 1.8 4.8 1.8s4.8-.8 4.8-1.8V4.2M3.2 8c0 1 2.1 1.8 4.8 1.8s4.8-.8 4.8-1.8"/>"#);
glyph!(G_CPU,      "proj-cpu",      r#"<rect x="4.5" y="4.5" width="7" height="7" rx="1.2"/><path d="M6.5 2v2.5M9.5 2v2.5M6.5 11.5V14M9.5 11.5V14M2 6.5h2.5M2 9.5h2.5M11.5 6.5H14M11.5 9.5H14"/>"#);
glyph!(G_WRENCH,   "proj-wrench",   r#"<path d="M10.5 3a3 3 0 00-3.3 4.2L3.3 11a1.2 1.2 0 101.7 1.7l3.8-3.9A3 3 0 0013 5.5l-1.8 1.8-1.5-1.5L11.5 4"/>"#);
glyph!(G_COMPASS,  "proj-compass",  r#"<circle cx="8" cy="8" r="5.5"/><path d="M10.2 5.8L9 9l-3.2 1.2L7 7l3.2-1.2z"/>"#);

glyph!(G_CHECK,    "proj-check",    r#"<rect x="2.5" y="2.5" width="11" height="11" rx="2.2"/><path d="M5.5 8.2l1.8 1.8 3.5-3.8"/>"#);
glyph!(G_CALENDAR, "proj-calendar", r#"<rect x="2.5" y="3.5" width="11" height="10" rx="2"/><path d="M5.5 2v2.5M10.5 2v2.5M2.5 7h11"/>"#);
glyph!(G_MAIL,     "proj-mail",     r#"<rect x="2" y="3.5" width="12" height="9" rx="1.8"/><path d="M2.5 4.5L8 8.8l5.5-4.3"/>"#);
glyph!(G_CHART,    "proj-chart",    r#"<path d="M3 13V9M6.3 13V6.5M9.7 13V8M13 13V4"/>"#);
glyph!(G_SEARCH,   "proj-search",   r#"<circle cx="7" cy="7" r="4.2"/><path d="M10.2 10.2L13.5 13.5"/>"#);
glyph!(G_PEN,      "proj-pen",      r#"<path d="M11 2.8l2.2 2.2-7.5 7.5-2.7.5.5-2.7L11 2.8z"/>"#);
glyph!(G_PALETTE,  "proj-palette",  r#"<path d="M8 2.5a5.5 5.5 0 100 11h.8a1.5 1.5 0 001.1-2.5 1.4 1.4 0 011-2.4h1.1a1.5 1.5 0 001.5-1.5A5.5 5.5 0 008 2.5z"/>"#);
glyph!(G_LEAF,     "proj-leaf",     r#"<path d="M3.5 13c0-5 3.5-9.5 9.5-9.5 0 6-4.5 9.5-9.5 9.5zM3.5 13l4-4"/>"#);

glyph!(G_FLAME,    "proj-flame",    r#"<path d="M8.5 2.5c.3 2-1 3-1 4.5 0 .8.6 1.3 1.3 1.3 1 0 1.7-.9 1.7-2.1 1.6 1.1 2.3 2.7 2.3 4.1a4.8 4.8 0 01-9.6 0c0-2.6 1.8-4.7 5.3-7.8z"/>"#);
glyph!(G_BUG,      "proj-bug",      r#"<rect x="5" y="5" width="6" height="7" rx="3"/><path d="M6.3 5V4a1.7 1.7 0 013.4 0v1M2.5 7h2.5M11 7h2.5M2.5 10.5h2.5M11 10.5h2.5"/>"#);
glyph!(G_BRANCH,   "proj-branch",   r#"<circle cx="5" cy="4" r="1.4"/><circle cx="5" cy="12" r="1.4"/><circle cx="11" cy="6" r="1.4"/><path d="M5 5.4v5.2M11 7.4c0 2.1-2 2.1-5.4 3.4"/>"#);
glyph!(G_CLOUD,    "proj-cloud",    r#"<path d="M4.5 12h7.3a2.7 2.7 0 00.4-5.4A3.8 3.8 0 004.8 5.8 2.8 2.8 0 004.5 12z"/>"#);
glyph!(G_PHONE,    "proj-phone",    r#"<rect x="4.5" y="2" width="7" height="12" rx="1.6"/><path d="M7 11.5h2"/>"#);
glyph!(G_MUSIC,    "proj-music",    r#"<path d="M6 11.5V4.2l6-1.2v7.3"/><circle cx="4.5" cy="11.5" r="1.5"/><circle cx="10.5" cy="10.3" r="1.5"/>"#);
glyph!(G_BRIEF,    "proj-brief",    r#"<rect x="2.2" y="5" width="11.6" height="8" rx="1.6"/><path d="M5.5 5V3.8A1.3 1.3 0 016.8 2.5h2.4a1.3 1.3 0 011.3 1.3V5"/>"#);
glyph!(G_HEART,    "proj-heart",    r#"<path d="M8 13s-5.2-3.2-5.2-6.7A2.9 2.9 0 018 4.4a2.9 2.9 0 015.2 1.9C13.2 9.8 8 13 8 13z"/>"#);

/// Look up the static `rune::Icon` for a curated symbol id (falls back to `G_LAYERS`).
pub fn symbol_glyph(id: &str) -> &'static Icon {
    match id {
        "home" => &G_HOME,
        "terminal" => &G_TERMINAL,
        "code" => &G_CODE,
        "cube" => &G_CUBE,
        "layers" => &G_LAYERS,
        "globe" => &G_GLOBE,
        "bolt" => &G_BOLT,
        "sparkles" => &G_SPARKLES,
        "rocket" => &G_ROCKET,
        "folder" => &G_FOLDER,
        "book" => &G_BOOK,
        "shield" => &G_SHIELD,
        "database" => &G_DATABASE,
        "cpu" => &G_CPU,
        "wrench" => &G_WRENCH,
        "compass" => &G_COMPASS,
        "check" => &G_CHECK,
        "calendar" => &G_CALENDAR,
        "mail" => &G_MAIL,
        "chart" => &G_CHART,
        "search" => &G_SEARCH,
        "pen" => &G_PEN,
        "palette" => &G_PALETTE,
        "leaf" => &G_LEAF,
        "flame" => &G_FLAME,
        "bug" => &G_BUG,
        "branch" => &G_BRANCH,
        "cloud" => &G_CLOUD,
        "phone" => &G_PHONE,
        "music" => &G_MUSIC,
        "brief" => &G_BRIEF,
        "heart" => &G_HEART,
        _ => &G_LAYERS,
    }
}

/// Visual colors for one of the 10 curated OKLCH identity tints in Dark or Light mode.
#[derive(Clone, Copy, Debug)]
pub struct TintColors {
    /// Crisp glyph stroke ink (>= 4.5:1 WCAG AA contrast on the duotone tile fill).
    pub ink: Color,
    /// Solid swatch dot color for the 2 × 5 color picker.
    pub swatch: Color,
    /// Soft duotone tile background fill.
    pub fill: Color,
    /// Subtle duotone tile border.
    pub border: Color,
}

/// Calibrated OKLCH identity tint for `color_id` in `dark` / light mode.
/// The 9 chromatic tints use crisp in-gamut OKLCH chroma while Slate stays neutral, and all 10
/// tints meet >= 4.5:1 WCAG AA glyph contrast against the duotone tile background in both Dark
/// and Light themes.
pub fn tint_colors(color_id: &str, dark: bool) -> TintColors {
    // (dark_ink, light_ink, swatch)
    let (dark_ink, light_ink, swatch) = match color_id {
        "cobalt" => (oklch(0.84, 0.12, 250.0), oklch(0.42, 0.109, 250.0), oklch(0.56, 0.146, 250.0)),
        "teal" => (oklch(0.84, 0.105, 190.0), oklch(0.42, 0.067, 190.0), oklch(0.56, 0.089, 190.0)),
        "veridian" => (oklch(0.84, 0.115, 155.0), oklch(0.42, 0.102, 152.0), oklch(0.55, 0.133, 152.0)),
        "sage" => (oklch(0.84, 0.10, 125.0), oklch(0.42, 0.096, 126.0), oklch(0.57, 0.131, 126.0)),
        "amber" => (oklch(0.87, 0.120, 66.0), oklch(0.44, 0.090, 66.0), oklch(0.62, 0.127, 66.0)),
        "coral" => (oklch(0.86, 0.12, 38.0), oklch(0.44, 0.154, 32.0), oklch(0.59, 0.206, 32.0)),
        "rose" => (oklch(0.86, 0.125, 3.0), oklch(0.44, 0.167, 355.0), oklch(0.57, 0.215, 355.0)),
        "plum" => (oklch(0.84, 0.12, 308.0), oklch(0.42, 0.192, 310.0), oklch(0.55, 0.220, 310.0)),
        "slate" => (oklch(0.84, 0.03, 265.0), oklch(0.38, 0.035, 265.0), oklch(0.53, 0.035, 265.0)),
        // "indigo" (default)
        _ => (oklch(0.84, 0.125, 282.0), oklch(0.42, 0.210, 271.0), oklch(0.52, 0.220, 271.0)),
    };
    let ink = if dark { dark_ink } else { light_ink };
    let fill = swatch.alpha(if dark { 0.18 } else { 0.14 });
    let border = swatch.alpha(if dark { 0.32 } else { 0.28 });
    TintColors { ink, swatch, fill, border }
}

/// The spoken accessible name of a project's icon (e.g. `"Layers, Indigo"`).
pub fn spoken(id: &str) -> String {
    set::resolve(id).spoken()
}

/// Render a project icon tile at `size` points for `(symbol_id, color_id)` in `dark` mode.
pub fn tile_for(symbol_id: &str, color_id: &str, size: f32, dark: bool) -> El {
    let tc = tint_colors(color_id, dark);
    let glyph = symbol_glyph(symbol_id);
    // Concentric corner ratio: 8 pt at 28 pt tile, 16 pt at 64 pt modal preview, 5 pt at 16 pt.
    let radius = (size * 0.28).round().clamp(4.0, 16.0);
    let glyph_size = (size * 0.57).round().clamp(10.0, 36.0);
    row()
        .size(size, size)
        .radius(radius)
        .fill(tc.fill)
        .border(1.0, tc.border)
        .center()
        .child(rune::icon(glyph, glyph_size).color(tc.ink))
        .a11y_hidden()
}

/// A project's icon at `size` points, using the theme's dark/light mode.
/// Hidden from screen readers: where it matters, the element around it says its name.
pub fn icon(k: &Kit, id: &str, size: f32) -> El {
    let resolved = set::resolve(id);
    tile_for(resolved.symbol.id, resolved.color.id, size, k.dark).label(resolved.spoken())
}

/// A project's icon as a sidebar avatar: 28 pt on project rows, 16 pt on archived rows.
pub fn avatar(k: &Kit, p: &Project, size: f32) -> El {
    icon(k, &p.icon, size).key(format!("project-icon:{}", p.slug))
}

/// Project Settings > General Icon field: live 32 pt preview, spoken name, and
/// "Customize icon & color…" button that opens the Claude Duet-style Customize Project modal.
pub fn picker(k: &Kit, p: &Project) -> El {
    let slug = p.slug.clone();
    let label = spoken(&p.icon);
    row()
        .key("settings-icon")
        .w_full()
        .gap(12.0)
        .center_y()
        .child(icon(k, &p.icon, 36.0))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text(label).key("settings-icon-current").font(k.ty.ui_medium).color(k.c.text_base))
                .child(text("32 symbols · 10 color tints").font(k.ty.text_xsmall).color(k.c.text_faint)),
        )
        .child(
            Button::new("Customize icon & color…")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Regular)
                .on_press(move |s: &mut UiState, tx: &mut Tx| s.open_customize_project(&slug, tx))
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key("settings-icon-customize"),
        )
}

fn customize_symbol_grid(k: &Kit, selected_symbol: &'static str, tc: TintColors) -> El {
    let mut grid = col()
        .key("customize-symbols")
        .w_full()
        .gap(6.0)
        .role("radiogroup")
        .label("Project symbol")
        .focus_group();
    for chunk in SYMBOLS.chunks(8) {
        let mut r = row().w_full().gap(6.0).justify_center();
        for sym in chunk {
            let chosen = sym.id == selected_symbol;
            let sym_id = sym.id;
            let cell = k.interactive(
                row()
                    .key(format!("customize-symbol:{sym_id}"))
                    .size(40.0, 40.0)
                    .center()
                    .radius(10.0)
                    .fill(if chosen { tc.fill } else { Color::TRANSPARENT })
                    .border(if chosen { 1.5 } else { 1.0 }, if chosen { tc.ink } else { k.c.border_muted })
                    .hover(k.c.hover)
                    .role("radio")
                    .label(sym.name)
                    .help(sym.name)
                    .checked(chosen)
                    .focusable(true)
                    .press_scale(theme::motion::PRESS_SCALE)
                    .on_press(move |s: &mut UiState, _: &mut Tx| {
                        if let Some(m) = s.customize_project.as_mut() {
                            m.symbol = sym_id;
                        }
                    })
                    .child(rune::icon(symbol_glyph(sym_id), 16.0).color(if chosen { tc.ink } else { k.c.text_muted })),
            );
            r = r.child(cell);
        }
        grid = grid.child(r);
    }
    grid
}

fn customize_color_swatches(k: &Kit, selected_color: &'static str) -> El {
    let mut swatches = col()
        .key("customize-colors")
        .w_full()
        .gap(8.0)
        .role("radiogroup")
        .label("Project color")
        .focus_group();
    for chunk in TINTS.chunks(5) {
        let mut r = row().w_full().gap(10.0).justify_center();
        for tint in chunk {
            let chosen = tint.id == selected_color;
            let tint_id = tint.id;
            let c = tint_colors(tint_id, k.dark);
            let dot = el().size(20.0, 20.0).radius(10.0).fill(c.swatch).a11y_hidden();
            let sw = k.interactive(
                row()
                    .key(format!("customize-color:{tint_id}"))
                    .size(30.0, 30.0)
                    .center()
                    .radius(15.0)
                    .border(2.0, if chosen { k.c.text_base } else { Color::TRANSPARENT })
                    .hover(k.c.hover)
                    .role("radio")
                    .label(tint.name)
                    .help(tint.name)
                    .checked(chosen)
                    .focusable(true)
                    .press_scale(theme::motion::PRESS_SCALE)
                    .on_press(move |s: &mut UiState, _: &mut Tx| {
                        if let Some(m) = s.customize_project.as_mut() {
                            m.color = tint_id;
                        }
                    })
                    .child(dot),
            );
            r = r.child(sw);
        }
        swatches = swatches.child(r);
    }
    swatches
}

fn customize_actions(k: &Kit, can_save: bool) -> El {
    row()
        .w_full()
        .pt(4.0)
        .gap(8.0)
        .justify_end()
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press(|s: &mut UiState| s.customize_project = None)
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key("customize-cancel"),
        )
        .child(
            Button::new("Save")
                .variant(ButtonVariant::Contrast)
                .control_size(ControlSize::Regular)
                .disabled(!can_save)
                .on_press(save_customize)
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key("customize-save"),
        )
}

/// Claude Duet-style Customize Project modal: live 64 pt preview, editable project name, single
/// 8 × 4 symbol grid (no Letter/Dither tabs), 2 × 5 OKLCH color swatches, Cancel / Save.
pub fn customize_modal(s: &UiState, k: &Kit, layer: &mut Vec<El>) {
    let Some(modal) = s.customize_project.as_ref() else { return };
    let tc = tint_colors(modal.color, k.dark);
    let preview = row().key("customize-preview").w_full().justify_center().py(4.0).child(tile_for(modal.symbol, modal.color, 64.0, k.dark));
    let name_field = col()
        .w_full()
        .gap(4.0)
        .child(text("Project name").font(k.ty.text_xsmall_medium).color(k.c.text_muted))
        .child(
            TextInput::new(&modal.name)
                .label("Project name")
                .placeholder("Project name")
                .width(None)
                .on_edit(|s: &mut UiState| s.customize_name_mut())
                .on_submit(|s: &mut UiState, _: &mut Tx| save_customize(s))
                .build(k)
                .key("customize-name"),
        );
    let grid = customize_symbol_grid(k, modal.symbol, tc);
    let swatches = customize_color_swatches(k, modal.color);
    let actions = customize_actions(k, !modal.name.text.trim().is_empty());
    let body = col()
        .w_full()
        .gap(14.0)
        .child(preview)
        .child(name_field)
        .child(col().w_full().gap(6.0).child(text("Symbol").font(k.ty.text_xsmall_medium).color(k.c.text_muted)).child(grid))
        .child(col().w_full().gap(6.0).child(text("Color").font(k.ty.text_xsmall_medium).color(k.c.text_muted)).child(swatches))
        .child(actions);

    Dialog::new("customize-project", "Customize project")
        .open(true)
        .width(420.0)
        .fit()
        .on_close(|s: &mut UiState| s.customize_project = None)
        .child(body)
        .build(k, layer);
}

fn save_customize(s: &mut UiState) {
    let Some(modal) = s.customize_project.take() else { return };
    let new_name = modal.name.text.trim().to_owned();
    let new_icon = set::format_id(modal.symbol, modal.color);
    let slug = modal.slug;
    let mut name_changed = false;
    let mut found = false;
    if let Some(p) = s.projects.iter_mut().find(|p| p.slug == slug) {
        found = true;
        if !new_name.is_empty() && p.name != new_name {
            p.name = new_name.clone();
            name_changed = true;
        }
        p.icon = new_icon.clone();
    }
    if found {
        if name_changed {
            if s.current.as_deref() == Some(slug.as_str()) {
                s.name_edit = rune::TextEdit::new(&new_name);
            }
            s.send(Command::UpdateProject { slug: slug.clone(), edit: ProjectEdit::Name(new_name) });
        }
        s.send(Command::UpdateProject { slug, edit: ProjectEdit::Icon(new_icon) });
        s.mark_saved("settings-icon");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Composite `fg` (straight alpha) over opaque `bg` in Rune's Color space.
    fn composite_over(fg: Color, bg: Color) -> Color {
        let a = fg.a.clamp(0.0, 1.0);
        Color {
            r: fg.r * a + bg.r * (1.0 - a),
            g: fg.g * a + bg.g * (1.0 - a),
            b: fg.b * a + bg.b * (1.0 - a),
            a: 1.0,
        }
    }

    #[test]
    fn every_symbol_resolves_to_a_distinct_glyph() {
        assert_eq!(SYMBOLS.len(), 32);
        let mut names = std::collections::HashSet::new();
        for s in SYMBOLS {
            let g = symbol_glyph(s.id);
            assert!(names.insert(g.name), "duplicate glyph for {}", s.id);
        }
    }

    #[test]
    fn all_ten_oklch_tints_meet_wcag_aa_contrast_in_dark_and_light() {
        let dark_k = theme::kit(true);
        let light_k = theme::kit(false);
        let dark_selected = composite_over(theme::selected_fill(&dark_k), dark_k.c.bg_deep);
        let light_selected = composite_over(theme::selected_fill(&light_k), light_k.c.bg_deep);

        for t in TINTS {
            let dc = tint_colors(t.id, true);
            for (name, bg) in [
                ("dark frame", dark_k.c.bg_deep),
                ("dark raised hover", dark_k.c.layer_02),
                ("dark selected", dark_selected),
            ] {
                let tile = composite_over(dc.fill, bg);
                let cr = theme::contrast(dc.ink, tile);
                assert!(cr >= 4.5, "{name} contrast for {} is {cr:.2} (< 4.5)", t.id);
            }

            let lc = tint_colors(t.id, false);
            for (name, bg) in [
                ("light sidebar", light_k.c.bg_deep),
                ("light raised hover", light_k.c.layer_02),
                ("light selected", light_selected),
                ("light card", light_k.c.layer_01),
            ] {
                let tile = composite_over(lc.fill, bg);
                let cr = theme::contrast(lc.ink, tile);
                assert!(cr >= 4.5, "{name} contrast for {} is {cr:.2} (< 4.5)", t.id);
            }
        }
    }
}
