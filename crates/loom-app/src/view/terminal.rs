//! The bottom terminal pane (DESIGN.md, Layout > Terminal pane): a 32 pt header and the shell's
//! screen as one `rune::grid`, under the centre page only.
//!
//! The header reads `[scope] [cwd · branch] [status] …… [Stop] [Clear] [⋯] [×]`. The grid draws
//! the shown session's rows from [`crate::terminal::Screen`], rebuilding a row's `GridRow` only
//! when what it draws changed (its text, the cursor or the selection on it, focus, theme). The
//! cursor is a static block in Focus Indigo while the grid has the keyboard, a 1 pt outline when
//! it does not, and never blinks.

use std::hash::{Hash, Hasher};
use std::rc::Rc;

use loom_term::ScopeKey;
use loom_term::snapshot::{Caret, Color as TColor, Row, Underline};
use rune::{Color, El, GridRow, ImePurpose, OptionAsAlt, Span, Transition, Tx, col, el, row, text};
use rune_kit::{Kit, Menu, MenuItem};

use crate::state::UiState;
use crate::terminal::{self, CWD_MENU_KEY, Hint, MENU_KEY, PANE_KEY, PaneId, ScopeLayout, Screen, SplitDir, SplitNode, StagedCopyReason, Status};
use crate::theme::{self, TermPalette};
use crate::trunc;

/// A terminal colour on Loom's palette: roles and ANSI slots through it, the xterm cube and grey
/// ramp and truecolor as they are.
pub fn color(p: &TermPalette, c: TColor) -> Color {
    match c {
        TColor::Fg => p.fg,
        TColor::Bg => p.bg,
        TColor::Ansi(i) => p.ansi[(i & 15) as usize],
        TColor::Indexed(i) if i >= 16 => {
            let [r, g, b] = loom_term::xterm_rgb(i);
            theme::srgb8(r, g, b)
        }
        TColor::Indexed(i) => p.ansi[(i & 15) as usize],
        TColor::Rgb(r, g, b) => theme::srgb8(r, g, b),
    }
}

/// Whether `c` is a combining mark that rides on the cell before it.
fn combining(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x200B..=0x200F | 0x20D0..=0x20FF | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F)
}

/// What one row draws besides its text.
#[derive(Clone, Copy, PartialEq)]
struct Extra {
    cursor: Option<(u16, Caret)>,
    focused: bool,
    selection: Option<(u16, u16)>,
}

/// Paint vector strokes for styled underlines (`Double`, `Curly`, `Dotted`, `Dashed`) onto `over`,
/// keeping `Single` on `Span::underline`.
fn apply_run_underline(
    mut span: Span,
    mut over: rune::Shape,
    r: &loom_term::snapshot::Run,
    cell: (f32, f32),
    ucol: Color,
) -> (Span, rune::Shape) {
    let (cw, ch) = cell;
    let x0 = r.col as f32 * cw;
    let x1 = (r.col + r.cols) as f32 * cw;
    let width = x1 - x0;
    match r.style.underline {
        Underline::None => {}
        Underline::Single => span = span.underline(ucol),
        Underline::Double if width > 0.0 => {
            let y_top = (ch - 3.0).max(0.5);
            let y_bot = (ch - 1.0).max(y_top + 2.0);
            over = over.rect([x0, y_top, width, 1.0], ucol).rect([x0, y_bot, width, 1.0], ucol);
        }
        Underline::Curly if width > 0.0 => {
            let period = cw.max(4.0);
            let step = (period / 4.0).clamp(1.0, 2.0);
            let cy = (ch - 1.75).max(1.5);
            let amp = 1.1;
            let mut pts = Vec::with_capacity((width / step).ceil() as usize + 2);
            let mut x = x0;
            while x < x1 {
                let y = cy + (x * std::f32::consts::TAU / period).sin() * amp;
                pts.push([x, y]);
                x += step;
            }
            pts.push([x1, cy + (x1 * std::f32::consts::TAU / period).sin() * amp]);
            over = over.stroke_with(pts, false, 1.0, rune::LineCap::Round, ucol);
        }
        Underline::Dotted if width > 0.0 => {
            let y = (ch - 2.0).max(0.0);
            let (dot, stride) = (1.5_f32, 3.0_f32);
            let mut x = x0;
            while x < x1 {
                let w = dot.min(x1 - x);
                if w > 0.25 {
                    over = over.rect([x, y, w, 1.0], ucol);
                }
                x += stride;
            }
        }
        Underline::Dashed if width > 0.0 => {
            let y = (ch - 2.0).max(0.0);
            let dash = (cw * 0.55).clamp(3.0, 5.0);
            let stride = dash + (cw * 0.45).clamp(2.0, 4.0);
            let mut x = x0;
            while x < x1 {
                let w = dash.min(x1 - x);
                if w > 0.25 {
                    over = over.rect([x, y, w, 1.0], ucol);
                }
                x += stride;
            }
        }
        Underline::Double | Underline::Curly | Underline::Dotted | Underline::Dashed => {}
    }
    (span, over)
}

