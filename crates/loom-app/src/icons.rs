//! Project icons, drawn: the letter-mark (a project's initial woven from dots on a colored tile,
//! the way the launch mark and the app icon draw Loom's own L) and the dither tiles (Bayer
//! patterns from `dither.rs`). Geometry only: the initial is a dot matrix, never typed text, and
//! nothing is loaded from disk or the network. The set and its ids live in `loom_core::icons`.

use crate::dither;
use crate::state::UiState;
use loom_core::hub::{Command, ProjectPatch};
use loom_core::icons::{self as set, ICONS};
use loom_core::model::Project;
use rune::{Color, El, Shape, Tx, col, oklch, row, text};
use rune_kit::Kit;

/// Near-white ink for every tile (the app icon's mark color), in both themes: the tiles carry
/// their own color, so they read the same on a light or a dark sidebar.
fn ink() -> Color {
    oklch(0.985, 0.008, 282.0)
}

/// What an icon id draws.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Look {
    /// The letter-mark on a tile of this color.
    Letter(Color),
    /// A dither pattern on the night tile.
    Tile(Pattern),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pattern {
    /// Over-and-under cloth, the bottom of the launch illustration.
    Weave,
    /// Diagonal ribs.
    Twill,
    /// A top-to-bottom density ramp.
    Dusk,
    /// Dense at the centre, fading out.
    Halo,
}

/// The tile behind the dither patterns: Loom's indigo taken toward night.
fn night() -> Color {
    oklch(0.32, 0.08, 282.0)
}

/// The look of an id (an unknown id looks like the default).
pub fn look(id: &str) -> Look {
    match set::resolve(id).id {
        "letter-teal" => Look::Letter(oklch(0.55, 0.1, 195.0)),
        "letter-green" => Look::Letter(oklch(0.55, 0.12, 150.0)),
        "letter-amber" => Look::Letter(oklch(0.62, 0.13, 68.0)),
        "letter-rose" => Look::Letter(oklch(0.56, 0.17, 12.0)),
        "letter-slate" => Look::Letter(oklch(0.48, 0.03, 260.0)),
        "tile-weave" => Look::Tile(Pattern::Weave),
        "tile-twill" => Look::Tile(Pattern::Twill),
        "tile-dusk" => Look::Tile(Pattern::Dusk),
        "tile-halo" => Look::Tile(Pattern::Halo),
        // letter-indigo: the app's accent, the app icon's tile.
        _ => Look::Letter(oklch(0.52, 0.17, 282.0)),
    }
}

/// The spoken name of a project's icon ("Letter-mark, teal").
pub fn spoken(id: &str) -> &'static str {
    set::resolve(id).name
}

// ---- the letter-mark ---------------------------------------------------------------------------

/// A 5 x 7 dot matrix per character, one row per byte, the high of five bits on the left. These
/// are coordinates for dots, like `dither::mark_density`'s rectangles, not text.
fn matrix(c: char) -> Option<[u8; 7]> {
    Some(match c {
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'B' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        'D' => [0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        'F' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
        'G' => [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01111],
        'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'I' => [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        'J' => [0b00111, 0b00010, 0b00010, 0b00010, 0b00010, 0b10010, 0b01100],
        'K' => [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001],
        'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
        'N' => [0b10001, 0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        'Q' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101],
        'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'V' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        'W' => [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b10101, 0b01010],
        'X' => [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001],
        'Y' => [0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100],
        'Z' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111],
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111],
        '3' => [0b11111, 0b00010, 0b00100, 0b00010, 0b00001, 0b10001, 0b01110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        _ => return None,
    })
}

/// Whether the letter-mark's dot at `(col, row)` of the 5 x 7 matrix is lit.
pub fn lit(c: char, col: usize, row: usize) -> bool {
    matrix(c).is_some_and(|m| col < 5 && row < 7 && m[row] & (1 << (4 - col)) != 0)
}

/// The tile every icon sits on: a rounded square, the app icon's corner ratio.
fn tile(shape: Shape, size: f32, fill: Color) -> Shape {
    shape.rounded_rect([0.0, 0.0, size, size], size * 0.24, fill)
}

