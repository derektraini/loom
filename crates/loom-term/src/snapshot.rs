//! Damage → plain row models.
//!
//! [`take`] copies only the damaged rows out of the `Term` (under the lock) into owned data. The
//! app then shapes them into `rune::GridRow`s with the lock released, and keeps the cached
//! `Rc<GridRow>` of every row that did not change. No Rune types appear here.

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::selection::SelectionRange;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{RenderableCursor, Term, TermDamage, TermMode, point_to_viewport};
use alacritty_terminal::vte::ansi::{self, CursorShape, NamedColor};

/// A colour as the app should resolve it: roles and ANSI slots go through Loom's terminal
/// palette; 256-colour and truecolor pass through.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Color {
    /// The default foreground (Ink).
    Fg,
    /// The default background (the pane plane).
    Bg,
    /// One of the 16 ANSI colours (8–15 are the bright ones).
    Ansi(u8),
    /// The xterm 256-colour cube and grey ramp (16–255).
    Indexed(u8),
    Rgb(u8, u8, u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Underline {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StyleFlags(u8);

impl StyleFlags {
    pub const NONE: Self = Self(0);
    pub const BOLD: Self = Self(1 << 0);
    pub const ITALIC: Self = Self(1 << 1);
    pub const DIM: Self = Self(1 << 2);
    pub const STRIKE: Self = Self(1 << 3);

    pub const fn contains(self, flag: Self) -> bool {
        (self.0 & flag.0) == flag.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl std::ops::BitOr for StyleFlags {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        self.union(rhs)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Style {
    pub fg: Color,
    pub flags: StyleFlags,
    pub underline: Underline,
    pub underline_color: Option<Color>,
}

impl Style {
    pub const fn bold(self) -> bool {
        self.flags.contains(StyleFlags::BOLD)
    }

    pub const fn italic(self) -> bool {
        self.flags.contains(StyleFlags::ITALIC)
    }

    pub const fn dim(self) -> bool {
        self.flags.contains(StyleFlags::DIM)
    }

    pub const fn strike(self) -> bool {
        self.flags.contains(StyleFlags::STRIKE)
    }
}

impl Default for Style {
    fn default() -> Self {
        Self {
            fg: Color::Fg,
            flags: StyleFlags::NONE,
            underline: Underline::None,
            underline_color: None,
        }
    }
}

/// A run of cells with one text style. `start..end` is a byte range into [`Row::text`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Run {
    pub col: u16,
    pub cols: u16,
    pub start: u32,
    pub end: u32,
    pub style: Style,
}

/// A run of cells with a non-default background.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Fill {
    pub col: u16,
    pub cols: u16,
    pub color: Color,
}

/// An OSC 8 hyperlink over a run of cells.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Link {
    pub col: u16,
    pub cols: u16,
    pub uri: String,
}

/// One screen row. Trailing blank cells with default style are trimmed from `text`/`runs`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Row {
    pub text: String,
    pub runs: Vec<Run>,
    pub fills: Vec<Fill>,
    /// Columns where a double-width character starts (it also covers `col + 1`).
    pub wide: Vec<u16>,
    pub links: Vec<Link>,
    /// The row continues on the next one (soft wrap).
    pub wrapped: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caret {
    Block,
    Underline,
    Beam,
    HollowBlock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub line: u16,
    pub col: u16,
    pub shape: Caret,
}

/// A selection in viewport coordinates, clamped to the screen, `start <= end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub start: (u16, u16),
    pub end: (u16, u16),
    pub block: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FrameModes(u8);

impl FrameModes {
    pub const NONE: Self = Self(0);
    pub const APP_CURSOR: Self = Self(1 << 0);
    pub const BRACKETED_PASTE: Self = Self(1 << 1);
    pub const ALT_SCREEN: Self = Self(1 << 2);

    pub const fn contains(self, mode: Self) -> bool {
        (self.0 & mode.0) == mode.0
    }

    pub const fn app_cursor(self) -> bool {
        self.contains(Self::APP_CURSOR)
    }

    pub const fn bracketed_paste(self) -> bool {
        self.contains(Self::BRACKETED_PASTE)
    }

    pub const fn alt_screen(self) -> bool {
        self.contains(Self::ALT_SCREEN)
    }

    fn from_term(mode: TermMode) -> Self {
        let mut bits = 0u8;
        if mode.contains(TermMode::APP_CURSOR) {
            bits |= Self::APP_CURSOR.0;
        }
        if mode.contains(TermMode::BRACKETED_PASTE) {
            bits |= Self::BRACKETED_PASTE.0;
        }
        if mode.contains(TermMode::ALT_SCREEN) {
            bits |= Self::ALT_SCREEN.0;
        }
        Self(bits)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub cols: u16,
    pub lines: u16,
    /// Every row is in `rows` (resize, scroll, clear, first frame).
    pub full: bool,
    /// Damaged rows as `(viewport line, row)`, top to bottom.
    pub rows: Vec<(u16, Row)>,
    /// `None` when the cursor is hidden or scrolled out of view.
    pub cursor: Option<Cursor>,
    pub selection: Option<Selection>,
    pub display_offset: usize,
    pub modes: FrameModes,
}

impl Frame {
    pub fn row(&self, line: u16) -> Option<&Row> {
        self.rows.iter().find(|(l, _)| *l == line).map(|(_, r)| r)
    }

    /// All row texts, joined with newlines (for tests and "Copy all output").
    pub fn text(&self) -> String {
        self.rows
            .iter()
            .map(|(_, r)| r.text.trim_end())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Read and reset the damage, then copy the damaged (or all, when `full`) rows.
pub fn take<T: EventListener>(term: &mut Term<T>, full: bool) -> Frame {
    let lines = term.screen_lines();
    let mut all = full;
    let mut damaged: Vec<usize> = Vec::new();
    match term.damage() {
        TermDamage::Full => all = true,
        TermDamage::Partial(it) => {
            if !all {
                damaged.extend(it.map(|d| d.line).filter(|l| *l < lines));
            }
        }
    }
    term.reset_damage();
    if all {
        damaged = (0..lines).collect();
    }
    damaged.sort_unstable();
    damaged.dedup();
    frame(term, all, &damaged)
}

fn viewport_cursor(c: RenderableCursor, offset: usize, screen: usize) -> Option<Cursor> {
    let shape = match c.shape {
        CursorShape::Hidden => return None,
        CursorShape::Block => Caret::Block,
        CursorShape::Underline => Caret::Underline,
        CursorShape::Beam => Caret::Beam,
        CursorShape::HollowBlock => Caret::HollowBlock,
    };
    point_to_viewport(offset, c.point)
        .filter(|p| p.line < screen)
        .map(|p| Cursor { line: p.line as u16, col: p.column.0 as u16, shape })
}

fn viewport_selection(s: SelectionRange, offset: usize, screen: usize, cols: usize) -> Option<Selection> {
    let top = Line(-(offset as i32));
    let bottom = Line(screen as i32 - 1 - offset as i32);
    if s.end.line < top || s.start.line > bottom {
        return None;
    }
    let start = if s.start.line < top { Point::new(top, Column(0)) } else { s.start };
    let end = if s.end.line > bottom { Point::new(bottom, Column(cols - 1)) } else { s.end };
    let v = |p: Point| {
        let vp = point_to_viewport(offset, p).unwrap_or_default();
        (vp.line as u16, vp.column.0 as u16)
    };
    Some(Selection { start: v(start), end: v(end), block: s.is_block })
}

fn frame<T: EventListener>(term: &Term<T>, full: bool, lines: &[usize]) -> Frame {
    let content = term.renderable_content();
    let offset = content.display_offset;
    let screen = term.screen_lines();
    let cols = term.columns();
    let colors = content.colors;
    let rows = lines.iter().map(|&v| (v as u16, row(term, colors, v, offset, cols))).collect();
    Frame {
        cols: cols as u16,
        lines: screen as u16,
        full,
        rows,
        cursor: viewport_cursor(content.cursor, offset, screen),
        selection: content.selection.and_then(|s| viewport_selection(s, offset, screen, cols)),
        display_offset: offset,
        modes: FrameModes::from_term(content.mode),
    }
}

fn color(c: ansi::Color, colors: &Colors) -> Color {
    let over = |i: usize| colors[i].map(|rgb| Color::Rgb(rgb.r, rgb.g, rgb.b));
    match c {
        ansi::Color::Spec(rgb) => Color::Rgb(rgb.r, rgb.g, rgb.b),
        ansi::Color::Indexed(i) => over(i as usize).unwrap_or(if i < 16 {
            Color::Ansi(i)
        } else {
            Color::Indexed(i)
        }),
        ansi::Color::Named(n) => {
            let i = n as usize;
            if let Some(c) = over(i) {
                return c;
            }
            match n {
                NamedColor::Background => Color::Bg,
                NamedColor::Foreground
                | NamedColor::BrightForeground
                | NamedColor::DimForeground
                | NamedColor::Cursor => Color::Fg,
                NamedColor::Black
                | NamedColor::Red
                | NamedColor::Green
                | NamedColor::Yellow
                | NamedColor::Blue
                | NamedColor::Magenta
                | NamedColor::Cyan
                | NamedColor::White
                | NamedColor::BrightBlack
                | NamedColor::BrightRed
                | NamedColor::BrightGreen
                | NamedColor::BrightYellow
                | NamedColor::BrightBlue
                | NamedColor::BrightMagenta
                | NamedColor::BrightCyan
                | NamedColor::BrightWhite => Color::Ansi(i as u8),
                // Dim ANSI colours: keep the base slot; the DIM flag carries the dimming.
                NamedColor::DimBlack
                | NamedColor::DimRed
                | NamedColor::DimGreen
                | NamedColor::DimYellow
                | NamedColor::DimBlue
                | NamedColor::DimMagenta
                | NamedColor::DimCyan
                | NamedColor::DimWhite => Color::Ansi((i - NamedColor::DimBlack as usize) as u8),
            }
        }
    }
}

fn style(cell: &Cell, colors: &Colors) -> (Style, Color) {
    let f = cell.flags;
    let (mut fg, mut bg) = (color(cell.fg, colors), color(cell.bg, colors));
    if f.contains(Flags::INVERSE) {
        std::mem::swap(&mut fg, &mut bg);
    }
    let underline = if f.contains(Flags::UNDERCURL) {
        Underline::Curly
    } else if f.contains(Flags::DOUBLE_UNDERLINE) {
        Underline::Double
    } else if f.contains(Flags::DOTTED_UNDERLINE) {
        Underline::Dotted
    } else if f.contains(Flags::DASHED_UNDERLINE) {
        Underline::Dashed
    } else if f.contains(Flags::UNDERLINE) {
        Underline::Single
    } else {
        Underline::None
    };
    let mut flags = StyleFlags::NONE;
    if f.contains(Flags::BOLD) {
        flags = flags | StyleFlags::BOLD;
    }
    if f.contains(Flags::ITALIC) {
        flags = flags | StyleFlags::ITALIC;
    }
    if f.contains(Flags::DIM) {
        flags = flags | StyleFlags::DIM;
    }
    if f.contains(Flags::STRIKEOUT) {
        flags = flags | StyleFlags::STRIKE;
    }
    let s = Style {
        fg,
        flags,
        underline,
        underline_color: cell.underline_color().map(|c| color(c, colors)),
    };
    (s, bg)
}

fn is_blank_cell(c: &Cell) -> bool {
    (c.c == ' ' || c.c == '\0')
        && c.bg == ansi::Color::Named(NamedColor::Background)
        && !c.flags.intersects(Flags::INVERSE | Flags::ALL_UNDERLINES | Flags::STRIKEOUT)
        && c.hyperlink().is_none()
}

fn push_row_cell(out: &mut Row, col: u16, cell: &Cell, colors: &Colors) {
    let (st, bg) = style(cell, colors);
    let start = out.text.len() as u32;
    if cell.flags.contains(Flags::HIDDEN) || cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) || cell.c == '\0' {
        out.text.push(' ');
    } else {
        out.text.push(cell.c);
        if let Some(zw) = cell.zerowidth() {
            out.text.extend(zw);
        }
    }
    if cell.flags.contains(Flags::WIDE_CHAR) {
        out.wide.push(col);
    }
    let end = out.text.len() as u32;
    match out.runs.last_mut() {
        Some(r) if r.style == st => {
            r.cols += 1;
            r.end = end;
        }
        _ => out.runs.push(Run { col, cols: 1, start, end, style: st }),
    }
    if bg != Color::Bg {
        match out.fills.last_mut() {
            Some(f) if f.color == bg && f.col + f.cols == col => f.cols += 1,
            _ => out.fills.push(Fill { col, cols: 1, color: bg }),
        }
    }
    if let Some(h) = cell.hyperlink() {
        match out.links.last_mut() {
            Some(l) if l.uri == h.uri() && l.col + l.cols == col => l.cols += 1,
            _ => out.links.push(Link { col, cols: 1, uri: h.uri().to_string() }),
        }
    }
}

fn row<T: EventListener>(term: &Term<T>, colors: &Colors, viewport: usize, offset: usize, cols: usize) -> Row {
    let grid = term.grid();
    let cells = &grid[Line(viewport as i32 - offset as i32)];
    let mut out = Row { wrapped: cells[Column(cols - 1)].flags.contains(Flags::WRAPLINE), ..Row::default() };
    // Trim trailing blanks that draw nothing.
    let used = (0..cols).rev().find(|&x| !is_blank_cell(&cells[Column(x)])).map_or(0, |x| x + 1);
    for x in 0..used {
        let cell = &cells[Column(x)];
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            // The right half of a wide char: widen the run and fill that began on its left.
            if let Some(r) = out.runs.last_mut() {
                r.cols += 1;
            }
            if let Some(f) = out.fills.last_mut().filter(|f| f.col + f.cols == x as u16) {
                f.cols += 1;
            }
            if let Some(l) = out.links.last_mut().filter(|l| l.col + l.cols == x as u16) {
                l.cols += 1;
            }
            continue;
        }
        push_row_cell(&mut out, x as u16, cell, colors);
    }
    out
}

/// The visible screen as text, one line per row, trailing blanks trimmed. Leaves damage alone.
pub fn screen_text<T: EventListener>(term: &Term<T>) -> String {
    let lines: Vec<usize> = (0..term.screen_lines()).collect();
    let f = frame(term, true, &lines);
    let mut s = f.text();
    s.truncate(s.trim_end().len());
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::vte::ansi::Processor;

    fn term(bytes: &[u8], cols: usize, lines: usize) -> Term<VoidListener> {
        let mut t = Term::new(Config::default(), &TermSize::new(cols, lines), VoidListener);
        let mut p: Processor = Processor::new();
        p.advance(&mut t, bytes);
        t
    }

    fn expected_ansi_runs() -> Vec<(&'static str, Style)> {
        let d = Style::default();
        vec![
            ("plain ", d),
            ("red", Style { fg: Color::Ansi(1), flags: StyleFlags::BOLD, ..d }),
            (" ", d),
            ("pink", Style { fg: Color::Indexed(200), flags: StyleFlags::ITALIC, underline: Underline::Single, ..d }),
            (" ", d),
            ("true", Style { fg: Color::Rgb(1, 2, 3), ..d }),
            (" ", d),
            ("inv", Style { fg: Color::Bg, ..d }),
            (" ", d),
            ("dim", Style { fg: Color::Ansi(10), flags: StyleFlags::DIM | StyleFlags::STRIKE, ..d }),
        ]
    }

    #[test]
    fn an_ansi_fixture_maps_to_colour_and_style_runs() {
        let fixture = b"plain \x1b[1;31mred\x1b[0m \x1b[3;4;38;5;200mpink\x1b[0m \x1b[38;2;1;2;3;44mtrue\x1b[0m \x1b[7minv\x1b[0m \x1b[2;9;92mdim\x1b[0m";
        let mut t = term(fixture, 60, 3);
        let f = take(&mut t, false);
        assert!(f.full, "the first frame is fully damaged");
        let r = f.row(0).unwrap();
        assert_eq!(r.text, "plain red pink true inv dim");
        let by_text: Vec<(&str, Style)> = r
            .runs
            .iter()
            .map(|x| (&r.text[x.start as usize..x.end as usize], x.style))
            .collect();
        assert_eq!(by_text, expected_ansi_runs());
        // Backgrounds: blue under "true", Ink under the inverse "inv".
        assert_eq!(
            r.fills,
            vec![
                Fill { col: 15, cols: 4, color: Color::Ansi(4) },
                Fill { col: 20, cols: 3, color: Color::Fg },
            ]
        );
        // Run columns line up with cells.
        assert_eq!((r.runs[1].col, r.runs[1].cols), (6, 3));
    }

    #[test]
    fn wide_cells_take_two_columns_and_one_char() {
        let mut t = term("a日b".as_bytes(), 10, 1);
        let r = take(&mut t, true).rows.remove(0).1;
        assert_eq!(r.text, "a日b");
        assert_eq!(r.wide, vec![1]);
        assert_eq!(r.runs.len(), 1);
        assert_eq!(r.runs[0].cols, 4, "a + 日(2) + b");
    }

    #[test]
    fn only_damaged_rows_come_back_after_the_first_frame() {
        let mut t = term(b"one\r\ntwo\r\nthree", 20, 5);
        let _ = take(&mut t, false);
        let mut p: Processor = Processor::new();
        p.advance(&mut t, b"\x1b[1;1Hzap");
        let f = take(&mut t, false);
        assert!(!f.full);
        let lines: Vec<u16> = f.rows.iter().map(|(l, _)| *l).collect();
        assert!(lines.contains(&0), "{lines:?}");
        assert!(
            !lines.contains(&1),
            "untouched row two must not be re-sent: {lines:?}"
        );
        assert_eq!(f.row(0).unwrap().text, "zap");
        assert_eq!(
            f.cursor,
            Some(Cursor {
                line: 0,
                col: 3,
                shape: Caret::Block
            })
        );
    }

    #[test]
    fn modes_follow_the_shell() {
        let mut t = term(b"\x1b[?1h\x1b[?2004h", 10, 2);
        let f = take(&mut t, false);
        assert!(f.modes.app_cursor() && f.modes.bracketed_paste() && !f.modes.alt_screen());
    }

    #[test]
    fn osc8_links_and_soft_wraps_are_reported() {
        let mut t = term(
            b"\x1b]8;;https://x.test\x1b\\link\x1b]8;;\x1b\\ abcdefgh",
            8,
            3,
        );
        let f = take(&mut t, true);
        let r0 = f.row(0).unwrap();
        assert_eq!(
            r0.links,
            vec![Link {
                col: 0,
                cols: 4,
                uri: "https://x.test".into()
            }]
        );
        assert!(r0.wrapped);
        assert_eq!(r0.text, "link abc");
        assert_eq!(f.row(1).unwrap().text, "defgh");
    }

    fn assert_frame_valid(f: &Frame) {
        assert!(f.cols > 0 && f.lines > 0, "empty frame: {}x{}", f.cols, f.lines);
        if f.full {
            assert_eq!(f.rows.len(), usize::from(f.lines), "full frame is missing rows");
        }
        for &(line, ref row) in &f.rows {
            assert!(line < f.lines, "row {line} >= lines {}", f.lines);
            let mut prev_col = 0u16;
            for run in &row.runs {
                let s = run.start as usize;
                let e = run.end as usize;
                assert!(s <= e && e <= row.text.len(), "run range {s}..{e} out of {}", row.text.len());
                assert!(row.text.is_char_boundary(s) && row.text.is_char_boundary(e));
                assert!(run.col >= prev_col, "runs out of order: {} < {prev_col}", run.col);
                assert!(run.col.saturating_add(run.cols) <= f.cols, "run overflow: {}+{} > {}", run.col, run.cols, f.cols);
                prev_col = run.col.saturating_add(run.cols);
            }
            for fill in &row.fills {
                assert!(fill.cols > 0 && fill.col.saturating_add(fill.cols) <= f.cols);
            }
            for link in &row.links {
                assert!(link.cols > 0 && link.col.saturating_add(link.cols) <= f.cols);
            }
            for &w in &row.wide {
                assert!(w.saturating_add(1) < f.cols, "wide cell at {w} overflows cols {}", f.cols);
            }
        }
        if let Some(c) = f.cursor {
            assert!(c.line < f.lines && c.col < f.cols, "cursor {c:?} out of {}x{}", f.cols, f.lines);
        }
    }

    #[test]
    #[should_panic(expected = "full frame is missing rows")]
    fn assert_frame_valid_rejects_a_full_frame_without_its_rows() {
        let mut f = take(&mut term(b"x", 4, 2), true);
        f.rows.clear();
        assert_frame_valid(&f);
    }

    #[test]
    fn hostile_escapes_invalid_utf8_and_absurd_params_yield_valid_frames() {
        let mixed = b"\x1b[<0;12;5M\x1b[?2026;1$y\x1b]11;rgb:1e/1e/1e\x1b\\\x1bP>|XTVERSION\x1b\\\x1b]8;;https://x.test\x1b\\link\x1b]8;;\x1b\\q";
        for cut in 0..=mixed.len() {
            let mut t = term(&mixed[..cut], 16, 3);
            assert_frame_valid(&take(&mut t, true));
        }
        let mut long_csi = vec![0x1b, b'['];
        long_csi.resize(320, b'9');
        long_csi.extend_from_slice(b"\x1b[0mOK");
        let cases: &[&[u8]] = &[
            b"\x1b[99999999999999999999999999;99999999999999999999mOK",
            b"\x1b[99999999999999999999H\x1b[99999999999999999999S\x1b[99999999999999999999@OK",
            b"\x80\xbf\xc0\xaf\xe0\x80\xed\xa0\x80\xf4\x90\x80\x80\xf5\x00\x07OK",
            b"\x1b]11;unterminated\x1b\\OK",
            b"\x1bPunterminated_dcs\x1b\\OK",
            &long_csi,
        ];
        for bytes in cases {
            let mut t = term(bytes, 12, 3);
            assert_frame_valid(&take(&mut t, true));
            assert!(screen_text(&t).contains("OK"), "recovery failed for {bytes:?}");
        }
    }

    #[test]
    fn chunk_split_invariance_matches_whole_stream() {
        let stream: &[u8] = concat!(
            "\x1b[1;38;2;12;34;56mhello\x1b[0m ",
            "a\u{65e5}b e\u{0301} ",
            "\x1b]8;;https://example.test\x1b\\click\x1b]8;;\x1b\\ ",
            "\x1b[?1049hALT\x1b[?1049l",
            "tail-wrap-0123456789\r\nline2",
        )
        .as_bytes();
        let mut raw = stream.to_vec();
        raw.extend_from_slice(b"\x80\xc0\xaf\x1b[31mred\x1b[0m");

        let mut whole_t = term(&raw, 12, 4);
        let expected = take(&mut whole_t, true);
        assert_frame_valid(&expected);

        for chunk_size in [1usize, 3, 7] {
            let mut t = Term::new(Config::default(), &TermSize::new(12, 4), VoidListener);
            let mut p: Processor = Processor::new();
            for chunk in raw.chunks(chunk_size) {
                p.advance(&mut t, chunk);
            }
            let got = take(&mut t, true);
            assert_frame_valid(&got);
            assert_eq!(got.rows, expected.rows, "chunk_size={chunk_size} rows diverged");
            assert_eq!(got.cursor, expected.cursor, "chunk_size={chunk_size} cursor diverged");
            assert_eq!(got.modes, expected.modes, "chunk_size={chunk_size} modes diverged");
        }
    }

    #[test]
    fn narrow_resize_with_wide_chars_and_links_preserves_invariants() {
        let payload = concat!(
            "\x1b[44m\u{65e5}\u{672c}\u{8a9e}\x1b[0m ",
            "\x1b]8;;https://x.test\x1b\\a\u{65e5}b\x1b]8;;\x1b\\ ",
            "e\u{0301} \u{1f469}\u{200d}\u{1f469}\u{200d}\u{1f467}\u{200d}\u{1f466}",
        )
        .as_bytes();
        let mut t = term(payload, 20, 4);
        assert_frame_valid(&take(&mut t, true));
        for &(cols, lines) in &[(2, 1), (3, 1), (4, 2), (2, 1), (20, 4)] {
            t.resize(TermSize::new(cols, lines));
            assert_frame_valid(&take(&mut t, true));
        }
    }

    fn xorshift64(state: &mut u64) -> u64 {
        let mut x = *state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *state = x;
        x
    }

    fn push_hostile_token(out: &mut Vec<u8>, rng: &mut u64) {
        const TOKENS: &[&[u8]] = &[
            b"\x1b[999999999999999999;999999999999999999m",
            b"\x1b[999999999999H",
            b"\x1b[?2004h",
            b"\x1b[?1049h",
            b"\x1b[?1049l",
            b"\x1b]8;;https://a.test\x1b\\x\x1b]8;;\x1b\\",
            b"\x1b]11;unterminated",
            b"\x1bP1234567890",
            b"\x80\xbf\xc0\xaf\xed\xa0\x80\xf4\x90\x80\x80\x00\x07",
            "\u{65e5}\u{672c}e\u{0301}".as_bytes(),
            b"\x1b[38;2;255;0;128;48;5;200mZ\x1b[0m",
            b"\r\n",
        ];
        let idx = (xorshift64(rng) as usize) % TOKENS.len();
        out.extend_from_slice(TOKENS[idx]);
    }

    #[test]
    fn deterministic_seeded_hostile_vt_stream_stays_valid() {
        let mut rng = 0x5eed_cafe_beef_1234u64;
        for seed in 0..32u64 {
            let mut corpus = Vec::with_capacity(512);
            for _ in 0..16 {
                push_hostile_token(&mut corpus, &mut rng);
            }
            let cols = 2 + ((xorshift64(&mut rng) as usize) % 24);
            let lines = 1 + ((xorshift64(&mut rng) as usize) % 8);
            let mut t = Term::new(Config::default(), &TermSize::new(cols, lines), VoidListener);
            let mut p: Processor = Processor::new();
            let mut pos = 0usize;
            while pos < corpus.len() {
                let step = (1 + ((xorshift64(&mut rng) as usize) % 7)).min(corpus.len() - pos);
                p.advance(&mut t, &corpus[pos..pos + step]);
                pos += step;
                assert_frame_valid(&take(&mut t, false));
            }
            p.advance(&mut t, b"\x1b\\\x1b[0m\x1b[?1049l\r\nSENTINEL");
            assert_frame_valid(&take(&mut t, true));
            assert!(
                screen_text(&t).contains("SE"),
                "seed {seed} ({cols}x{lines}) failed to recover"
            );
        }
    }
}