struct RowOverlay<'a> {
    spans: &'a mut Vec<Span>,
    fills: &'a mut Vec<(u16, u16, Color)>,
    pinned: &'a mut Vec<(u16, String, Color)>,
    over: &'a mut rune::Shape,
}

fn apply_cursor_and_preedit(
    p: &TermPalette,
    cell: (f32, f32),
    x: Extra,
    preedit: &str,
    cell_bytes: &[Option<(usize, usize)>],
    out: RowOverlay<'_>,
) {
    let Some((c, shape)) = x.cursor else { return };
    let (cw, ch) = cell;
    let RowOverlay { spans, fills, pinned, over } = out;
    let rect = [c as f32 * cw, 0.0, cw, ch];
    match (x.focused, shape) {
        (true, Caret::Block | Caret::HollowBlock) if preedit.is_empty() => {
            fills.push((c, c + 1, p.cursor));
            if let Some(Some((a, b))) = cell_bytes.get(c as usize) {
                spans.push(Span::new(*a, *b).color(p.cursor_text));
            }
        }
        (true, Caret::Beam) => *over = std::mem::take(over).rect([rect[0], 0.0, 2.0, ch], p.cursor),
        (true, Caret::Underline) => *over = std::mem::take(over).rect([rect[0], ch - 2.0, cw, 2.0], p.cursor),
        (true, _) => {}
        (false, _) => {
            let (x0, x1, y1) = (rect[0] + 0.5, rect[0] + cw - 0.5, ch - 0.5);
            *over = std::mem::take(over).stroke(vec![[x0, 0.5], [x1, 0.5], [x1, y1], [x0, y1], [x0, 0.5]], 1.0, p.cursor);
        }
    }
    if !preedit.is_empty() {
        let w = preedit.chars().count().max(1) as f32;
        fills.push((c, c + w as u16, p.bg));
        pinned.push((c, preedit.to_owned(), p.fg));
        *over = std::mem::take(over).rect([rect[0], ch - 1.5, w * cw, 1.0], p.cursor);
    }
}

/// Shape one screen row into a `GridRow`.
fn build(raw: &Row, p: &TermPalette, cw: f32, ch: f32, x: Extra, preedit: &str) -> GridRow {
    let style = theme::term_style();
    let mut line = String::with_capacity(raw.text.len());
    let mut spans: Vec<Span> = Vec::with_capacity(raw.runs.len() + 1);
    let mut pinned: Vec<(u16, String, Color)> = Vec::new();
    let mut over = rune::Shape::new();
    let mut cell_bytes: Vec<Option<(usize, usize)>> = Vec::new();
    for r in &raw.runs {
        let c = color(p, r.style.fg);
        let fg = if r.style.dim() { c.mix(p.bg, 0.35) } else { c };
        let start = line.len();
        let mut colno = r.col;
        for ch_c in raw.text[r.start as usize..r.end as usize].chars() {
            if combining(ch_c) && !line.is_empty() {
                line.push(ch_c);
                continue;
            }
            if raw.wide.contains(&colno) {
                pinned.push((colno, ch_c.to_string(), fg));
                line.push_str("  ");
                colno += 2;
            } else {
                let b = line.len();
                line.push(ch_c);
                while cell_bytes.len() <= colno as usize {
                    cell_bytes.push(None);
                }
                cell_bytes[colno as usize] = Some((b, line.len()));
                colno += 1;
            }
        }
        let mut span = Span::new(start, line.len()).color(fg);
        if r.style.bold() { span = span.bold(); }
        if r.style.italic() { span = span.italic(); }
        let ucol = r.style.underline_color.map_or(fg, |u| color(p, u));
        (span, over) = apply_run_underline(span, over, r, (cw, ch), ucol);
        spans.push(span);
        if r.style.strike() {
            let y = (ch * 0.55).round();
            over = over.line([r.col as f32 * cw, y], [(r.col + r.cols) as f32 * cw, y], 1.0, rune::LineCap::Butt, fg);
        }
    }
    let mut fills: Vec<(u16, u16, Color)> = raw.fills.iter().map(|f| (f.col, f.col + f.cols, color(p, f.color))).collect();
    if let Some((a, b)) = x.selection {
        fills.push((a, b, p.selection));
    }
    apply_cursor_and_preedit(p, (cw, ch), x, preedit, &cell_bytes, RowOverlay { spans: &mut spans, fills: &mut fills, pinned: &mut pinned, over: &mut over });
    let mut out = GridRow::new(line, spans, style).wraps(raw.wrapped);
    for (a, b, c) in fills { out = out.fill(a, b, c); }
    for (colno, t, c) in pinned {
        let w = if t.chars().count() > 1 { t.chars().count() as u16 } else { 2 };
        out = out.cell(colno, w, t, style, c);
    }
    if !over.is_empty() { out = out.shape(over); }
    out
}