fn letter_shape(size: f32, initial: Option<char>, fill: Color) -> Shape {
    let mut shape = tile(Shape::new(), size, fill);
    let Some(c) = initial.filter(|c| matrix(*c).is_some()) else {
        // No letter to draw: Loom's own woven L, dithered as the launch screen draws it.
        let n = if size < 24.0 { 10 } else { 16 };
        let (inset, pitch) = (size * 0.14, size * 0.72 / n as f32);
        for c in 0..n {
            for r in 0..n {
                let a = dither::dot(dither::mark_density((c as f32 + 0.5) / n as f32, (r as f32 + 0.5) / n as f32), c, r);
                if a > 0.02 {
                    shape = shape.rect([inset + c as f32 * pitch, inset + r as f32 * pitch, pitch, pitch], ink().alpha(a));
                }
            }
        }
        return shape;
    };
    // The matrix fills about three quarters of the tile's height, centred.
    let pitch = size * 0.105;
    let (x0, y0) = ((size - pitch * 5.0) / 2.0, (size - pitch * 7.0) / 2.0);
    // Small icons close the gaps so the letter stays crisp; larger ones show the weave of dots,
    // with every unlit dot a faint ghost, like the strip's field.
    let small = size < 24.0;
    let d = if small { pitch * 0.94 } else { pitch * 0.84 };
    let r = if small { d * 0.22 } else { d * 0.5 };
    for row in 0..7 {
        for col in 0..5 {
            let on = lit(c, col, row);
            if !on && small {
                continue;
            }
            let color = if on { ink() } else { ink().alpha(0.1) };
            shape = shape.rounded_rect([x0 + col as f32 * pitch + (pitch - d) / 2.0, y0 + row as f32 * pitch + (pitch - d) / 2.0, d, d], r, color);
        }
    }
    shape
}

// ---- the dither tiles --------------------------------------------------------------------------

/// Density of a pattern at the cell `(c, r)` of an `n` x `n` grid.
pub fn density(p: Pattern, c: usize, r: usize, n: usize) -> f32 {
    let (u, v) = ((c as f32 + 0.5) / n as f32, (r as f32 + 0.5) / n as f32);
    match p {
        Pattern::Weave => {
            // Two-cell threads: weft over warp where the block parity says so.
            let over = (c / 2 + r / 2) % 2 == 0;
            if over { 0.92 } else { 0.28 }
        }
        Pattern::Twill => {
            let t = ((c + n - r % n) % 4) as f32;
            if t < 2.0 { 0.9 } else { 0.12 }
        }
        Pattern::Dusk => 0.08 + 0.9 * v,
        Pattern::Halo => {
            let d = ((u - 0.5).powi(2) + (v - 0.5).powi(2)).sqrt();
            (1.05 - d * 1.9).clamp(0.0, 1.0)
        }
    }
}

fn tile_shape(size: f32, p: Pattern) -> Shape {
    let mut shape = tile(Shape::new(), size, night());
    // 8 x 8 dots at sidebar size (exactly one Bayer matrix), finer when shown larger.
    let n = if size < 24.0 { 8 } else { 12 };
    let inset = size * 0.12;
    let pitch = (size - inset * 2.0) / n as f32;
    let d = pitch * 0.78;
    for r in 0..n {
        for c in 0..n {
            let a = dither::dot(density(p, c, r, n), c, r);
            if a > 0.02 {
                shape = shape.rounded_rect([inset + c as f32 * pitch + (pitch - d) / 2.0, inset + r as f32 * pitch + (pitch - d) / 2.0, d, d], d / 2.0, ink().alpha(0.18 + 0.82 * a));
            }
        }
    }
    shape
}

// ---- elements ----------------------------------------------------------------------------------

/// A project's icon at `size` points, for the project `name` (the letter-mark's initial).
/// Hidden from screen readers: where it matters, the element around it says its name.
pub fn icon(id: &str, name: &str, size: f32) -> El {
    let look = look(id);
    let initial = set::initial(name);
    rune::canvas_with(move |sz, _| {
        let s = sz[0].min(sz[1]);
        match look {
            Look::Letter(fill) => letter_shape(s, initial, fill),
            Look::Tile(p) => tile_shape(s, p),
        }
    })
    .size(size, size)
    // Named for tools and tests; hidden from screen readers, which hear the surrounding element.
    .label(set::resolve(id).name)
    .a11y_hidden()
}

/// A project's icon as the sidebar's 16 point avatar.
pub fn avatar(p: &Project) -> El {
    icon(&p.icon, &p.name, 16.0).key(format!("project-icon:{}", p.slug))
}

