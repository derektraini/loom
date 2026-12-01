//! Agent prose as Markdown, with inline code that wraps whole (R6.22).
//!
//! The kit lays a paragraph out as one text and breaks lines wherever Unicode allows: at the
//! space in `new Date()`, after the hyphen in `cart-spec.md`, after a slash. Before the source
//! reaches the kit, every break opportunity inside an inline code span is closed with a word
//! joiner (U+2060, invisible and zero-width) and every space in it becomes a no-break space, so
//! the span moves to the next line as one piece.
//! The thread's Markdown keeps `wrap_anywhere`, which breaks inside a word only when that word
//! is longer than the whole line: so a code span longer than the line still breaks, and only
//! then. Copying strips the joiners and turns no-break spaces back into spaces, so what lands on the clipboard is what was written.

use rune::{El, col};
use rune_kit::markdown::Highlight;
use rune_kit::{Kit, Markdown};
use std::ops::Range;

const JOINER: char = '\u{2060}';
/// A space inside inline code becomes a no-break space: the text engine breaks after an
/// ordinary space even when a joiner follows it.
const NBSP: char = '\u{a0}';

/// A character that belongs to the one before it (a combining mark, a variation selector, a
/// joiner): nothing goes between them.
fn attaches(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F | 0x200D | 0xE0100..=0xE01EF)
}

fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `src` with every inline code span made unbreakable, and the byte ranges of those spans'
/// contents in the returned string (in order).
pub fn whole_code(src: &str) -> (String, Vec<Range<usize>>) {
    use pulldown_cmark::{Event, Options, Parser};
    let mut spans = Vec::new();
    for (ev, r) in Parser::new_ext(src, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS).into_offset_iter() {
        if let Event::Code(_) = ev {
            let raw = &src[r.clone()];
            let ticks = raw.len() - raw.trim_start_matches('`').len();
            if raw.len() >= 2 * ticks && raw[raw.len() - ticks..].bytes().all(|b| b == b'`') {
                spans.push(r.start + ticks..r.end - ticks);
            }
        }
    }
    if spans.is_empty() {
        return (src.to_owned(), Vec::new());
    }
    let mut out = String::with_capacity(src.len() + 16);
    let mut ranges = Vec::with_capacity(spans.len());
    let mut at = 0;
    for sp in spans {
        out.push_str(&src[at..sp.start]);
        let start = out.len();
        let mut prev: Option<char> = None;
        for c in src[sp.clone()].chars() {
            if let Some(p) = prev
                && p != ' '
                && c != ' '
                && !(word(p) && word(c))
                && !attaches(c)
                && p != '\u{200D}'
            {
                out.push(JOINER);
            }
            out.push(if c == ' ' { NBSP } else { c });
            prev = Some(c);
        }
        ranges.push(start..out.len());
        at = sp.end;
    }
    out.push_str(&src[at..]);
    (out, ranges)
}

/// What copying a selection of prose takes: the text without the joiners.
pub fn copied(text: &str) -> String {
    text.replace(JOINER, "").replace(NBSP, " ")
}

/// Agent prose: Markdown whose inline code wraps whole, selectable, copied without the joiners.
/// Each code span is reachable in the element tree as `<key>:code:<i>` (a mark per line it
/// occupies, painted transparent), which is how the tests see that a span sits on one line; the
/// first block is keyed `<key>:p0`, so a test can walk its lines.
pub fn markdown(k: &Kit, src: &str, key: &str, wrap_anywhere: bool, streaming: bool) -> El {
    let (text, codes) = whole_code(src);
    let clear = k.c.page.alpha(0.0);
    let marks: Vec<(Range<usize>, Highlight)> = codes.into_iter().enumerate().map(|(i, r)| (r, Highlight::new().bg(clear).key(format!("{key}:code:{i}")))).collect();
    let md = Markdown::new(text).selectable(true).wrap_anywhere(wrap_anywhere).streaming(streaming).highlights(marks).block_keys([(0, format!("{key}:p0"))]).build(k);
    col().w_full().selection_copy(|sel| Some(copied(sel.text()))).child(md)
}

/// A streamed reply shown at a steady rate. The CLIs deliver text in bursts of 100 to 150
/// characters, 4 to 7 times a second; drawn as they land, a line appears at once and then nothing
/// moves. The cursor moves on every frame instead, fast enough to empty what is still hidden in
/// about [`Pace::DRAIN`] seconds (never slower than [`Pace::MIN_CPS`]), and stops at word ends.
/// Off (the default, and for fixtures and reduced motion), the whole text shows.
#[derive(Clone, Debug, Default)]
pub struct Pace {
    on: bool,
    /// Bytes of the text revealed so far.
    shown: f64,
}