/// The grid's rows, reusing every row whose inputs did not change.
fn rows(scr: &Screen, p: &TermPalette, cw: f32, ch: f32, focused: bool, preedit: &str) -> Vec<Rc<GridRow>> {
    let sel = scr.selection;
    scr.slots
        .iter()
        .enumerate()
        .map(|(i, slot)| {
            let i16 = i as u16;
            let cursor = scr.cursor.filter(|c| c.line == i16).map(|c| (c.col, c.shape));
            let selection = sel.and_then(|s| {
                if i16 < s.start.0 || i16 > s.end.0 {
                    return None;
                }
                let a = if i16 == s.start.0 { s.start.1 } else { 0 };
                let b = if i16 == s.end.0 { s.end.1 + 1 } else { scr.cols };
                (b > a).then_some((a, b))
            });
            let x = Extra { cursor, focused, selection };
            let pre = if cursor.is_some() { preedit } else { "" };
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (slot.stamp, cursor.map(|(c, s)| (c, s as u8)), focused, selection, pre, p.bg.r.to_bits(), p.fg.r.to_bits(), cw.to_bits()).hash(&mut h);
            let key = h.finish();
            if let Some((k, r)) = slot.built.borrow().as_ref()
                && *k == key
            {
                return r.clone();
            }
            let r = Rc::new(build(&slot.raw, p, cw, ch, x, pre));
            *slot.built.borrow_mut() = Some((key, r.clone()));
            r
        })
        .collect()
}

struct PaneCtx<'a> { p: &'a TermPalette, cw: f32, ch: f32, base: Option<&'a ScopeKey>, active_pane: PaneId, leaves: &'a [PaneId] }