/// The icon picker in Settings > General: every built-in icon, the current one ringed.
pub fn picker(k: &Kit, p: &Project) -> El {
    let current = set::resolve(&p.icon).id;
    let mut letters = row().gap(6.0).center_y();
    let mut tiles = row().gap(6.0).center_y();
    for i in ICONS {
        let chosen = i.id == current;
        let id = i.id;
        // The ring is drawn (a border in the accent color); unchosen icons keep a clear border
        // of the same width so choosing never moves anything.
        let choice = k.interactive(
            row()
                .key(format!("settings-icon:{}", i.id))
                .size(40.0, 40.0)
                .center()
                .radius(12.0)
                .border(2.0, if chosen { k.c.text_accent } else { Color::TRANSPARENT })
                .hover(k.c.hover)
                .role("radio")
                .label(i.name)
                .help(i.name)
                .checked(chosen)
                .focusable(true)
                .press_scale(crate::theme::motion::PRESS_SCALE)
                .on_press_tx(move |s: &mut UiState, _: &mut Tx| choose(s, id))
                .child(icon(i.id, &p.name, 30.0)),
        );
        if i.id.starts_with("letter-") {
            letters = letters.child(choice);
        } else {
            tiles = tiles.child(choice);
        }
    }
    let caption = |t: &str| text(t.to_owned()).font(k.ty.text_xsmall).color(k.c.text_faint);
    col()
        .key("settings-icon")
        .w_full()
        .gap(8.0)
        .role("radiogroup")
        .label("Project icon")
        .child(
            row()
                .w_full()
                .gap(18.0)
                .items_start()
                .child(col().gap(4.0).child(caption("Letter-mark")).child(letters))
                .child(col().gap(4.0).child(caption("Dither tile")).child(tiles)),
        )
        .child(text(format!("Shown in the sidebar and the Overview: {}.", spoken(&p.icon))).key("settings-icon-current").font(k.ty.small).color(k.c.text_muted))
}

fn choose(s: &mut UiState, id: &str) {
    if let Some(slug) = s.current.clone() {
        // Shown at once; the hub validates and stores it, and its echo confirms it.
        if let Some(p) = s.projects.iter_mut().find(|p| p.slug == slug) {
            p.icon = id.to_owned();
        }
        s.send(Command::UpdateProject { slug, patch: ProjectPatch { icon: Some(id.to_owned()), ..ProjectPatch::default() } });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_id_has_a_look_and_unknown_ids_look_like_the_default() {
        for i in ICONS {
            match look(i.id) {
                Look::Letter(_) => assert!(i.id.starts_with("letter-"), "{}", i.id),
                Look::Tile(_) => assert!(i.id.starts_with("tile-"), "{}", i.id),
            }
        }
        assert_eq!(look(""), look(set::DEFAULT));
        assert_eq!(look("letter-plaid"), look(set::DEFAULT));
        assert_eq!(spoken("nonsense"), "Letter-mark, indigo");
        // Six distinct tile colors.
        let mut colors: Vec<String> = ICONS.iter().filter_map(|i| if let Look::Letter(c) = look(i.id) { Some(format!("{c:?}")) } else { None }).collect();
        colors.dedup();
        assert_eq!(colors.len(), 6);
    }

    #[test]
    fn every_letter_and_digit_has_a_distinct_dot_matrix() {
        let chars: Vec<char> = ('A'..='Z').chain('0'..='9').collect();
        let mut seen = std::collections::HashSet::new();
        for c in &chars {
            let m = matrix(*c).unwrap_or_else(|| panic!("{c} has no matrix"));
            assert!(m.iter().all(|r| *r < 32), "{c}: five columns only");
            let ink = m.iter().map(|r| r.count_ones()).sum::<u32>();
            assert!((7..=24).contains(&ink), "{c}: {ink} dots");
            assert!(seen.insert(m), "{c} is drawn like another character");
        }
        assert!(matrix('a').is_none() && matrix('-').is_none());
        // The L is the app icon's L: the stem and the foot.
        assert!((0..7).all(|r| lit('L', 0, r)) && (0..5).all(|c| lit('L', c, 6)) && !lit('L', 4, 0));
    }

    #[test]
    fn the_dither_tiles_are_distinct_and_have_ink_and_gaps() {
        let pats = [Pattern::Weave, Pattern::Twill, Pattern::Dusk, Pattern::Halo];
        let picture = |p: Pattern| (0..8).flat_map(|r| (0..8).map(move |c| dither::dot(density(p, c, r, 8), c, r) > 0.5)).collect::<Vec<bool>>();
        let mut seen = Vec::new();
        for p in pats {
            let pic = picture(p);
            let lit = pic.iter().filter(|b| **b).count();
            assert!((10..=54).contains(&lit), "{p:?}: {lit} of 64 dots lit");
            assert!(!seen.contains(&pic), "{p:?} looks like another tile");
            seen.push(pic);
        }
        // Dusk is a ramp: the bottom half is much denser than the top half.
        let lit_in = |rows: std::ops::Range<usize>| rows.flat_map(|r| (0..8).map(move |c| (c, r))).filter(|(c, r)| dither::dot(density(Pattern::Dusk, *c, *r, 8), *c, *r) > 0.5).count();
        assert!(lit_in(4..8) > lit_in(0..4) * 2, "{} {}", lit_in(0..4), lit_in(4..8));
    }
}