impl Pace {
    pub const DRAIN: f64 = 0.3;
    pub const MIN_CPS: f64 = 90.0;
    /// A frame longer than this (the first one after an idle wait) counts as this long.
    const MAX_DT: f64 = 1.0 / 20.0;

    /// The stream changed from `prev` to `next`. The first change starts pacing from what was
    /// visible; a change that is not an append (a new turn) keeps only the part both share.
    pub fn track(&mut self, prev: &str, next: &str) {
        if !self.on {
            self.on = true;
            self.shown = prev.len() as f64;
        }
        if !next.starts_with(prev) {
            let same = prev.bytes().zip(next.bytes()).take_while(|(a, b)| a == b).count();
            self.shown = self.shown.min(same as f64);
        }
    }

    pub fn stop(&mut self) {
        self.on = false;
    }

    /// Show everything there is now (the stream is not on screen).
    pub fn catch_up(&mut self, text: &str) {
        self.shown = text.len() as f64;
    }

    /// Some of `text` is still hidden.
    pub fn pending(&self, text: &str) -> bool {
        self.on && (self.shown as usize) < text.len()
    }

    /// Move the cursor by one frame of `dt` seconds. True when what shows changed.
    pub fn step(&mut self, text: &str, dt: f64) -> bool {
        if !self.on {
            return false;
        }
        let len = text.len() as f64;
        self.shown = self.shown.min(len);
        let backlog = len - self.shown;
        if backlog <= 0.0 {
            return false;
        }
        let before = self.visible(text).len();
        self.shown = (self.shown + (backlog / Self::DRAIN).max(Self::MIN_CPS) * dt.clamp(0.0, Self::MAX_DT)).min(len);
        self.visible(text).len() != before
    }

    /// The part of `text` to draw: up to the cursor, cut back to the last word end.
    pub fn visible<'a>(&self, text: &'a str) -> &'a str {
        let at = self.shown as usize;
        if !self.on || at >= text.len() {
            return text;
        }
        let mut at = at;
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        let head = &text[..at];
        match head.rfind(char::is_whitespace) {
            Some(i) => &text[..i],
            None => "",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pace_is_off_until_tracked_and_reveals_bursts_over_frames() {
        let burst = "one two three four five six seven eight nine ten eleven twelve thirteen fourteen";
        let mut p = Pace::default();
        assert_eq!(p.visible(burst), burst);
        p.track("", burst);
        assert_eq!(p.visible(burst), "");
        let mut frames = 0;
        let mut last = 0;
        while p.pending(burst) {
            p.step(burst, 1.0 / 60.0);
            let now = p.visible(burst);
            assert!(now.len() >= last && burst.starts_with(now));
            assert!(now.len() == burst.len() || burst[now.len()..].starts_with(' '), "cuts at word ends: {now:?}");
            last = now.len();
            frames += 1;
        }
        // About the drain time, not one frame and not seconds.
        assert!((5..=60).contains(&frames), "{frames} frames");
        // An idle gap counts as one short frame, not a jump to the end.
        let more = format!("{burst} and then a second burst of words arrives here");
        p.track(burst, &more);
        p.step(&more, 5.0);
        assert!(p.visible(&more).len() < more.len());
        // A new turn starts again from nothing.
        p.track(&more, "Fresh");
        assert_eq!(p.visible("Fresh"), "");
        p.stop();
        assert_eq!(p.visible("Fresh"), "Fresh");
    }

    #[test]
    fn code_spans_get_joiners_and_prose_does_not() {
        let (out, r) = whole_code("a cart with `new Date()` and `cart-spec.md`, done");
        assert_eq!(r.len(), 2);
        assert_eq!(&out[r[0].clone()], "new\u{a0}Date\u{2060}(\u{2060})");
        assert_eq!(&out[r[1].clone()], "cart\u{2060}-\u{2060}spec\u{2060}.\u{2060}md");
        assert!(out.starts_with("a cart with `new"));
        assert!(out.ends_with("`, done"));
        assert_eq!(copied(&out), "a cart with `new Date()` and `cart-spec.md`, done");
    }

    #[test]
    fn fenced_code_and_text_without_code_are_untouched() {
        let src = "no code here\n\n```\nlet a = b - c;\n```\n";
        assert_eq!(whole_code(src), (src.to_owned(), vec![]));
    }

    #[test]
    fn double_backticks_and_combining_marks() {
        let (out, r) = whole_code("x ``a `b` c`` y");
        assert_eq!(copied(&out[r[0].clone()]), "a `b` c");
        let (out, r) = whole_code("`e\u{301}-f`");
        assert_eq!(&out[r[0].clone()], "e\u{301}\u{2060}-\u{2060}f");
    }
}