/// Render one leaf terminal pane inside the bottom terminal card.
fn leaf_pane(s: &UiState, k: &Kit, ctx: &PaneCtx<'_>, pane: PaneId, is_split: bool) -> El {
    let key = ctx.base.map(|b| b.with_pane(pane));
    let is_active = pane == ctx.active_pane;
    // Solid Focus Indigo block cursor is bound strictly to `focus_within` (driven by Rune's
    // `tx.focus_within(PANE_KEY)`) + active grid focus + window focus, so the cursor never
    // promises terminal keyboard capture when shortcuts would route elsewhere.
    let pane_focused = s.terminal.focus.within && s.terminal.focus.grid && s.window.focused && is_active;
    let scr = key
        .as_ref()
        .and_then(|k| s.terminal.screen_for(k))
        .or_else(|| is_active.then(|| s.terminal.screen()).flatten());
    let grid_key = terminal::pane_grid_key(pane);
    let screen_key = if pane == 0 { "terminal-screen".to_owned() } else { format!("terminal-screen:{pane}") };
    let ime_key = if pane == 0 { "terminal-ime".to_owned() } else { format!("terminal-ime:{pane}") };
    let (cw, ch) = (ctx.cw, ctx.ch);
    let pos = ctx.leaves.iter().position(|&id| id == pane).unwrap_or(0) + 1;

    let mut body = col().key(grid_key).w_full().h_full().grow(1.0).min_w(0.0).min_h(0.0).clip_rounded(0.0).pl(theme::TERM_PAD_X).pr(theme::TERM_PAD_X).pt(theme::TERM_PAD_TOP);
    if let Some(scr) = scr {
        let preedit = if pane_focused { s.terminal.preedit.as_str() } else { "" };
        let rs = rows(scr, ctx.p, cw, ch, pane_focused, preedit);
        let lines = rs.len() as f32;
        let mut g = rune::grid(scr.cols, cw, ch, rs).key(screen_key).w(scr.cols as f32 * cw).h(lines * ch).label(if is_split { format!("Terminal pane {pos} output") } else { "Terminal output".to_owned() });
        if let Some(c) = scr.cursor { g = g.grid_caret(c.col, c.line); }
        let mut g = col().child(g);
        // ⌥ acts as Meta according to `s.terminal.option_as_alt` (`Both`, `Left`, or `Off`).
        // The caret mounts even when the program hid the cursor, so ⌥ never changes meaning under it.
        if pane_focused {
            let (col, line) = scr.cursor.map_or((0, 0), |c| (c.col, c.line));
            g = g.child(el().key(ime_key).pin(Some(col as f32 * cw), Some(line as f32 * ch), None, None).size(cw, ch).ime_cursor().ime_purpose(ImePurpose::Terminal).ime_option_as_alt_mode(ime_option_as_alt(s.terminal.option_as_alt)).a11y_hidden());
        }
        if is_split && !is_active { g = g.opacity(0.72); }
        body = body.child(g);
    } else if is_active && s.terminal.status == Status::FolderRemoved {
        body = body.child(text("This folder is no longer on disk.").key("terminal-folder-removed").font(k.ty.small).color(k.c.text_muted).wrap());
    } else if key.as_ref().is_some_and(|k| s.terminal.ended_resolved.contains(k)) {
        body = body.child(text("Session ended when this thread resolved. Press Return to start a new shell.").key("terminal-ended-resolved").font(k.ty.small).color(k.c.text_muted).wrap());
    } else if let Some(err) = key.as_ref().and_then(|k| s.terminal.error_for(k)) {
        body = body.child(text(format!("The shell did not start: {err}")).key("terminal-error").font(k.ty.small).color(k.c.danger.icon).wrap());
    }

    if is_split {
        body = body.hover_group().child(
            el().key(format!("terminal-pane-close:{pane}")).pin(None, Some(4.0), Some(6.0), None).size(20.0, 20.0).center().radius(k.radius.sm).fill(ctx.p.bg).hover_fill(k.c.surface_raised).group_opacity(0.0, 1.0)
                .focusable(true).role("button").label(format!("Close terminal pane {pos}")).help("Close pane · ⌘W").cursor(rune::Cursor::Pointer)
                .on_press(move |s: &mut UiState, tx: &mut Tx| { terminal::close_pane(s, pane, tx); })
                .child(rune::icon(&rune_kit::glyphs::CLOSE, 11.0).color(k.c.text_faint).a11y_hidden()).press_scale(theme::motion::PRESS_SCALE),
        );
    }
    body.focusable(true).role("terminal").label(if is_split { format!("Terminal pane {pos}") } else { "Terminal".to_owned() }).cursor(rune::Cursor::Text)
        .on_physical_input(terminal::physical_input)
        .on_key(terminal::key)
        .on_focus_change(move |s: &mut UiState, f: bool, tx: &mut Tx| terminal::on_pane_focus(s, pane, f, tx))
        .on_drag(move |s: &mut UiState, d: &mut rune::Drag, tx: &mut Tx| terminal::drag_pane(s, pane, d, tx))
        .on_wheel(move |s: &mut UiState, w: rune::WheelEvent, _: &mut Tx| { terminal::wheel_pane(s, pane, &w); true })
        .on_pointer_move_local(move |s: &mut UiState, p: rune::PointerEvent, tx: &mut Tx| terminal::hover_pane(s, pane, &p, tx))
        .on_secondary_press(move |s: &mut UiState, at: rune::PointerPress, tx: &mut Tx| terminal::open_context_for(s, pane, at, tx))
        .on_layout(move |s: &mut UiState, r: [f32; 4]| { s.terminal.cell = (cw, ch); terminal::fit_pane(s, pane, r); })
}

/// Recursively render a scope's binary split tree inside the terminal pane.
fn split_tree(s: &UiState, k: &Kit, ctx: &PaneCtx<'_>, node: &SplitNode, is_split: bool) -> El {
    match node {
        SplitNode::Leaf(pane) => leaf_pane(s, k, ctx, *pane, is_split),
        SplitNode::Split { id, dir, ratio, first, second } => {
            let split_id = *id;
            let a = split_tree(s, k, ctx, first, true);
            let b = split_tree(s, k, ctx, second, true);
            let (sp, min, label) = match dir {
                SplitDir::Right => (rune_kit::shell::SplitPane::horizontal(*ratio, a, b), terminal::SPLIT_MIN_W, format!("Resize vertical terminal split {split_id}")),
                SplitDir::Down => (rune_kit::shell::SplitPane::vertical(*ratio, a, b), terminal::SPLIT_MIN_H, format!("Resize horizontal terminal split {split_id}")),
            };
            sp.key(format!("terminal-split:{split_id}")).min_sizes(min, min).divider_width(1.0).handle_size(6.0)
                .divider_color(k.c.border_muted).active_color(k.c.text_accent).label(label)
                .on_change(move |s: &mut UiState, r: f32| terminal::set_split_ratio(s, split_id, r))
                .on_double_press(move |s: &mut UiState| terminal::reset_split_ratio(s, split_id)).build(k)
        }
    }
}

