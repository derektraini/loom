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

/// The four tiles differ in structure and in density range, not in pattern phase, so they
/// tell apart at the sidebar's 16 points (phase 4, R5.19).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pattern {
    /// A coarse check: blocks of dots, on and off, half the tile lit.
    Weave,
    /// A sparse diagonal: thin ribs a quarter of the tile.
    Twill,
    /// A dense gradient: never lighter than about a third, full at the bottom.
    Dusk,
    /// A ring: an empty centre and empty corners.
    Halo,
}

impl Pattern {
    pub const ALL: [Pattern; 4] = [Pattern::Weave, Pattern::Twill, Pattern::Dusk, Pattern::Halo];
}

/// The tile behind the dither patterns: Loom's indigo taken toward night.
fn night() -> Color {
    oklch(0.32, 0.08, 282.0)
}

/// The look of an id (an unknown id looks like the default).
pub fn look(id: &str) -> Look {
    match set::resolve(id).id {
        // Hues kept, chroma pulled toward the accent family (R5.19): quiet relatives of the
        // indigo rather than candy beside it. Before: teal 0.55/0.10, green 0.55/0.12, amber
        // 0.62/0.13, rose 0.56/0.17, slate 0.48/0.03 at hue 260.
        "letter-teal" => Look::Letter(oklch(0.52, 0.07, 195.0)),
        "letter-green" => Look::Letter(oklch(0.52, 0.07, 150.0)),
        "letter-amber" => Look::Letter(oklch(0.57, 0.08, 68.0)),
        "letter-rose" => Look::Letter(oklch(0.52, 0.09, 12.0)),
        "letter-slate" => Look::Letter(oklch(0.48, 0.035, 272.0)),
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

/// How much ink the dot at the cell `(c, r)` of an `n` x `n` grid carries (0 to 1). Three of the
/// tiles are drawn shapes (every dot on or off); the gradient is dithered.
pub fn cell(p: Pattern, c: usize, r: usize, n: usize) -> f32 {
    let (u, v) = ((c as f32 + 0.5) / n as f32, (r as f32 + 0.5) / n as f32);
    let on = |b: bool| if b { 1.0 } else { 0.0 };
    match p {
        Pattern::Weave => {
            let b = (n / 4).max(1);
            on((c / b + r / b) % 2 == 0)
        }
        Pattern::Twill => on((c + r) % 4 == 0),
        Pattern::Dusk => dither::dot(0.4 + 0.7 * v, c, r),
        Pattern::Halo => {
            let d = ((u - 0.5).powi(2) + (v - 0.5).powi(2)).sqrt();
            on((0.29..=0.5).contains(&d))
        }
    }
}

/// The dots of a tile at `size` points: each one's rect and its ink (alpha on the near-white).
pub fn tile_dots(size: f32, p: Pattern) -> Vec<([f32; 4], f32)> {
    // 8 x 8 dots at sidebar size, finer when shown larger.
    let n = if size < 24.0 { 8 } else { 12 };
    let inset = size * 0.12;
    let pitch = (size - inset * 2.0) / n as f32;
    let d = pitch * 0.82;
    let mut out = Vec::new();
    for r in 0..n {
        for c in 0..n {
            let a = cell(p, c, r, n);
            if a > 0.02 {
                out.push(([inset + c as f32 * pitch + (pitch - d) / 2.0, inset + r as f32 * pitch + (pitch - d) / 2.0, d, d], if p == Pattern::Dusk { 0.18 + 0.82 * a } else { a }));
            }
        }
    }
    out
}

fn tile_shape(size: f32, p: Pattern) -> Shape {
    let mut shape = tile(Shape::new(), size, night());
    for (rect, a) in tile_dots(size, p) {
        shape = shape.rounded_rect(rect, rect[2] / 2.0, ink().alpha(a));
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
        .child(text(format!("Now: {}.", spoken(&p.icon))).key("settings-icon-current").font(k.ty.small).color(k.c.text_muted))
}

fn choose(s: &mut UiState, id: &str) {
    if let Some(slug) = s.current.clone() {
        // Shown at once; the hub validates and stores it, and its echo confirms it.
        if let Some(p) = s.projects.iter_mut().find(|p| p.slug == slug) {
            p.icon = id.to_owned();
        }
        s.send(Command::UpdateProject { slug, patch: ProjectPatch { icon: Some(id.to_owned()), ..ProjectPatch::default() } });
        s.mark_saved("settings-icon");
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

    /// A tile rendered at `size` points to a `g` x `g` grid of ink coverage (0 to 1): each dot's
    /// area (a round dot covers a quarter less than its square) times its ink, spread over the
    /// grid cells its square overlaps.
    fn coverage(size: f32, p: Pattern, g: usize) -> Vec<f32> {
        let mut grid = vec![0.0f32; g * g];
        let cellw = size / g as f32;
        for (r, a) in tile_dots(size, p) {
            for gy in 0..g {
                for gx in 0..g {
                    let (x0, y0) = (gx as f32 * cellw, gy as f32 * cellw);
                    let ox = (r[0] + r[2]).min(x0 + cellw) - r[0].max(x0);
                    let oy = (r[1] + r[3]).min(y0 + cellw) - r[1].max(y0);
                    if ox > 0.0 && oy > 0.0 {
                        grid[gy * g + gx] += ox * oy * std::f32::consts::FRAC_PI_4 * a / (cellw * cellw);
                    }
                }
            }
        }
        grid
    }

    fn mean_diff(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<f32>() / a.len() as f32
    }

    /// The sidebar's avatar size, in points.
    const SIDEBAR: f32 = 16.0;
    /// Every pair of tiles differs by at least this much mean ink coverage per cell at the
    /// sidebar size, rendered at 2x (32 x 32 pixels; a pixel fully under a dot is 1.0, and a
    /// tile with every dot lit averages about 0.40)...
    const PIXEL_MARGIN: f32 = 0.12;
    /// ...and at a 4 x 4 glance (each cell a quarter of the tile a side), where pattern phase
    /// alone averages away and only structure and density range are left.
    const GLANCE_MARGIN: f32 = 0.06;

    #[test]
    fn the_dither_tiles_differ_in_structure_and_density_at_sidebar_size() {
        let pix: Vec<Vec<f32>> = Pattern::ALL.iter().map(|p| coverage(SIDEBAR, *p, 32)).collect();
        let glance: Vec<Vec<f32>> = Pattern::ALL.iter().map(|p| coverage(SIDEBAR, *p, 4)).collect();
        let mut pairs = Vec::new();
        for i in 0..4 {
            for j in i + 1..4 {
                let (dp, dg) = (mean_diff(&pix[i], &pix[j]), mean_diff(&glance[i], &glance[j]));
                println!("{:?} vs {:?}: pixel {dp:.3}, glance {dg:.3}", Pattern::ALL[i], Pattern::ALL[j]);
                pairs.push((i, j, dp, dg));
            }
        }
        for (i, j, dp, dg) in pairs {
            assert!(dp >= PIXEL_MARGIN, "{:?} and {:?} differ by {dp:.3} per pixel at {SIDEBAR} pt", Pattern::ALL[i], Pattern::ALL[j]);
            assert!(dg >= GLANCE_MARGIN, "{:?} and {:?} differ by {dg:.3} at a glance", Pattern::ALL[i], Pattern::ALL[j]);
        }
        // Density ranges: the diagonal is sparse (a quarter of the dots), the gradient dense, the
        // check and the ring at half (they differ in structure, which the margins above prove).
        let mean = |p: Pattern| { let c = coverage(SIDEBAR, p, 32); c.iter().sum::<f32>() / c.len() as f32 };
        for p in Pattern::ALL {
            println!("{p:?}: mean coverage {:.3}", mean(p));
        }
        assert!(mean(Pattern::Twill) * 1.5 < mean(Pattern::Weave).min(mean(Pattern::Halo)));
        assert!(mean(Pattern::Dusk) > mean(Pattern::Weave).max(mean(Pattern::Halo)) * 1.3);
        // The ring has an empty centre; the gradient is denser at the bottom than at the top.
        let lit = |c: usize, r: usize| cell(Pattern::Halo, c, r, 8) > 0.5;
        assert!((2..6).all(|r| (2..6).all(|c| !lit(c, r))), "the ring's middle four by four is empty");
        assert!(!lit(0, 0) && !lit(7, 0) && !lit(0, 7) && !lit(7, 7), "and so are its corners");
        assert!((0..8).filter(|i| lit(*i, 0) || lit(0, *i)).count() >= 2, "the ring reaches the edge");
        let d = &glance[2];
        assert!(d[12..16].iter().sum::<f32>() > d[0..4].iter().sum::<f32>() * 1.4, "{d:?}");
    }

    #[test]
    fn the_letter_marks_keep_their_hues_with_chroma_toward_the_accent_family() {
        // (id, hue before, chroma before): the phase 3 palette.
        let before = [("letter-teal", 195.0, 0.10), ("letter-green", 150.0, 0.12), ("letter-amber", 68.0, 0.13), ("letter-rose", 12.0, 0.17)];
        let lch = |id: &str| {
            let Look::Letter(c) = look(id) else { panic!("{id}") };
            let [l, a, b, _] = c.to_oklab();
            (l, a.hypot(b), b.atan2(a).to_degrees().rem_euclid(360.0))
        };
        let (_, accent_c, _) = lch("letter-indigo");
        for (id, hue, chroma) in before {
            let (l, c, h) = lch(id);
            let dh = (h - hue + 540.0).rem_euclid(360.0) - 180.0;
            assert!(dh.abs() < 3.0, "{id} keeps its hue: {h:.1} vs {hue}");
            assert!(c <= chroma * 0.75 && c <= accent_c * 0.6, "{id}: chroma {c:.3} (was {chroma}, accent {accent_c:.3})");
            assert!((0.48..=0.6).contains(&l), "{id}: lightness {l:.3} near the accent's");
        }
        // Slate leans to the accent's hue; the indigo is the accent itself.
        let (_, c, h) = lch("letter-slate");
        assert!(c < 0.05 && (h - 282.0).abs() < 15.0, "slate {c:.3} {h:.1}");
    }
}