/// The pane: header and grid (or split tree) on the terminal plane, with 18 pt corners and an
/// 8 pt gap above. `reduced` off: it fades and rises in (a pointer open; a keyboard open is
/// instant). Under Reduce Motion it never moves: Rune leaves only a short crossfade.
pub fn pane(s: &UiState, k: &Kit, layer: &mut Vec<El>, reduced: bool) -> El {
    let p = theme::terminal_palette(k);
    let style = theme::term_style();
    let cw = rune::text::measure("0", &[], style, None).0.max(1.0);
    let ch = theme::TERM_CELL_H;
    let base = terminal::scope(s).map(|sc| sc.key);
    let default_layout = ScopeLayout::single();
    let layout = base.as_ref().and_then(|b| s.terminal.layout(b)).unwrap_or(&default_layout);
    let leaves = layout.leaves();
    let is_split = leaves.len() > 1;
    let ctx = PaneCtx { p: &p, cw, ch, base: base.as_ref(), active_pane: layout.active, leaves: &leaves };
    let body = split_tree(s, k, &ctx, &layout.root, is_split);
    context_menu(s, k, layer);
    let card = col()
        .key("terminal-card")
        .w_full()
        .h_full()
        .min_h(0.0)
        .radius(theme::PANE_RADIUS)
        .fill(p.bg)
        .clip_rounded(theme::PANE_RADIUS)
        .role("none")
        .focusable(false)
        .press_on_down()
        .on_press(terminal::focus_active)
        .child(header(s, k, layer))
        .child(body);
    let mut root = col()
        .key(PANE_KEY)
        .w_full()
        .h_full()
        .min_h(0.0)
        .on_focus_within_change(|s: &mut UiState, within: bool, tx: &mut Tx| terminal::on_within_focus(s, within, tx))
        .on_mount(|s: &mut UiState, tx: &mut Tx| {
            if std::mem::take(&mut s.terminal.want_focus) {
                terminal::focus_active(s, tx);
            }
        })
        .child(card);
    if !reduced {
        root = root.transition(Transition::offset(0.0, 6.0).combined(Transition::opacity())).transition_motion(theme::motion::ease_out(theme::motion::CARD), theme::motion::ease_out(theme::motion::CARD * theme::motion::EXIT_RATIO));
    }
    root
}

/// `~/…` for a folder under the home folder.
fn tilde(path: &std::path::Path) -> String {
    let p = path.to_string_lossy().into_owned();
    match std::env::var("HOME") {
        Ok(h) if !h.is_empty() && p.starts_with(&h) => format!("~{}", &p[h.len()..]),
        _ => p,
    }
}

fn header_status_display(s: &UiState, k: &Kit) -> Option<(String, Color, rune::TextStyle)> {
    match &s.terminal.hint {
        Some(Hint::Staged) => Some(("Staged · review, then press Return".to_owned(), k.c.warning.icon, k.ty.text_xsmall_medium)),
        Some(Hint::StagedCopied(StagedCopyReason::Multiline)) => {
            Some(("Copied · bracketed paste is off, so pasting would run it".to_owned(), k.c.warning.icon, k.ty.text_xsmall_medium))
        }
        Some(Hint::StagedCopied(StagedCopyReason::ControlChars)) => {
            Some(("Copied · contains control characters, not typed into shell".to_owned(), k.c.warning.icon, k.ty.text_xsmall_medium))
        }
        Some(Hint::BusyCopied(job)) => Some((format!("Busy: {job} · command copied"), k.c.text_muted, k.ty.text_xsmall)),
        None => terminal::status_words(&s.terminal.status).map(|words| {
            let ink = match &s.terminal.status {
                Status::Busy(_) => k.c.text_accent,
                Status::Idle | Status::Exited(Some(0)) | Status::Exited(None) | Status::FolderRemoved => k.c.text_muted,
                Status::Exited(Some(_)) => k.c.danger.icon,
            };
            (words, ink, k.ty.text_xsmall)
        }),
    }
}

fn header(s: &UiState, k: &Kit, layer: &mut Vec<El>) -> El {
    let sc = terminal::scope(s);
    let name = sc.as_ref().map_or_else(|| "Terminal".to_owned(), |sc| sc.name.clone());
    let label = text(name.clone()).key("terminal-scope").font(k.ty.text_xsmall_medium).color(k.c.text_base);
    let label = match s.open_thread.as_deref() {
        Some(tid) if sc.is_some() => trunc::thread_title(label, trunc::Mode::End(1), &name, tid),
        _ => trunc::end(label, name.clone()),
    }
    .shrink()
    .min_w(rune::text::measure(&name, &[], k.ty.text_xsmall_medium, None).0.min(160.0))
    .max_w(220.0);
    let mut h = row().key("terminal-header").w_full().h(theme::TERM_HEADER).min_h(theme::TERM_HEADER).pl(14.0).pr(6.0).gap(8.0).center_y().child(label);
    if let Some(sc) = &sc {
        let cwd = tilde(&sc.cwd);
        let multi_repo = s.open_thread.is_none() && s.screen != crate::state::Screen::Review && s.project().is_some_and(|p| p.repos.len() > 1);
        if multi_repo {
            h = h.child(cwd_menu(s, k, &cwd, &sc.cwd, layer));
        } else {
            h = h.child(trunc::middle(text(cwd.clone()).key("terminal-cwd").font(theme::mono(k.ty.text_xsmall)).color(k.c.text_muted), cwd).shrink().min_w(0.0));
        }
        if let Some(b) = &sc.branch {
            let min_b = rune::text::measure(b, &[], theme::mono(k.ty.text_xsmall), None).0.min(96.0);
            h = h.child(text("·").font(k.ty.text_xsmall).color(k.c.text_faint).a11y_hidden()).child(trunc::middle(theme::tech(k, b.clone()).key("terminal-branch"), b.clone()).shrink().min_w(min_b));
        }
    }
    let busy = matches!(s.terminal.status, Status::Busy(_));
    if let Some((words, ink, font)) = header_status_display(s, k) {
        h = h.child(trunc::end(text(words.clone()).key("terminal-status").font(font).color(ink).live_region(rune::LiveRegion::Polite), words).shrink().min_w(0.0));
    }
    if let Some(sc) = &sc {
        let active_tid = if s.screen == crate::state::Screen::Review {
            s.review.as_ref().map(|r| r.tid.as_str()).or(s.open_thread.as_deref())
        } else {
            s.open_thread.as_deref()
        };
        let port_offset = active_tid.and_then(|tid| s.thread(tid)).and_then(|t| t.port_offset());
        if let Some(chip) = super::ports::chip_and_popover(s, k, "terminal-ports", sc.key.base().as_str(), port_offset, layer) {
            h = h.child(chip);
        }
    }
    h = h.child(el().grow(1.0).min_w(0.0));
    if busy {
        h = h.child(theme::icon_button(k, &theme::STOP, "Stop").help("Stop · sends ⌃C").on_press(terminal::interrupt).build().key("terminal-stop"));
    }
    h = h.child(theme::icon_button(k, &theme::CLEAR, "Clear").help("Clear the screen and scrollback").on_press(terminal::clear).build().key("terminal-clear"));
    h = h.child(menu(s, k, layer));
    h.child(theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Hide terminal").help("Hide terminal · ⌘J · the shell keeps running").on_press(terminal::hide).build().key("terminal-hide"))
}

/// Multi-repo Coordinator cwd switcher: picks which repository's persistent shell the pane shows.
fn cwd_menu(s: &UiState, k: &Kit, cwd_label: &str, active_cwd: &std::path::Path, layer: &mut Vec<El>) -> El {
    let Some(p) = s.project() else { return el() };
    let slug = p.slug.clone();
    let open = s.open_menu.as_deref() == Some(CWD_MENU_KEY);
    let trigger = row()
        .key("terminal-cwd")
        .h(24.0)
        .px(6.0)
        .gap(4.0)
        .center_y()
        .radius(k.radius.sm)
        .hover_fill(k.c.surface_raised)
        .focusable(true)
        .role("button")
        .label(format!("Switch repository shell · {cwd_label}"))
        .help(format!("Switch repository shell · {cwd_label}"))
        .has_popup(rune::HasPopup::Menu)
        .expanded(open)
        .cursor(rune::Cursor::Pointer)
        .on_press(|s: &mut UiState| {
            s.open_menu = if s.open_menu.as_deref() == Some(CWD_MENU_KEY) { None } else { Some(CWD_MENU_KEY.into()) };
        })
        .child(trunc::middle(text(cwd_label.to_owned()).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_muted), cwd_label.to_owned()).shrink().min_w(0.0))
        .child(rune::icon(&theme::CHEVRON_DOWN, 12.0).color(k.c.text_faint).a11y_hidden())
        .press_scale(theme::motion::PRESS_SCALE)
        .shrink()
        .min_w(0.0);
    let mut m = Menu::new("terminal-cwd-menu-list").label("Switch repository shell").trigger(trigger).open(open).placement(rune_kit::Placement::BottomStart).boundary("main-pane").min_width(224.0).on_close(|s: &mut UiState| s.open_menu = None);
    for r in &p.repos {
        let is_current = std::path::Path::new(&r.path) == active_cwd;
        let repo_name = r.name.clone();
        let slug_c = slug.clone();
        let path_label = tilde(std::path::Path::new(&r.path));
        let mut item = MenuItem::new(r.name.clone())
            .key(format!("terminal-cwd-repo:{}", r.name))
            .help(path_label)
            .on_select(move |s: &mut UiState| {
                s.open_menu = None;
                terminal::set_coord_repo(s, &slug_c, &repo_name);
            });
        if is_current {
            item = item.checked(true);
        }
        m = m.item(item);
    }
    m.build(k, layer)
}

fn ime_option_as_alt(mode: loom_core::model::TerminalOptionAsAlt) -> OptionAsAlt {
    match mode {
        loom_core::model::TerminalOptionAsAlt::Both => OptionAsAlt::Both,
        loom_core::model::TerminalOptionAsAlt::Left => OptionAsAlt::Left,
        loom_core::model::TerminalOptionAsAlt::Off => OptionAsAlt::None,
    }
}

fn option_as_alt_desc(mode: loom_core::model::TerminalOptionAsAlt) -> &'static str {
    match mode {
        loom_core::model::TerminalOptionAsAlt::Both => "Both Option keys send Meta",
        loom_core::model::TerminalOptionAsAlt::Left => "Left Option sends Meta · Right Option composes",
        loom_core::model::TerminalOptionAsAlt::Off => "Option keys compose characters",
    }
}

fn menu_with_splits(mut m: Menu, is_split: bool) -> Menu {
    m = m
        .item(MenuItem::new("Split right").key("terminal-menu-split-right").shortcut("⌘D").help("Split the active terminal pane vertically to the right").on_select_tx(|s: &mut UiState, tx: &mut Tx| {
            s.open_menu = None;
            terminal::split(s, SplitDir::Right, tx);
        }))
        .item(MenuItem::new("Split down").key("terminal-menu-split-down").shortcut("⇧⌘D").help("Split the active terminal pane horizontally below").on_select_tx(|s: &mut UiState, tx: &mut Tx| {
            s.open_menu = None;
            terminal::split(s, SplitDir::Down, tx);
        }));
    if is_split {
        m = m.item(MenuItem::new("Close pane").key("terminal-menu-close-pane").shortcut("⌘W").help("Close the active terminal pane").on_select_tx(|s: &mut UiState, tx: &mut Tx| {
            s.open_menu = None;
            if let Some(pane) = terminal::active_pane_id(s) {
                terminal::close_pane(s, pane, tx);
            }
        }));
    }
    m
}

fn menu(s: &UiState, k: &Kit, layer: &mut Vec<El>) -> El {
    let open = s.open_menu.as_deref() == Some(MENU_KEY);
    let trigger = theme::icon_button(k, &theme::DOTS, "Terminal actions")
        .expanded(open)
        .on_press(|s: &mut UiState| s.open_menu = if s.open_menu.as_deref() == Some(MENU_KEY) { None } else { Some(MENU_KEY.into()) })
        .build()
        .key("terminal-menu");
    let busy = match &s.terminal.status {
        Status::Busy(job) if !job.is_empty() => Some(job.clone()),
        Status::Busy(_) => Some("the running command".to_owned()),
        Status::Idle | Status::Exited(_) | Status::FolderRemoved => None,
    };
    let app = if std::path::Path::new("/Applications/Rex.app").exists() { "Rex" } else { "Terminal" };
    let opt = s.terminal.option_as_alt;
    let m = Menu::new("terminal-menu-list")
        .label("Terminal actions")
        .trigger(trigger)
        .open(open)
        .placement(rune_kit::Placement::BottomEnd)
        .boundary("main-pane")
        .min_width(224.0)
        .on_close(|s: &mut UiState| s.open_menu = None);
    menu_with_splits(m, terminal::pane_count(s) > 1)
        .separator()
        .item(MenuItem::new("Restart shell").key("terminal-menu-restart").help("Start a fresh shell in this folder").on_select(|s: &mut UiState| {
            s.open_menu = None;
            terminal::restart(s);
        }))
        .item(MenuItem::new("End session").key("terminal-menu-end").help(busy.map_or_else(|| "Hang up the shell".to_owned(), |j| format!("Ends {j}"))).on_select(|s: &mut UiState| {
            s.open_menu = None;
            terminal::end_session(s);
        }))
        .item(MenuItem::new("Copy all output").key("terminal-menu-copy-all").help("Copy the terminal scrollback to the clipboard").on_select_tx(|s: &mut UiState, tx: &mut Tx| {
            s.open_menu = None;
            terminal::copy_all(s, tx);
        }))
        .separator()
        .item(
            MenuItem::new("Option as Meta")
                .key("terminal-menu-option-meta")
                .shortcut(opt.label())
                .help(option_as_alt_desc(opt))
                .on_select(|s: &mut UiState| {
                    s.open_menu = None;
                    terminal::cycle_option_as_alt(s);
                }),
        )
        .item(MenuItem::new(format!("Open in {app}")).key("terminal-menu-external").help("This folder in your own terminal app").on_select(|s: &mut UiState| {
            s.open_menu = None;
            terminal::open_external(s);
        }))
        .build(k, layer)
}

/// The grid's right-click menu: Copy, Paste, Select all, Split right/down, Close pane, Clear.
fn context_menu(s: &UiState, k: &Kit, layer: &mut Vec<El>) {
    let Some(at) = s.terminal.context else { return };
    let has_sel = s.terminal.screen().is_some_and(|sc| sc.selection.is_some());
    let is_split = terminal::pane_count(s) > 1;
    let mut m = rune_kit::context_menu("terminal-context", el(), Some(at))
        .label("Terminal")
        .item(MenuItem::new("Copy").key("terminal-context-copy").disabled(!has_sel).on_select_tx(|s: &mut UiState, tx: &mut Tx| {
            s.terminal.context = None;
            terminal::copy_selection(s, tx);
        }))
        .item(MenuItem::new("Paste").key("terminal-context-paste").on_select_tx(|s: &mut UiState, tx: &mut Tx| {
            s.terminal.context = None;
            tx.read_clipboard(|s: &mut UiState, content: &rune::ClipboardContent, _: &mut Tx| {
                let t = content.text();
                if !t.is_empty() {
                    terminal::paste(s, t);
                }
            });
        }))
        .item(MenuItem::new("Select all").key("terminal-context-select-all").on_select(|s: &mut UiState| {
            s.terminal.context = None;
            terminal::select_all(s);
        }))
        .separator()
        .item(MenuItem::new("Split right").key("terminal-context-split-right").shortcut("⌘D").on_select_tx(|s: &mut UiState, tx: &mut Tx| {
            s.terminal.context = None;
            terminal::split(s, SplitDir::Right, tx);
        }))
        .item(MenuItem::new("Split down").key("terminal-context-split-down").shortcut("⇧⌘D").on_select_tx(|s: &mut UiState, tx: &mut Tx| {
            s.terminal.context = None;
            terminal::split(s, SplitDir::Down, tx);
        }));
    if is_split {
        m = m.item(MenuItem::new("Close pane").key("terminal-context-close-pane").shortcut("⌘W").on_select_tx(|s: &mut UiState, tx: &mut Tx| {
            s.terminal.context = None;
            if let Some(pane) = terminal::active_pane_id(s) {
                terminal::close_pane(s, pane, tx);
            }
        }));
    }
    let trigger = m
        .separator()
        .item(MenuItem::new("Clear").key("terminal-context-clear").on_select(|s: &mut UiState| {
            s.terminal.context = None;
            terminal::clear(s);
        }))
        .on_close_tx(|s: &mut UiState, tx: &mut Tx| {
            s.terminal.context = None;
            tx.focus(terminal::active_grid_key(s), false);
        })
        .build(k, layer);
    layer.push(trigger.absolute(0.0, 0.0).a11y_hidden());
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom_term::snapshot::{Run, Style};

    fn sample_run(underline: Underline, underline_color: Option<TColor>) -> Run {
        Run { col: 2, cols: 6, start: 0, end: 6, style: Style { underline, underline_color, ..Style::default() } }
    }

    #[test]
    fn styled_underlines_paint_distinct_shapes_while_single_keeps_span_underline() {
        let ucol = theme::srgb8(0xe0, 0x50, 0x40);
        let cell = (7.2, theme::TERM_CELL_H);

        let (none_span, none_over) = apply_run_underline(Span::new(0, 6), rune::Shape::new(), &sample_run(Underline::None, None), cell, ucol);
        assert_eq!(none_span.underline, None);
        assert!(none_over.is_empty());

        let (single_span, single_over) = apply_run_underline(Span::new(0, 6), rune::Shape::new(), &sample_run(Underline::Single, None), cell, ucol);
        assert_eq!(single_span.underline, Some(ucol), "Single keeps Span::underline");
        assert!(single_over.is_empty(), "Single adds no vector overlay ops");

        let mut shapes = Vec::new();
        for kind in [Underline::Double, Underline::Curly, Underline::Dotted, Underline::Dashed] {
            let (span, over) = apply_run_underline(Span::new(0, 6), rune::Shape::new(), &sample_run(kind, Some(TColor::Rgb(0xe0, 0x50, 0x40))), cell, ucol);
            assert_eq!(span.underline, None, "{kind:?} paints on over shape instead of Span::underline");
            assert!(!over.is_empty(), "{kind:?} emits non-empty vector ops");
            shapes.push((kind, over));
        }
        // Every styled underline variant produces a distinct shape geometry.
        for i in 0..shapes.len() {
            for j in (i + 1)..shapes.len() {
                assert_ne!(shapes[i].1, shapes[j].1, "{:?} and {:?} must produce distinct shapes", shapes[i].0, shapes[j].0);
            }
        }
    }

    #[test]
    fn ime_option_as_alt_maps_all_three_modes() {
        use loom_core::model::TerminalOptionAsAlt;
        assert_eq!(ime_option_as_alt(TerminalOptionAsAlt::Both), OptionAsAlt::Both);
        assert_eq!(ime_option_as_alt(TerminalOptionAsAlt::Left), OptionAsAlt::Left);
        assert_eq!(ime_option_as_alt(TerminalOptionAsAlt::Off), OptionAsAlt::None);
    }
}
