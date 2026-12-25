//! Agent prose as Markdown, with inline code that wraps whole (R6.22).
//!
//! The kit lays a paragraph out as one text and breaks lines wherever Unicode allows: at the
//! space in `new Date()`, after the hyphen in `cart-spec.md`, after a slash. Before the source
//! reaches the kit, every break opportunity inside an inline code span is closed with a word
//! joiner (U+2060, invisible and zero-width) and every space in it becomes a no-break space, so
//! the span moves to the next line as one piece.
//! Chat Markdown keeps `wrap_anywhere`, which breaks inside a word only when that word
//! is longer than the whole line: so a code span, file path, or URL longer than the line still
//! breaks inside the column instead of overflowing, while normal words still wrap at spaces.
//! Copying strips the joiners and turns no-break spaces back into spaces, so what lands on the
//! clipboard is what was written.

use crate::state::{CiteDraft, UiState};
use crate::{emphasis, theme, trunc};
use loom_core::model::DisplayState;
use loom_core::pills;
use rune::{Align, Cx, El, InlineAlign, InlineBox, LinkPaint, Side, Span, TextStyle, Tx, col, el, row, text};
use rune_kit::markdown::{Highlight, InlineBlockKind, InlineBoxItem, InlineDecorations, InlineTextCtx, Style as MdStyle};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButtonVariant, Kit, Markdown, MarkdownStyle, TextInput};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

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

/// Look up `word` in a static word list, case-insensitively.
fn match_word(list: &'static [&'static str], word: &str) -> Option<&'static str> {
    list.iter().find(|w| w.eq_ignore_ascii_case(word)).copied()
}

struct InlineDecor<'a> {
    k: &'a Kit,
    links: &'a Links,
    weight: Weight,
    body: Body,
    key: &'a str,
    pill_idx: &'a Cell<usize>,
}

/// Build native Rune inline boxes for `[[Word]]` status pills, lead-label/action icons, and live
/// `PR #N` chips inside one Markdown block (`Markdown::on_inline_text`). Each pill/chip is one
/// atomic `InlineBox` so icons never wrap away from labels, decorative vector icons are hidden
/// from VoiceOver (`.a11y_hidden()` + `.a11y_exclude_replaced(true)`), and clipboard copy keeps
/// the authored text verbatim (`.copy_replaced(true)`).
fn decorate_inline(d: &InlineDecor<'_>, ctx: &InlineTextCtx<'_>, content: &str) -> InlineDecorations {
    let mut out = decorate_status_pills(d.k, d.weight, d.body, d.key, d.pill_idx, ctx, content);
    decorate_pr_chips(d, ctx, content, &mut out);
    decorate_lead_labels(d.k, ctx, content, &mut out);
    out
}

/// Find inline `PR #N` mentions (case-insensitive `PR`, optional space, `#`, 1+ ASCII digits)
/// with clean word boundaries so identifiers like `EXPR #42` or `PR #42a` stay plain text.
pub fn find_pr_mentions(slice: &str) -> Vec<(Range<usize>, u64)> {
    let bytes = slice.as_bytes();
    let mut hits = Vec::new();
    let mut i = 0;
    while i + 3 < bytes.len() {
        let is_pr = bytes[i].eq_ignore_ascii_case(&b'p') && bytes[i + 1].eq_ignore_ascii_case(&b'r');
        let before_ok = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if is_pr && before_ok {
            let mut j = i + 2;
            if j < bytes.len() && bytes[j] == b' ' {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'#' {
                let num_start = j + 1;
                let mut num_end = num_start;
                while num_end < bytes.len() && bytes[num_end].is_ascii_digit() {
                    num_end += 1;
                }
                let after_ok = num_end == bytes.len() || !(bytes[num_end].is_ascii_alphanumeric() || bytes[num_end] == b'_');
                if num_end > num_start
                    && after_ok
                    && let Ok(num) = slice[num_start..num_end].parse::<u64>()
                    && num > 0
                {
                    hits.push((i..num_end, num));
                    i = num_end;
                    continue;
                }
            }
        }
        i += 1;
    }
    hits
}

/// Render inline `PR #N` mentions backed by Loom's local `PullRequest` cache as clickable live
/// chips strictly using Loom's Five Inks (`review::pr_ink_for`, no purple). Unknown PR numbers
/// remain plain text.
fn decorate_pr_chips(d: &InlineDecor<'_>, ctx: &InlineTextCtx<'_>, content: &str, out: &mut InlineDecorations) {
    if d.links.prs.is_empty() || !content.contains('#') {
        return;
    }
    let base_font = ctx.font();
    let chip_font = if base_font.size <= 14.5 {
        d.k.ty.text_xsmall_medium
    } else {
        TextStyle { size: (base_font.size * 0.85).round(), weight: 500.0, ..base_font }
    };
    let pill_ranges: Vec<Range<usize>> = if content.contains("[[") {
        ctx.plain_runs()
            .into_iter()
            .flat_map(|run| {
                let s = run.start;
                pills::find(&content[run]).into_iter().map(move |p| (s + p.range.start)..(s + p.range.end))
            })
            .collect()
    } else {
        Vec::new()
    };
    for run in ctx.plain_runs() {
        let slice = &content[run.clone()];
        if !slice.contains('#') {
            continue;
        }
        for (local, pr_num) in find_pr_mentions(slice) {
            let Some(pr_ref) = d.links.prs.get(&pr_num) else { continue };
            let range = (run.start + local.start)..(run.start + local.end);
            if pill_ranges.iter().any(|p| p.start < range.end && range.start < p.end) {
                continue;
            }
            out.push_inline_box(pr_chip_item(d, pr_ref, chip_font, range));
        }
    }
}

fn pr_chip_item(d: &InlineDecor<'_>, pr_ref: &PrRef, chip_font: TextStyle, range: Range<usize>) -> InlineBoxItem {
    let (pad_x, gap, dot_w, icon_w, chip_h) = (6.0, 4.0, 6.0, 10.0, (chip_font.size + 8.0).max(20.0));
    let ink = crate::view::review::pr_ink_for(d.k, &pr_ref.pr, pr_ref.stale_head);
    let bg = ink.alpha(if d.k.dark { 0.14 } else { 0.10 });
    // Keep inline prose chip text constant ("PR #N") across Draft/Open/Merged/Closed so live
    // state transitions update Five Inks color/dot/tooltip with zero horizontal reflow (zero CLS).
    let label = format!("PR #{}", pr_ref.pr.number);
    let summary = pr_ref.pr.summary();
    let text_w = rune::text::measure(&label, &[], chip_font, None).0;
    let chip_w = (pad_x * 2.0 + dot_w + gap + text_w.ceil() + gap + icon_w + 2.0).ceil();
    let url = pr_ref.pr.url.clone();
    let (sl, th) = (pr_ref.slug.clone(), pr_ref.tid.clone());
    let mut chip_el = row()
        .h(chip_h)
        .px(pad_x)
        .gap(gap)
        .center_y()
        .radius(8.0)
        .fill(bg)
        .role("button")
        .label(format!("{summary}, open on GitHub"))
        .help(format!("{summary} · Open {}", pr_ref.pr.url))
        .focusable(true)
        .child(el().w(dot_w).h(dot_w).radius(dot_w / 2.0).fill(ink).a11y_hidden())
        .child(text(label).font(chip_font).color(ink).nowrap())
        .child(rune::icon(&theme::REVEAL, icon_w).color(ink.alpha(0.85)).a11y_hidden());
    if d.body != Body::Streaming {
        let idx = d.pill_idx.get();
        d.pill_idx.set(idx + 1);
        chip_el = chip_el.key(format!("{}:pr:{}:{idx}", d.key, pr_ref.pr.number));
    }
    let chip_el = d.k.interactive(chip_el).on_press(move |s: &mut UiState, tx: &mut Tx| {
        if tx.open_url(&url).is_err() {
            tx.copy(url.clone());
            s.toast("Could not open the browser. Loom copied the pull request link.");
        }
        if !sl.is_empty() && !th.is_empty() {
            s.send(loom_core::hub::Command::Pr { slug: sl.clone(), op: loom_core::hub::PrOp::Refresh { tid: th.clone() } });
        }
    });
    let slot = InlineBox::new(chip_w, chip_h).align(InlineAlign::TextCenter);
    InlineBoxItem::replace(range, slot, chip_el).copy_replaced(true).a11y_exclude_replaced(true)
}

fn decorate_status_pills(k: &Kit, weight: Weight, body: Body, key: &str, pill_idx: &Cell<usize>, ctx: &InlineTextCtx<'_>, content: &str) -> InlineDecorations {
    let (quiet, streaming) = (weight == Weight::Quiet, body == Body::Streaming);
    let mut out = InlineDecorations::new();
    if !content.contains("[[") {
        return out;
    }
    let base_font = ctx.font();
    let pill_font = if base_font.size <= 14.5 {
        k.ty.text_xsmall_medium
    } else {
        TextStyle { size: (base_font.size * 0.85).round(), weight: 500.0, ..base_font }
    };
    let icon_size = pill_font.size.round().clamp(11.0, 16.0);
    let (pad_x, gap, pill_h) = (6.0, 4.0, (pill_font.size + 8.0).max(20.0));
    for run in ctx.plain_runs() {
        let slice = &content[run.clone()];
        if !slice.contains("[[") {
            continue;
        }
        for p in pills::find(slice) {
            let range = (run.start + p.range.start)..(run.start + p.range.end);
            let label_text: Cow<'_, str> = if p.detail.is_empty() { Cow::Borrowed(p.label) } else { Cow::Owned(format!("{}{}", p.label, p.detail)) };
            let (bg, fg) = emphasis::tone_inks(k, p.tone, quiet);
            let text_w = rune::text::measure(&label_text, &[], pill_font, None).0;
            let pill_w = (pad_x * 2.0 + icon_size + gap + text_w.ceil() + 2.0).ceil();
            let mut pill_el = row()
                .h(pill_h)
                .px(pad_x)
                .gap(gap)
                .center_y()
                .radius(8.0)
                .fill(bg)
                .child(rune::icon(emphasis::pill_icon(p.label), icon_size).color(fg).a11y_hidden())
                .child(text(label_text.into_owned()).font(pill_font).color(fg));
            if !streaming {
                let idx = pill_idx.get();
                pill_idx.set(idx + 1);
                pill_el = pill_el.key(format!("{key}:pill:{idx}"));
            }
            let slot = InlineBox::new(pill_w, pill_h).align(InlineAlign::TextCenter);
            out.push_inline_box(InlineBoxItem::replace(range, slot, pill_el).copy_replaced(true).a11y_exclude_replaced(true));
        }
    }
    out
}

fn push_inline_label(out: &mut InlineDecorations, content: &str, range: Range<usize>, word: &'static str, font: TextStyle, ink: rune::Color) {
    let slice = &content[range.clone()];
    let icon_size = (font.size * 0.95).clamp(12.0, 18.0).round();
    let gap = 4.0;
    let text_w = rune::text::measure(slice, &[], font, None).0;
    let box_w = (icon_size + gap + text_w.ceil() + 2.0).ceil();
    let box_h = (font.size * 1.4).ceil().max(icon_size);
    let label_el = row()
        .center_y()
        .gap(gap)
        .child(rune::icon(emphasis::label_icon(word), icon_size).color(ink).a11y_hidden())
        .child(text(slice.to_owned()).font(font).color(ink));
    let slot = InlineBox::new(box_w, box_h).align(InlineAlign::TextCenter);
    out.push_inline_box(InlineBoxItem::replace(range, slot, label_el).copy_replaced(true).a11y_exclude_replaced(true));
}

fn decorate_lead_labels(k: &Kit, ctx: &InlineTextCtx<'_>, content: &str, out: &mut InlineDecorations) {
    let base_font = ctx.font();
    let strong_font = TextStyle { weight: 670.0, ..base_font };
    let strong_ink = k.c.text_accent;
    let mut matched_lead = false;
    for &(a, b, st) in ctx.spans() {
        if st != MdStyle::Strong {
            continue;
        }
        let (start, end) = (a as usize, b as usize);
        if start >= end || end > content.len() || !ctx.is_plain(start..end) {
            continue;
        }
        let span_text = &content[start..end];
        let (word_raw, colon_in) = match span_text.strip_suffix(':') {
            Some(w) => (w.trim(), true),
            None => (span_text.trim(), false),
        };
        if colon_in && let Some(w) = match_word(pills::ACTIONS, word_raw) {
            push_inline_label(out, content, start..end, w, strong_font, strong_ink);
            if start == 0 {
                matched_lead = true;
            }
        } else if start == 0 {
            let after_colon = !colon_in && content[end..].starts_with(':');
            if (colon_in || after_colon) && let Some(w) = match_word(pills::LEAD_LABELS, word_raw) {
                push_inline_label(out, content, start..end, w, strong_font, strong_ink);
                matched_lead = true;
            }
        }
    }
    if !matched_lead && matches!(ctx.kind(), InlineBlockKind::Heading(_)) {
        let trimmed = content.trim_end();
        let word_raw = trimmed.trim_start().trim_end_matches(':');
        if !trimmed.is_empty() && ctx.is_plain(0..trimmed.len()) && let Some(w) = match_word(pills::LEAD_LABELS, word_raw) {
            push_inline_label(out, content, 0..trimmed.len(), w, base_font, ctx.color());
        }
    }
}

/// The byte ranges of the scan marks in prose (pass and fail marks, arrows, tree lines: see
/// [`emphasis::mark_ink`]) outside code, each with its ink. A run of tree-line characters is one
/// range.
fn mark_spans(k: &Kit, text: &str) -> Vec<(Range<usize>, rune::Color)> {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
    if !text.chars().any(|c| emphasis::mark_ink(k, c).is_some()) {
        return Vec::new();
    }
    let mut out: Vec<(Range<usize>, rune::Color)> = Vec::new();
    let mut in_code = false;
    for (ev, r) in Parser::new_ext(text, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS).into_offset_iter() {
        if matches!(ev, Event::Start(Tag::CodeBlock(_))) {
            in_code = true;
        } else if matches!(ev, Event::End(TagEnd::CodeBlock)) {
            in_code = false;
        } else if matches!(ev, Event::Text(_)) && !in_code {
            for (i, c) in text[r.clone()].char_indices() {
                let Some(ink) = emphasis::mark_ink(k, c) else { continue };
                let span = r.start + i..r.start + i + c.len_utf8();
                match out.last_mut() {
                    Some((last, prev)) if last.end == span.start && *prev == ink => last.end = span.end,
                    _ => out.push((span, ink)),
                }
            }
        }
    }
    out
}

/// Bare `http://` and `https://` web URLs in plain text, as UTF-8 byte ranges in `text`.
/// Trailing sentence punctuation (`.`, `,`, `;`, `:`, `!`, `?`, quotes, emphasis markers)
/// and unbalanced closing brackets (`)`, `]`, `}`) stay outside the link, matching GFM 6.9
/// autolinks as Markdown prose draws them.
pub fn bare_urls(text: &str) -> Vec<Range<usize>> {
    if !text.contains("://") {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = text[from..].find("://") {
        let sep = from + rel;
        let before = &text.as_bytes()[..sep];
        let scheme_len = if before.len() >= 5 && before[before.len() - 5..].eq_ignore_ascii_case(b"https") {
            5
        } else if before.len() >= 4 && before[before.len() - 4..].eq_ignore_ascii_case(b"http") {
            4
        } else {
            from = sep + 3;
            continue;
        };
        let start = sep - scheme_len;
        let prefix_len = scheme_len + 3;
        if text.as_bytes()[..start].last().is_some_and(u8::is_ascii_alphanumeric) {
            from = sep + 3;
            continue;
        }
        let rest = &text[start..];
        let raw_len = rest.find(is_url_terminator).unwrap_or(rest.len());
        let mut end = start + raw_len;
        trim_url_trailing(text, start, prefix_len, &mut end);
        if valid_url_host(&text[start + prefix_len..end]) {
            out.push(start..end);
            from = end;
        } else {
            from = sep + 3;
        }
    }
    out
}

/// Characters that immediately end a bare URL scan: whitespace, control characters, delimiters
/// forbidden in unencoded URLs, CJK/fullwidth punctuation, typographic quotes, and em dash.
fn is_url_terminator(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(
            c,
            '<' | '>' | '"' | '`' | '\\' | '^' | '|'
                | '\u{3001}'
                | '\u{3002}'
                | '\u{3008}'..='\u{3011}'
                | '\u{3014}'..='\u{301F}'
                | '\u{FF01}'
                | '\u{FF02}'
                | '\u{FF07}'
                | '\u{FF08}'
                | '\u{FF09}'
                | '\u{FF0C}'
                | '\u{FF0E}'
                | '\u{FF1A}'
                | '\u{FF1B}'
                | '\u{FF1C}'
                | '\u{FF1E}'
                | '\u{FF1F}'
                | '\u{FF3B}'
                | '\u{FF3D}'
                | '\u{FF5B}'
                | '\u{FF5D}'
                | '\u{FF5E}'
                | '\u{FF5F}'
                | '\u{FF60}'
                | '\u{FF61}'..='\u{FF64}'
                | '\u{00AB}'
                | '\u{00BB}'
                | '\u{200B}'
                | '\u{2014}'
                | '\u{2018}'
                | '\u{2019}'
                | '\u{201A}'
                | '\u{201C}'
                | '\u{201D}'
                | '\u{201E}'
                | '\u{2026}'
                | '\u{2039}'
                | '\u{203A}'
        )
}

/// Trim trailing prose punctuation and unbalanced closing brackets (`)`, `]`, `}`) from a bare URL.
fn trim_url_trailing(text: &str, start: usize, prefix_len: usize, end: &mut usize) {
    loop {
        let slice = &text[start..*end];
        if slice.len() <= prefix_len {
            break;
        }
        let Some(last) = slice.chars().next_back() else { break };
        if matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' | '*' | '_' | '~') {
            *end -= last.len_utf8();
            continue;
        }
        if let Some(open) = match last {
            ')' => Some(b'('),
            ']' => Some(b'['),
            '}' => Some(b'{'),
            _ => None,
        } {
            let body = &slice[prefix_len..];
            let opens = body.bytes().filter(|&b| b == open).count();
            let closes = body.bytes().filter(|&b| b == last as u8).count();
            if closes > opens {
                *end -= 1;
                continue;
            }
        }
        break;
    }
}

/// Whether the authority/host portion after `http://` or `https://` is a valid hostname, IPv4,
/// or bracketed IPv6 address (with optional userinfo and numeric port).
fn valid_url_host(after_scheme: &str) -> bool {
    let host_end = after_scheme.find(['/', '?', '#']).unwrap_or(after_scheme.len());
    let mut host = &after_scheme[..host_end];
    if let Some((userinfo, h)) = host.rsplit_once('@') {
        if userinfo.is_empty() || userinfo.contains(['[', ']', '@']) {
            return false;
        }
        host = h;
    }
    if let Some(rest) = host.strip_prefix('[') {
        let Some((addr, tail)) = rest.split_once(']') else { return false };
        let port_ok = tail.is_empty()
            || tail.strip_prefix(':').is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
        return port_ok
            && addr.len() >= 2
            && addr.contains(':')
            && !addr.starts_with('.')
            && !addr.contains("..")
            && addr.bytes().all(|b| b.is_ascii_hexdigit() || matches!(b, b':' | b'.'));
    }
    if let Some((h, port)) = host.rsplit_once(':')
        && !port.is_empty()
        && port.bytes().all(|b| b.is_ascii_digit())
    {
        host = h;
    }
    if host.is_empty()
        || !host.as_bytes()[0].is_ascii_alphanumeric()
        || host.ends_with('.')
        || host.ends_with('-')
        || !host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return false;
    }
    let segments: Vec<&str> = host.split('.').collect();
    if segments.iter().any(|s| s.is_empty()) {
        return false;
    }
    if segments.len() >= 2 && segments[segments.len() - 2..].iter().any(|s| s.contains('_')) {
        return false;
    }
    true
}

/// Thread mentions (`@t-0025`) as Markdown links to [`mention::SCHEME`], so a click opens the
/// thread. Code spans, fenced blocks and mentions that are already link text are left alone.
///
/// [`mention::SCHEME`]: crate::view::mention::SCHEME
pub fn with_mentions(src: &str) -> std::borrow::Cow<'_, str> {
    if !src.contains("@t-") {
        return std::borrow::Cow::Borrowed(src);
    }
    std::borrow::Cow::Owned(outside_code(src, link_mentions))
}

/// [`with_mentions`] on one stretch of prose (no code in it).
fn link_mentions(prose: &str, out: &mut String) {
    let mut at = 0;
    for (r, id) in crate::view::mention::mentions(prose) {
        let before = &prose[..r.start];
        let in_link_text = before.rfind('[').is_some_and(|o| before.rfind(']').is_none_or(|c| c < o));
        out.push_str(&prose[at..r.start]);
        if in_link_text {
            out.push_str(&prose[r.clone()]);
        } else {
            out.push_str(&format!("[{}]({}{id})", &prose[r.clone()], crate::view::mention::SCHEME));
        }
        at = r.end;
    }
    out.push_str(&prose[at..]);
}

/// Markdown links to a local path with spaces in it (`[a](/Users/me/Application Support/a.html)`)
/// with the path in angle brackets, so CommonMark takes them as links and not as text: an
/// unbracketed destination ends at its first space. Code spans, fenced blocks, images, web
/// addresses and destinations already in brackets are left alone; a quoted title stays outside
/// the brackets, and parentheses in a file name stay in the path when they balance.
pub fn with_spaced_paths(src: &str) -> std::borrow::Cow<'_, str> {
    if !src.contains("](") {
        return std::borrow::Cow::Borrowed(src);
    }
    let out = outside_code(src, bracket_paths);
    if out == src { std::borrow::Cow::Borrowed(src) } else { std::borrow::Cow::Owned(out) }
}

/// [`with_spaced_paths`] on one stretch of prose (no code in it).
fn bracket_paths(prose: &str, out: &mut String) {
    let (mut at, mut from) = (0, 0);
    while let Some(p) = prose[from..].find("](").map(|p| from + p) {
        let open = p + 2;
        from = open;
        // A link needs its text's `[`; an image (`![alt](…)`) is not a link.
        let Some(lb) = link_text_start(&prose[..p]) else { continue };
        if prose[..lb].ends_with('!') {
            continue;
        }
        let mut depth = 0usize;
        let mut end = None;
        for (i, c) in prose[open..].char_indices() {
            match c {
                '(' => depth += 1,
                ')' if depth == 0 => {
                    end = Some(open + i);
                    break;
                }
                ')' => depth -= 1,
                '\n' => break,
                _ => {}
            }
        }
        let Some(end) = end else { continue };
        let Some(dest) = spaced_path(&prose[open..end]) else { continue };
        out.push_str(&prose[at..open + dest.start]);
        out.push('<');
        out.push_str(&prose[open + dest.start..open + dest.end]);
        out.push('>');
        at = open + dest.end;
        from = end;
    }
    out.push_str(&prose[at..]);
}

/// Where the link text that ends just before `before`'s end starts (its `[`), nested brackets
/// counted; `None` when nothing opens it.
fn link_text_start(before: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (i, c) in before.char_indices().rev() {
        match c {
            ']' => depth += 1,
            '[' if depth == 0 => return Some(i),
            '[' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// The byte range in a link's `(…)` contents of a local path that has a space in it, without
/// the quoted title after it; `None` when the destination needs no brackets.
fn spaced_path(inner: &str) -> Option<Range<usize>> {
    let start = inner.len() - inner.trim_start().len();
    let mut body = inner.trim();
    if body.starts_with('<') {
        return None;
    }
    for q in ['"', '\''] {
        if body.len() >= 2 && body.ends_with(q)
            && let Some(s) = body[..body.len() - 1].rfind(q).filter(|&s| body[..s].ends_with(|c: char| c.is_ascii_whitespace()))
        {
            body = body[..s].trim_end();
            break;
        }
    }
    let local = body.starts_with('/') || body.starts_with("~/") || body.to_ascii_lowercase().starts_with("file://") || body.contains('/');
    let fits = body.contains(|c: char| c.is_ascii_whitespace()) && !body.contains(['<', '>']) && matches!(target(body), Target::Path(_));
    (local && fits).then(|| start..start + body.len())
}

/// `src` with `f` run on each stretch of prose; fenced blocks and code spans are copied as they are.
fn outside_code(src: &str, f: fn(&str, &mut String)) -> String {
    let mut out = String::with_capacity(src.len() + 8);
    let mut fence: Option<(char, usize)> = None;
    let mut pos = 0;
    let mut chunk_start: Option<usize> = None;
    for line in src.split_inclusive('\n') {
        let t = line.trim_start();
        // A fence is a run of 3 or more backticks or tildes; it closes on a run of the same
        // character at least as long, so a ``` line inside a ```` fence stays inside it.
        let run = |c: char| t.chars().take_while(|&x| x == c).count();
        let opener = ['`', '~'].into_iter().map(|c| (c, run(c))).find(|&(c, n)| n >= 3 && (c == '~' || !t[n..].contains('`')));
        let in_fence = match (fence, opener) {
            (None, Some((c, n))) => {
                fence = Some((c, n));
                true
            }
            (Some((fc, fn_len)), Some((c, n))) if fc == c && n >= fn_len && t[n..].trim().is_empty() => {
                fence = None;
                true
            }
            (Some(_), _) => true,
            (None, None) => false,
        };
        if in_fence || line.trim().is_empty() {
            if let Some(s) = chunk_start.take() {
                link_chunk(&src[s..pos], &mut out, f);
            }
            out.push_str(line);
        } else {
            chunk_start.get_or_insert(pos);
        }
        pos += line.len();
    }
    if let Some(s) = chunk_start {
        link_chunk(&src[s..], &mut out, f);
    }
    out
}

/// [`outside_code`] on one non-fenced paragraph: code spans (including spans across newlines)
/// are copied as they are; `f` runs on the prose between them.
fn link_chunk(chunk: &str, out: &mut String, f: fn(&str, &mut String)) {
    let b = chunk.as_bytes();
    let (mut i, mut prose_from) = (0, 0);
    while i < b.len() {
        if b[i] != b'`' {
            i += 1;
            continue;
        }
        let run = b[i..].iter().take_while(|&&c| c == b'`').count();
        let mut j = i + run;
        let close = loop {
            match b[j..].iter().position(|&c| c == b'`') {
                None => break None,
                Some(o) => {
                    let at = j + o;
                    let n = b[at..].iter().take_while(|&&c| c == b'`').count();
                    if n == run {
                        break Some(at + n);
                    }
                    j = at + n;
                }
            }
        };
        match close {
            Some(end) => {
                f(&chunk[prose_from..i], out);
                out.push_str(&chunk[i..end]);
                i = end;
                prose_from = end;
            }
            // An unmatched run is literal text.
            None => i += run,
        }
    }
    f(&chunk[prose_from..], out);
}

/// Each link to a known thread whose words are only its id (`[@t-0025](loom-thread:t-0025)`, as
/// [`with_mentions`] writes a mention, or `[t-0025](…)`) given the thread's title as its words:
/// people know a thread by its title, and the link keeps the id. The title is escaped, so its
/// punctuation stays words (no emphasis, code, pill or nested link). A link the author wrote its
/// own words for keeps them.
fn title_thread_links<'a>(src: &'a str, threads: &BTreeMap<String, ThreadRef>) -> std::borrow::Cow<'a, str> {
    let scheme = crate::view::mention::SCHEME;
    if threads.is_empty() || !src.contains(scheme) {
        return std::borrow::Cow::Borrowed(src);
    }
    let mut out = String::with_capacity(src.len() + 32);
    let mut any = false;
    let mut at = 0;
    let opener = format!("]({scheme}");
    while let Some(rel) = src[at..].find(&opener) {
        let mid = at + rel;
        let id_start = mid + opener.len();
        let Some(end_rel) = src[id_start..].find(')') else { break };
        let id_end = id_start + end_rel;
        let id = &src[id_start..id_end];
        let replacement = threads.get(id).and_then(|tr| {
            let lb = link_text_start(&src[..mid]).filter(|&lb| lb >= at)?;
            let label = &src[lb + 1..mid];
            if label.trim().trim_start_matches('@') == id { Some((lb, escaped(&tr.title))) }
            else if label.contains("\\(") || label.contains("\\)") { Some((lb, label.replace("\\(", "(").replace("\\)", ")"))) }
            else { None }
        });
        if let Some((lb, next)) = replacement {
            out.push_str(&src[at..=lb]); out.push_str(&next); out.push_str(&src[mid..=id_end]);
            any = true;
        } else {
            out.push_str(&src[at..=id_end]);
        }
        at = id_end + 1;
    }
    if !any {
        return std::borrow::Cow::Borrowed(src);
    }
    out.push_str(&src[at..]);
    std::borrow::Cow::Owned(out)
}

/// `words` as Markdown that reads as exactly those words: every ASCII punctuation mark that
/// Markdown could take as markup inside `[...]` link text is backslash-escaped, and a line break
/// is a space. Parentheses `(` and `)` are intentionally left unescaped: they are plain text
/// inside Markdown link labels, whereas `\(` / `\)` triggers Rune's inline LaTeX math parser and
/// renders literal backslashes (F06).
fn escaped(words: &str) -> String {
    let mut out = String::with_capacity(words.len() + 8);
    for c in words.trim().chars() {
        if c.is_control() {
            out.push(' ');
            continue;
        }
        if matches!(c, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '#' | '!' | '~' | '|' | '&' | '$' | '{' | '}') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Drop `loom-thread:<id>` links whose `<id>` is not in the project's thread roster back to their
/// plain label text, so an unknown `@t-0099` stays quiet prose like in user bubbles.
fn unlink_unknown_threads<'a>(src: &'a str, threads: &BTreeMap<String, ThreadRef>) -> std::borrow::Cow<'a, str> {
    if !src.contains(crate::view::mention::SCHEME) {
        return std::borrow::Cow::Borrowed(src);
    }
    let mut out = String::with_capacity(src.len());
    let mut at = 0;
    let scheme = crate::view::mention::SCHEME;
    while let Some(rel) = src[at..].find(&format!("]({scheme}")) {
        let mid = at + rel;
        let id_start = mid + 2 + scheme.len();
        let Some(end_rel) = src[id_start..].find(')') else { break };
        let id_end = id_start + end_rel;
        let id = &src[id_start..id_end];
        if !threads.contains_key(id)
            && let Some(lb) = link_text_start(&src[..mid])
            && lb >= at
        {
            out.push_str(&src[at..lb]);
            out.push_str(&src[lb + 1..mid]);
            at = id_end + 1;
        } else {
            out.push_str(&src[at..=id_end]);
            at = id_end + 1;
        }
    }
    if at == 0 {
        return std::borrow::Cow::Borrowed(src);
    }
    out.push_str(&src[at..]);
    std::borrow::Cow::Owned(out)
}

/// What copying a selection of prose takes: the text without code-wrapping joiners, pills
/// canonicalized as `[[Label]]`.
pub fn copied(text: &str) -> String {
    copy_text(text, true)
}

/// [`copied`], with each pill as `[[Label]]` (`brackets`) or as its plain label.
fn copy_text(text: &str, brackets: bool) -> String {
    let clean = text.replace(JOINER, "").replace(NBSP, " ");
    let found = pills::find(&clean);
    if found.is_empty() {
        return clean;
    }
    let mut out = String::with_capacity(clean.len());
    let mut at = 0;
    for p in found {
        out.push_str(&clean[at..p.range.start]);
        if brackets {
            out.push_str("[[");
            out.push_str(p.label);
            out.push_str(&p.detail);
            out.push_str("]]");
        } else {
            out.push_str(p.label);
            out.push_str(&p.detail);
        }
        at = p.range.end;
    }
    out.push_str(&clean[at..]);
    out
}

/// Agent prose: Markdown whose inline code wraps whole, selectable, copied without the joiners.
/// Each code span is reachable in the element tree as `<key>:code:<i>` (a mark per line it
/// occupies, painted transparent), which is how the tests see that a span sits on one line; the
/// first block is keyed `<key>:p0`, so a test can walk its lines. Links, and code that names a
/// file or folder that exists, open it (see [`Links`]). A ```` ```openui ```` fence is drawn as
/// native UI whose buttons act for `target` (see [`crate::view::openui`]).
/// A `[[Word]]` from the pill table (`loom_core::pills`) is drawn as a tinted, rounded pill
/// behind its label (`<key>:pill:<i>`); it is plain text for the kit, so it takes no focus and
/// no click, and copying gives `[[Word]]` back.
pub fn markdown(k: &Kit, src: &str, key: &str, wrap: Wrap, body: Body, links: &Links, target: &crate::view::openui::ActionTarget) -> El {
    markdown_with(k, src, key, wrap, body, Weight::Normal, links, target)
}

/// Where a Markdown body breaks a line that has no space.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Wrap {
    Words,
    Anywhere,
}

/// Is the Markdown body final, or still arriving?
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Body {
    Settled,
    Streaming,
}

/// A reply that later replies have superseded is drawn `Quiet`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    Normal,
    Quiet,
}

/// [`markdown`] with `quiet`: warning pills (`Needs you`, `Decision`, …) are drawn neutral, for a
/// reply that later replies have superseded.
#[expect(clippy::too_many_arguments, reason = "each argument is an independent input; a parameter type comes with the type cuts")]
pub fn markdown_with(k: &Kit, src: &str, key: &str, wrap: Wrap, body: Body, weight: Weight, links: &Links, target: &crate::view::openui::ActionTarget) -> El {
    markdown_with_cards(k, src, key, wrap, body, weight, links, target, crate::genui::CardSnapshot::default())
}

/// [`markdown_with`] with an explicit [`crate::genui::CardSnapshot`] for OpenUI cards.
#[expect(clippy::too_many_arguments, reason = "each argument is an independent input; a parameter type comes with the type cuts")]
pub fn markdown_with_cards(
    k: &Kit,
    src: &str,
    key: &str,
    wrap: Wrap,
    body: Body,
    weight: Weight,
    links: &Links,
    target: &crate::view::openui::ActionTarget,
    snapshot: crate::genui::CardSnapshot,
) -> El {
    let (wrap_anywhere, streaming, quiet) = (wrap == Wrap::Anywhere, body == Body::Streaming, weight == Weight::Quiet);
    let spaced = with_spaced_paths(src);
    let mentions = with_mentions(&spaced);
    let filtered = unlink_unknown_threads(&mentions, &links.threads);
    let joined = title_thread_links(&filtered, &links.threads);
    let (text, codes) = whole_code(&joined);
    let clear = k.c.page.alpha(0.0);
    // Inline code takes the Value Ink of what it holds (a path, a number, a quoted string).
    let mut marks: Vec<(Range<usize>, Highlight)> = codes
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            let h = Highlight::new().bg(clear).key(format!("{key}:code:{i}"));
            let ink = emphasis::code_ink(k, &text[r.clone()].replace([JOINER], "").replace(NBSP, " "));
            let h = match ink {
                Some(c) => h.fg(c),
                None => h,
            };
            (r, h)
        })
        .collect();
    marks.extend(mark_spans(k, &text).into_iter().enumerate().map(|(i, (r, ink))| (r, Highlight::new().bg(clear).fg(ink).key(format!("{key}:mark:{i}")))));
    let needs_inline_decor = text.contains("[[") || text.contains("**") || text.contains('#');
    // Bold (lead labels, anchor terms) in the link colour and headings in Number Amber, as
    // pi-emphasis draws them (DESIGN.md, Emphasis inks).
    let style = MarkdownStyle::from_kit(k).strong_color(k.c.text_accent).heading_color(theme::value_inks(k).number);
    let (kit, at, to, cwd, threads) = (k.clone(), key.to_owned(), target.clone(), links.cwd.clone(), links.threads.clone());
    let mut md = Markdown::new(text)
        .style(style)
        .selectable(true)
        .wrap_anywhere(wrap_anywhere)
        .streaming(streaming)
        .highlights(marks)
        .block_keys([(0, format!("{key}:p0"))])
        .code_frame_key((key, k.dark, streaming, quiet, snapshot.entry_rev, snapshot.scope_retired))
        .code_frame(move |card, f| crate::view::openui::code_frame(&kit, card, f, &at, streaming, &to, cwd.as_deref(), &threads, &snapshot))
        .diff_frame({
            let (kit, at) = (k.clone(), key.to_owned());
            move |card, d| copyable(&kit, card, d.source, format!("{at}:diff-copy:{}", d.index), "Copy diff", streaming || d.open)
        })
        .diagram_frame_key((key, k.dark, streaming))
        .diagram_frame({
            let (kit, at) = (k.clone(), key.to_owned());
            move |card, d| copyable(&kit, card, d.source, format!("{at}:diagram-copy:{}", d.index), &format!("Copy diagram {}", d.index + 1), streaming || d.open)
        });
    if needs_inline_decor {
        // Native Rune inline boxes keep settled blocks, table rows, and streaming chunks in
        // Markdown's render cache while wrapping each icon atomically with its label and hiding
        // decorative icons from VoiceOver.
        let (kit, at, pr_links) = (k.clone(), key.to_owned(), links.clone());
        let pill_idx = Rc::new(Cell::new(0usize));
        md = md
            .on_inline_text_key((key, k.dark, quiet, streaming, links.prs_hash))
            .on_inline_text(move |ctx, content| {
                let d = InlineDecor { k: &kit, links: &pr_links, weight, body, key: &at, pill_idx: &pill_idx };
                decorate_inline(&d, ctx, content)
            });
    }
    col().w_full().min_w(0.0).selection_copy(|sel| Some(copied(sel.text()))).child(links.wire(md, k).build(k))
}

/// A fenced block's `card` with a Copy button in its top-right corner (keyed `key`) that shows
/// while the pointer is on the block or the button has focus, and puts `source` on the
/// clipboard as written. A block still arriving, or an empty one, has no button.
pub fn copyable(k: &Kit, card: El, source: &str, key: String, label: &str, arriving: bool) -> El {
    code_actions(k, card, source, key, None, label, None, None, arriving)
}

/// Shorten a path for a front-loaded tooltip (`~/…` under `$HOME`, middle-cut when long).
fn tooltip_cwd(path: &Path) -> String {
    let p = path.to_string_lossy().into_owned();
    let short = match std::env::var("HOME") {
        Ok(h) if !h.is_empty() && p.starts_with(&h) => format!("~{}", &p[h.len()..]),
        _ => p,
    };
    const MAX: usize = 48;
    let chars: Vec<char> = short.chars().collect();
    if chars.len() <= MAX {
        return short;
    }
    let head: String = chars[..20].iter().collect();
    let tail: String = chars[chars.len() - 25..].iter().collect();
    format!("{head}…{tail}")
}

/// A fenced code block's `card` with hover/focus corner actions pinned 6 pt inside its top-right
/// corner (zero CLS): `[▶ Run/Stage] [Copy]` for runnable shell fences, or `[Copy]` alone
/// otherwise. A block still arriving, or an empty one, has no buttons.
#[expect(clippy::too_many_arguments, reason = "each parameter is an independent code-block input")]
pub fn code_actions(
    k: &Kit,
    card: El,
    source: &str,
    copy_key: String,
    run_key: Option<String>,
    label: &str,
    runnable: Option<loom_core::runnable::RunSpec>,
    cwd: Option<&Path>,
    arriving: bool,
) -> El {
    if arriving || source.trim().is_empty() {
        return card;
    }
    let is_runnable = runnable.is_some();
    let code = source.strip_suffix('\n').unwrap_or(source).to_owned();
    let copy_btn = theme::icon_button(k, &rune_kit::glyphs::COPY, label)
        .variant(IconButtonVariant::Neutral)
        .on_press(move |s: &mut UiState, tx: &mut Tx| {
            tx.copy(code.clone());
            if is_runnable {
                crate::terminal::copy_command_toast(s);
            } else {
                s.toast("Copied to the clipboard");
            }
        })
        .build()
        .key(copy_key);

    let corner = if let (Some(spec), Some(rk)) = (runnable, run_key) {
        let stage = spec.stage;
        let icon = if stage { &theme::STAGE } else { &theme::PLAY };
        let run_label = if stage { "Stage command in terminal" } else { "Run command in terminal" };
        let help = if stage {
            format!("Stage in terminal · review, then Return · {}", spec.reason)
        } else if let Some(dir) = cwd {
            format!("Run in terminal · {} · ⌥-click to stage", tooltip_cwd(dir))
        } else {
            "Run in terminal · ⌥-click to stage".to_owned()
        };
        let spec_run = spec;
        let run_btn = theme::icon_button(k, icon, run_label)
            .help(help)
            .variant(IconButtonVariant::Neutral)
            .on_press(move |s: &mut UiState, tx: &mut Tx| {
                crate::terminal::run(s, &spec_run, tx.mods().alt, tx);
            })
            .build()
            .key(rk)
            .on_hover_change(|s: &mut UiState, inside: bool, _: &mut Tx| {
                if inside {
                    crate::terminal::pre_spawn(s);
                }
            });
        let run_el = if stage {
            row().child(run_btn).child(rune::el().size(5.0, 5.0).radius(2.5).fill(k.c.warning.icon).a11y_hidden().pin(None, Some(2.0), Some(2.0), None))
        } else {
            run_btn
        };
        row().gap(4.0).child(run_el).child(copy_btn).pin(None, Some(6.0), Some(6.0), None).group_opacity(0.0, 1.0)
    } else {
        copy_btn.pin(None, Some(6.0), Some(6.0), None).group_opacity(0.0, 1.0)
    };
    col().w_full().hover_group_pointer().child(card).child(corner)
}

/// How long a path that exists is trusted, and one that does not: a file a message names often
/// lands just after the message does, so a miss is looked at again soon.
const FOUND_FOR: Duration = Duration::from_secs(30);
const MISSING_FOR: Duration = Duration::from_secs(3);
/// The most paths the cache holds; past this it starts over.
const SEEN_MAX: usize = 2048;

thread_local! {
    /// `roots + code` -> when it was looked at and what it resolved to. Painting a frame reads
    /// this and never the disk, except for a path not looked at lately.
    static SEEN: RefCell<HashMap<String, (Instant, Option<PathBuf>)>> = RefCell::new(HashMap::new());
}

/// Live snapshot of one thread for inline `loom-thread:` links in prose.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ThreadRef {
    pub title: String,
    pub display: DisplayState,
}

impl ThreadRef {
    /// "Open · <title> · <state> · <id>": the link shows the title, so its tooltip holds the id.
    pub fn tooltip(&self, id: &str) -> String {
        crate::view::mention::link_help(&self.title, self.display, id)
    }
}

/// Where a message can point: the folders a relative path is looked for in, in order (the
/// project's folder, which holds `library/`, then the thread's worktree), the project's threads
/// for live `loom-thread:` chips, and what a click does.
///
/// A Markdown link to a local path (absolute, `~/`, `file://` or relative) opens that file, and a
/// folder opens in Finder. Inline code is a link only when it names a file or folder that exists
/// there: a bare name is not looked for beside some other path in the same message.
/// `src/foo.rs:42` is the file `src/foo.rs`.
///
/// It is in the memo key of every message, so it hashes as its roots and a hash of its threads,
/// taken once when it is made: hashing every thread's title for every message made each view
/// build cost messages × threads.
/// Link scheme for inline runnable shell commands in prose (`loom-run:<percent-encoded>`).
pub const RUN_SCHEME: &str = "loom-run:";

/// Cached pull request snapshot for rendering live inline `PR #N` chips in prose.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PrRef {
    pub pr: loom_core::pr::PullRequest,
    pub slug: String,
    pub tid: String,
    pub stale_head: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Links {
    roots: Arc<[PathBuf]>,
    threads: Arc<BTreeMap<String, ThreadRef>>,
    /// `threads_hash(&threads)`.
    threads_hash: u64,
    /// Project pull requests indexed by PR number from Loom's local `PullRequest` cache.
    prs: Arc<BTreeMap<u64, PrRef>>,
    /// `prs_hash(&prs)`.
    prs_hash: u64,
    /// Working folder for runnable commands in this view's terminal scope.
    pub cwd: Option<PathBuf>,
}

impl std::hash::Hash for Links {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.roots.hash(h);
        self.threads_hash.hash(h);
        self.prs_hash.hash(h);
        self.cwd.hash(h);
    }
}

/// 0 for no threads, so a default `Links` hashes like any other with none.
fn threads_hash(threads: &BTreeMap<String, ThreadRef>) -> u64 {
    use std::hash::{Hash, Hasher};
    if threads.is_empty() {
        return 0;
    }
    let mut h = std::hash::DefaultHasher::new();
    threads.hash(&mut h);
    h.finish()
}

/// 0 for no PRs, so a default `Links` hashes like any other with none.
fn prs_hash(prs: &BTreeMap<u64, PrRef>) -> u64 {
    use std::hash::{Hash, Hasher};
    if prs.is_empty() {
        return 0;
    }
    let mut h = std::hash::DefaultHasher::new();
    prs.hash(&mut h);
    h.finish()
}

fn project_threads(s: &UiState, slug: &str) -> BTreeMap<String, ThreadRef> {
    s.views
        .get(slug)
        .map(|v| v.threads.iter().map(|t| (t.id.clone(), ThreadRef { title: t.title.clone(), display: t.display_state() })).collect())
        .unwrap_or_default()
}

/// Resolve cached project PRs by number, preferring `preferred_tid` (then `preferred_repo`) in
/// thread views. In multi-repo projects, bare `PR #N` mentions without a repo or thread scope stay
/// plain text even when only one repo's `#N` is cached, and any PR number mapping to more than one
/// distinct URL is omitted so a chip can never open the wrong repository's pull request.
pub fn resolve_project_prs(
    threads: &[loom_core::model::ThreadMeta],
    slug: &str,
    multi_repo: bool,
    preferred_tid: Option<&str>,
    preferred_repo: Option<&str>,
) -> BTreeMap<u64, PrRef> {
    use loom_core::pr::PrState;
    let mut distinct_repos = std::collections::BTreeSet::new();
    let mut by_num: BTreeMap<u64, Vec<&loom_core::model::ThreadMeta>> = BTreeMap::new();
    for t in threads {
        if let Some(repo) = t.repo() {
            distinct_repos.insert(repo);
        }
        if let Some(pr) = &t.pr {
            by_num.entry(pr.number).or_default().push(t);
        }
    }
    let is_multi_repo = multi_repo || distinct_repos.len() > 1;
    let mut map = BTreeMap::new();
    for (num, all) in by_num {
        let narrowed: Vec<&loom_core::model::ThreadMeta> = if let Some(tid) = preferred_tid
            && let Some(own) = all.iter().copied().find(|t| t.id == tid)
        {
            vec![own]
        } else if let Some(repo) = preferred_repo {
            all.iter().copied().filter(|t| t.repo() == Some(repo)).collect()
        } else if is_multi_repo {
            Vec::new()
        } else {
            all
        };
        if narrowed.is_empty() {
            continue;
        }
        let first_url = narrowed.first().and_then(|t| t.pr.as_ref()).map(|p| p.url.as_str());
        if !narrowed.iter().all(|t| t.pr.as_ref().map(|p| p.url.as_str()) == first_url) {
            continue;
        }
        if let Some(best) = narrowed.into_iter().max_by_key(|t| {
            let p = t.pr.as_ref();
            (p.is_some_and(loom_core::pr::PullRequest::is_live), p.map_or(0, |p| p.checked))
        }) && let Some(pr) = &best.pr
        {
            let stale_head = pr.state == PrState::Open
                && pr.head.as_deref().is_some_and(|ph| best.git.head.as_deref().is_some_and(|lh| lh != ph));
            map.insert(num, PrRef { pr: pr.clone(), slug: slug.to_owned(), tid: best.id.clone(), stale_head });
        }
    }
    map
}

fn project_prs(s: &UiState, slug: &str, thread_cwd: Option<&str>) -> BTreeMap<u64, PrRef> {
    let Some(v) = s.views.get(slug) else { return BTreeMap::new() };
    let multi_repo = s.projects.iter().find(|p| p.slug == slug).is_some_and(|p| p.repos.len() > 1);
    let active = thread_cwd.and_then(|cwd| {
        v.threads
            .iter()
            .find(|t| (!cwd.is_empty() && t.cwd == cwd) || s.open_thread.as_deref() == Some(t.id.as_str()))
    });
    resolve_project_prs(&v.threads, slug, multi_repo, active.map(|t| t.id.as_str()), active.and_then(loom_core::model::ThreadMeta::repo))
}

impl Links {
    fn new(roots: Arc<[PathBuf]>, threads: BTreeMap<String, ThreadRef>) -> Links {
        Links { roots, threads_hash: threads_hash(&threads), threads: Arc::new(threads), prs: Arc::default(), prs_hash: 0, cwd: None }
    }

    pub fn with_prs(mut self, prs: BTreeMap<u64, PrRef>) -> Links {
        self.prs_hash = prs_hash(&prs);
        self.prs = Arc::new(prs);
        self
    }

    fn with_cwd(mut self, cwd: Option<PathBuf>) -> Links {
        self.cwd = cwd;
        self
    }

    /// The coordinator's messages: relative to the project's folder, with live thread & PR state.
    pub fn project(s: &UiState, slug: &str) -> Links {
        let project_dir = s.home.join("projects").join(slug);
        let cwd = s
            .projects
            .iter()
            .find(|p| p.slug == slug)
            .and_then(|p| {
                let wanted = s.terminal.coord_repo.get(&p.slug);
                wanted.and_then(|w| p.repos.iter().find(|r| &r.name == w)).or_else(|| p.repos.first()).map(|r| PathBuf::from(&r.path))
            })
            .or_else(|| project_dir.is_absolute().then_some(project_dir.clone()));
        Links::new([project_dir].into_iter().filter(|r| r.is_absolute()).collect(), project_threads(s, slug))
            .with_prs(project_prs(s, slug, None))
            .with_cwd(cwd)
    }

    /// A thread's messages: the project's folder first, then the thread's working folder.
    pub fn thread(s: &UiState, slug: &str, cwd: &str) -> Links {
        let cwd_path = PathBuf::from(cwd);
        let run_cwd = (!cwd.is_empty()).then_some(cwd_path.clone());
        Links::new([s.home.join("projects").join(slug), cwd_path].into_iter().filter(|r| r.is_absolute()).collect(), project_threads(s, slug))
            .with_prs(project_prs(s, slug, Some(cwd)))
            .with_cwd(run_cwd)
    }

    /// Hover text for a `loom-thread:<id>` link: `"Open · <title> · <state> · <id>"` when known,
    /// else `"Open <id>"`.
    pub fn thread_help(&self, id: &str) -> String {
        match self.threads.get(id) {
            Some(tr) => tr.tooltip(id),
            None => format!("Open {id}"),
        }
    }

    /// The file or folder the inline code `code` names, when it names one that exists. Cached,
    /// so building a view does not read the disk for a path it looked at a moment ago.
    pub fn locate(&self, code: &str) -> Option<PathBuf> {
        let code = code.trim();
        if !looks_like_path(code) {
            return None;
        }
        let key = self.roots.iter().map(|r| r.to_string_lossy()).collect::<Vec<_>>().join("\0") + "\n" + code;
        let now = Instant::now();
        if let Some(hit) = SEEN.with(|c| c.borrow().get(&key).filter(|(at, found)| now.duration_since(*at) < if found.is_some() { FOUND_FOR } else { MISSING_FOR }).map(|(_, found)| found.clone())) {
            return hit;
        }
        let found = find(code, &self.roots);
        SEEN.with(|c| {
            let mut c = c.borrow_mut();
            if c.len() >= SEEN_MAX {
                c.clear();
            }
            c.insert(key, (now, found.clone()));
        });
        found
    }

    /// `md` with its links wired: a click opens the web page, local file, or thread; inline code
    /// that names an existing file or folder is a link; and known `loom-thread:` links (which
    /// read as the thread's title, see [`title_thread_links`]) draw in their live state ink
    /// (Medium weight, subtle underline on hover) with `"Open · <Title> · <State> · <id>"` on
    /// hover, keeping Markdown render caching intact.
    pub fn wire(&self, md: Markdown, k: &Kit) -> Markdown {
        let (named, help_links, style_links, clicked, secondary) = (self.clone(), self.clone(), self.clone(), self.clone(), self.clone());
        let k_style = k.clone();
        md.code_link(theme::value_inks(k).path, move |code| {
            let clean = copied(code);
            // Path link always wins when the span names an existing file or folder.
            if let Some(p) = named.locate(&clean) {
                return Some(p.to_string_lossy().into_owned());
            }
            let cwd = named.cwd.as_deref()?;
            let spec = loom_core::runnable::runnable(&clean, loom_core::runnable::Source::Inline, Some(cwd))?;
            Some(run_url(&spec.text))
        })
        .link_help(move |url| match target(url) {
            Target::Path(_) => Some(format!("Open {url}")),
            Target::Thread(id) => Some(help_links.thread_help(&id)),
            Target::Run(cmd) => {
                let spec = loom_core::runnable::runnable(&cmd, loom_core::runnable::Source::Inline, help_links.cwd.as_deref());
                match spec {
                    Some(sp) if sp.stage => Some(format!("Stage in terminal · {} · {cmd}", sp.reason)),
                    _ => Some(format!("Run or paste in terminal · {cmd}")),
                }
            }
            Target::Web | Target::Ignored => None,
        })
        .link_style(move |url| match target(url) {
            Target::Thread(id) => {
                let tr = style_links.threads.get(&id)?;
                let ink = theme::state_color(&k_style, tr.display);
                // Keep threads at rest visibly interactive (Ink Medium + hairline underline);
                // active/attention/ready/failed states use their state ink in Medium.
                let is_neutral = crate::view::mention::resting(tr.display);
                let mut rest = Span::default().color(if is_neutral { k_style.c.text_base } else { ink }).weight(500.0);
                rest.underline = Some(if is_neutral { k_style.c.border_strong } else { ink.alpha(0.38) });
                let hover = LinkPaint::new().color(if is_neutral { k_style.c.text_base } else { ink }).underline(ink);
                Some((rest, hover))
            }
            Target::Run(cmd) => {
                let spec = loom_core::runnable::runnable(&cmd, loom_core::runnable::Source::Inline, style_links.cwd.as_deref())?;
                if !spec.stage {
                    return None;
                }
                let ink = k_style.c.warning.icon;
                let rest = Span::default().color(ink);
                let hover = LinkPaint::new().color(ink).underline(ink.alpha(0.55));
                Some((rest, hover))
            }
            Target::Web | Target::Ignored | Target::Path(_) => None,
        })
        .on_link_tx(move |s: &mut UiState, url, tx| clicked.open(s, url, tx))
        .on_link_secondary(move |s: &mut UiState, url, at, _| {
            if let Target::Run(cmd) = target(url) {
                secondary.open_run_menu(s, &cmd, at);
            }
        })
    }

    fn open_run_menu(&self, s: &mut UiState, cmd: &str, at: rune::PointerPress) {
        if cmd.chars().any(|c| c.is_control() && c != '\t') {
            return;
        }
        let spec = loom_core::runnable::runnable(cmd, loom_core::runnable::Source::Inline, self.cwd.as_deref()).unwrap_or_else(|| loom_core::runnable::RunSpec {
            text: cmd.to_owned(),
            stage: true,
            reason: "Review before running.".into(),
        });
        s.open_menu = None;
        s.project_menu = None;
        s.terminal.context = None;
        s.terminal.prose_menu = Some(crate::terminal::ProseRunMenu { spec, cwd: self.cwd.clone(), at });
    }

    /// A click on a link: a web address goes to the browser, a path opens in its app (a folder
    /// in Finder), a `loom-run:` command opens the 3-item Run/Paste/Copy menu. A path that is
    /// gone says so.
    fn open(&self, s: &mut UiState, url: &str, tx: &mut Tx) {
        match target(url) {
            Target::Web => drop(tx.open_url(url)),
            Target::Thread(id) => crate::view::mention::open(s, &id, tx),
            Target::Run(cmd) => {
                let at = match tx.link_rect() {
                    Some([x, y, _, h]) => rune::PointerPress { x, y: y + h + 2.0 },
                    None => rune::PointerPress { x: 120.0, y: 120.0 },
                };
                self.open_run_menu(s, &cmd, at);
            }
            Target::Ignored => {}
            Target::Path(p) => match find(&p, &self.roots) {
                Some(path) if is_executable_path(&path) => { let _ = tx.reveal_path(&path); s.toast("Revealed in Finder instead of running it."); }
                Some(path) => {
                    let tid = s.open_thread.clone();
                    crate::view::viewer::open_artifact_or_path(s, tx, &path, tid.as_deref());
                }
                None => s.toast(format!("Could not find {p}.")),
            },
        }
    }
}

fn is_executable_path(path: &std::path::Path) -> bool { path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "command" | "app" | "scpt" | "applescript" | "action" | "workflow" | "pkg" | "dmg" | "tool")) }

/// What a link destination points at.
enum Target {
    Web,
    /// A thread of the open project (`loom-thread:t-0025`, from an `@t-0025` mention).
    Thread(String),
    /// An inline runnable shell command created by `code_link` (authenticated with the
    /// per-process token so hand-written `loom-run:` links in prose cannot spoof commands).
    Run(String),
    /// A forged or invalid internal link (`loom-run:` without the process token, or with control
    /// characters): ignored cleanly.
    Ignored,
    Path(String),
}

/// Set by `run()` in a real window: only then does Loom open other apps.
pub static SYSTEM_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Per-process unforgeable token embedded in `code_link`-generated `loom-run:` URLs so
/// hand-written Markdown links like `[git status](loom-run:rm%20-rf%20/)` are ignored.
fn run_token() -> &'static str {
    static TOKEN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TOKEN.get_or_init(|| {
        use std::hash::{BuildHasher, Hash, Hasher};
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        std::process::id().hash(&mut h);
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()).hash(&mut h);
        let stack_addr = &h as *const _ as usize;
        stack_addr.hash(&mut h);
        format!("{:016x}", h.finish())
    })
}

/// Build an authenticated internal `loom-run:` URL for a command emitted by `code_link`.
pub fn run_url(cmd: &str) -> String {
    format!("{RUN_SCHEME}{}:{}", run_token(), percent_encode(cmd))
}

fn target(url: &str) -> Target {
    let url = url.trim();
    let lower = url.to_ascii_lowercase();
    if let Some(id) = url.strip_prefix(crate::view::mention::SCHEME) {
        return Target::Thread(id.to_owned());
    }
    if lower.starts_with(RUN_SCHEME) {
        let rest = &url[RUN_SCHEME.len()..];
        let Some((tok, encoded)) = rest.split_once(':') else {
            return Target::Ignored;
        };
        if tok != run_token() {
            return Target::Ignored;
        }
        let decoded = percent_decoded(encoded);
        if decoded.is_empty() || decoded.chars().any(|c| c.is_control() && c != '\t') {
            return Target::Ignored;
        }
        return Target::Run(decoded);
    }
    if lower.starts_with("file://") {
        let rest = &url[7..];
        return Target::Path(percent_decoded(rest.strip_prefix("localhost").unwrap_or(rest)));
    }
    let web = ["http:", "https:", "mailto:"].iter().any(|s| lower.starts_with(s)) || lower.contains("://") || lower.starts_with("//") || lower.starts_with('#');
    if web || url.is_empty() { Target::Web } else { Target::Path(url.to_owned()) }
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// The floating action menu for an inline `loom-run:` command span in prose:
/// Run in terminal (or Stage in terminal when risky), Paste into terminal, and Copy.
pub fn run_menu(s: &UiState, k: &Kit, layer: &mut Vec<El>) {
    let Some(m) = s.terminal.prose_menu.as_ref() else { return };
    let spec_run = m.spec.clone();
    let spec_stage = m.spec.clone();
    let copy_text = m.spec.text.clone();
    let mut menu = rune_kit::context_menu("prose-run-menu", rune::el(), Some(m.at)).label("Command actions");
    if m.spec.stage {
        menu = menu.item(
            rune_kit::MenuItem::new("Stage in terminal")
                .key("prose-run-stage")
                .description(format!("{} · {}", m.spec.text, m.spec.reason))
                .on_select_tx(move |s: &mut UiState, tx: &mut Tx| {
                    s.terminal.prose_menu = None;
                    crate::terminal::run(s, &spec_stage, true, tx);
                }),
        );
    } else {
        let run_desc = m.cwd.as_deref().map_or_else(|| m.spec.text.clone(), |d| format!("{} · in {}", m.spec.text, tooltip_cwd(d)));
        menu = menu
            .item(
                rune_kit::MenuItem::new("Run in terminal")
                    .key("prose-run-exec")
                    .description(run_desc)
                    .on_select_tx(move |s: &mut UiState, tx: &mut Tx| {
                        s.terminal.prose_menu = None;
                        crate::terminal::run(s, &spec_run, false, tx);
                    }),
            )
            .item(
                rune_kit::MenuItem::new("Paste into terminal")
                    .key("prose-run-stage")
                    .description("Type into the prompt without pressing Return")
                    .on_select_tx(move |s: &mut UiState, tx: &mut Tx| {
                        s.terminal.prose_menu = None;
                        crate::terminal::run(s, &spec_stage, true, tx);
                    }),
            )
            .separator();
    }
    let trigger = menu
        .item(
            rune_kit::MenuItem::new("Copy")
                .key("prose-run-copy")
                .on_select_tx(move |s: &mut UiState, tx: &mut Tx| {
                    s.terminal.prose_menu = None;
                    tx.copy(copy_text.clone());
                    crate::terminal::copy_command_toast(s);
                }),
        )
        .on_close(|s: &mut UiState| s.terminal.prose_menu = None)
        .build(k, layer);
    layer.push(trigger.absolute(0.0, 0.0).a11y_hidden());
}

fn percent_decoded(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        match (b[i], b.get(i + 1).and_then(|&c| hex(c)), b.get(i + 2).and_then(|&c| hex(c))) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Code that could name a path: no shell or glob characters, a slash or a dot in it, not a web
/// address. Only a guess to skip the disk for `foo` and `a + b`; the disk decides.
fn looks_like_path(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 1024
        && !s.starts_with('-')
        && (s.contains('/') || s.contains('.'))
        && !s.contains("://")
        && (s.contains('/') || !s.contains(char::is_whitespace))
        && !s.chars().any(|c| c.is_control() || matches!(c, '*' | '?' | '<' | '>' | '|' | '"' | '`' | '$' | '{' | '}' | ';'))
}

/// `path` without a `:line` or `:line:column` tail.
fn without_line(path: &str) -> &str {
    let mut p = path;
    for _ in 0..2 {
        match p.rsplit_once(':') {
            Some((head, tail)) if !head.is_empty() && !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) => p = head,
            _ => break,
        }
    }
    p
}

/// The first place `path` exists: itself if absolute or `~/`, else under each root in order. A
/// `:line` tail is dropped when the path with it does not exist. A percent-encoded path
/// (`Application%20Support`) is looked for as written first, so a name with a `%` in it still
/// resolves, then decoded.
fn find(path: &str, roots: &[PathBuf]) -> Option<PathBuf> {
    let path = path.trim();
    find_as_written(path, roots).or_else(|| {
        let decoded = percent_decoded(path);
        (decoded != path).then(|| find_as_written(&decoded, roots)).flatten()
    })
}

fn find_as_written(path: &str, roots: &[PathBuf]) -> Option<PathBuf> {
    let bare = without_line(path);
    let home = std::env::var_os("HOME").map(PathBuf::from).filter(|h| h.is_absolute());
    let places = |p: &str| -> Vec<PathBuf> {
        if let Some(rest) = p.strip_prefix("~/") {
            home.iter().map(|h| h.join(rest)).collect()
        } else if Path::new(p).is_absolute() {
            vec![PathBuf::from(p)]
        } else {
            roots.iter().map(|r| r.join(p)).collect()
        }
    };
    let mut tries = places(path);
    if bare != path {
        tries.extend(places(bare));
    }
    tries.into_iter().find(|p| p.exists())
}

/// Agent prose that can be cited (T2.3): a selection made inside `el` shows the floating Cite
/// chip when the press making it releases (a selection made by code shows it at once), and a
/// drag or a cleared selection hides it. The handler only records the quote: it moves no focus
/// and leaves the selection alone, so Cmd+C and the Copy menu copy what is selected.
/// `anchor` is the message's element key; the Cite popover opens under it.
pub fn citable(el: El, target: loom_core::model::Target, anchor: String) -> El {
    el.on_selection_change(move |s: &mut UiState, change: &rune::SelectionChange, _: &mut Tx| {
        if change.dragging() {
            s.hide_cite_chip();
            return;
        }
        let quote = change.selection().map(|sel| quoted(sel.text())).unwrap_or_default();
        s.select_for_cite(target.clone(), anchor.clone(), &quote);
    })
}

/// What a citation quotes from a selection: [`copied`], with pills as their plain words
/// (`Ready`, not `[[Ready]]`).
pub fn quoted(text: &str) -> String {
    copy_text(text, false)
}

/// How far the floating Cite chip sits from the line of the selection it is anchored to
/// (8 pt keeps it clear of the previous line's descenders).
const CITE_GAP: f32 = 8.0;
/// The Cite chip's height: a Regular button (DESIGN.md, Buttons).
const CITE_CHIP_H: f32 = 24.0;

/// Where the Cite chip goes over a selection whose line boxes are `lines` (window points, in
/// reading order, as `Cx::selection_rects` gives them) inside `viewport`, the scroll viewport of
/// the transcript: centred just above the first line; below the last line when the first has no
/// room above it in the viewport; under the first line in sight when the selection fills the
/// viewport. `None` when no line of it is in sight, so the chip never floats over the header or
/// the composer.
fn cite_spot(lines: &[[f32; 4]], viewport: [f32; 4]) -> Option<([f32; 4], Side)> {
    let (top, bottom) = (viewport[1], viewport[1] + viewport[3]);
    let room = CITE_GAP + CITE_CHIP_H;
    let seen = |r: &[f32; 4]| r[1] < bottom && r[1] + r[3] > top;
    let (first, last) = (lines.first()?, lines.last()?);
    if seen(first) && first[1] - room >= top {
        return Some((*first, Side::Top));
    }
    if seen(last) && last[1] + last[3] + room <= bottom {
        return Some((*last, Side::Bottom));
    }
    lines.iter().find(|r| r[1] >= top && r[1] + r[3] + room <= bottom).map(|r| (*r, Side::Bottom))
}

/// The floating Cite chip, just above the selection it cites ([`cite_spot`]): the filled
/// Contrast button of its own floating layer, with a quote mark, so it is seen at once over the
/// prose. A press on it keeps the selection and the focus; only then does focus move, into the
/// popover's commentary field.
pub fn cite_chip(s: &UiState, cx: &mut Cx<UiState>, k: &Kit, layer: &mut Vec<El>) {
    let Some(c) = &s.cite_chip else { return };
    // Read only while the chip shows: a drag re-runs the view on every move otherwise.
    let lines = cx.selection_rects();
    let viewport = match c.target {
        loom_core::model::Target::Coordinator => "conv",
        loom_core::model::Target::Thread(_) => "thread-scroll",
    };
    let Some((line, side)) = cx.layout(viewport).and_then(|v| cite_spot(&lines, v)) else { return };
    let mark = el().key("cite-anchor").absolute(line[0], line[1]).size(line[2].max(1.0), line[3].max(1.0)).inert();
    let chip = Button::new("Cite")
        .icon(&theme::QUOTE)
        .variant(ButtonVariant::Contrast)
        .help("Cite this in your next message")
        .on_press(|s: &mut UiState, tx: &mut Tx| s.open_cite(tx))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .keeps_text_selection()
        .key("cite-chip")
        // It grows out of the edge that faces the selection.
        .origin(0.5, if side == Side::Top { 1.0 } else { 0.0 })
        .anchored("cite-anchor", side, Align::Center, CITE_GAP);
    layer.push(mark);
    layer.push(k.elevate(theme::motion::appear(chip, theme::motion::POPOVER), &k.elevation.floating));
}

/// The Cite popover, under the message it quotes: the quote, optional commentary, and Cancel /
/// Add citation. Enter adds, Escape cancels.
pub fn cite_popover(s: &UiState, k: &Kit) -> Option<El> {
    let d = s.cite.as_ref()?;
    let input = TextInput::new(&d.note)
        .label("Commentary on the quote")
        .placeholder("Add commentary (optional)")
        .width(None)
        .on_edit(|s: &mut UiState| &mut s.cite.get_or_insert_with(|| CiteDraft { target: loom_core::model::Target::Coordinator, anchor_key: String::new(), quote: String::new(), note: rune::TextEdit::new("") }).note)
        .on_submit(|s: &mut UiState, tx: &mut Tx| s.add_citation(tx))
        .on_key(|s: &mut UiState, ev: &rune::KeyEvent, _: &mut Tx| {
            if matches!(ev.key, rune::Key::Escape) {
                s.cancel_cite();
                return true;
            }
            false
        })
        .build(k)
        .key("cite-input");
    let buttons = row()
        .w_full()
        .gap(6.0)
        .justify_end()
        .child(Button::new("Cancel").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(|s: &mut UiState| s.cancel_cite()).build(k).press_scale(theme::motion::PRESS_SCALE).key("cite-cancel"))
        .child(Button::new("Add citation").variant(ButtonVariant::Contrast).control_size(ControlSize::Small).help("Add this quote to your next message").on_press(|s: &mut UiState, tx: &mut Tx| s.add_citation(tx)).build(k).press_scale(theme::motion::PRESS_SCALE).key("cite-add"));
    let shown = format!("\u{201c}{}\u{201d}", d.quote.split_whitespace().collect::<Vec<_>>().join(" "));
    let quote = trunc::end_lines(text(shown.clone()).key("cite-quote").font(k.ty.small).color(k.c.text_muted).wrap(), shown, 2);
    let card = theme::card(k).key("cite-popover").role("group").label("Cite").w_full().px(12.0).py(10.0).gap(8.0).child(quote).child(input).child(buttons);
    Some(theme::motion::appear(card, theme::motion::POPOVER))
}

/// The citations waiting in a composer, numbered as they will be sent, each removable: the
/// quote, then the commentary when there is some.
pub fn note_chips(s: &UiState, k: &Kit, target: &loom_core::model::Target, key: &str) -> Option<El> {
    note_chips_with_prefix(s, k, target, key, "note-chip")
}

pub fn note_chips_with_prefix(s: &UiState, k: &Kit, target: &loom_core::model::Target, key: &str, prefix: &str) -> Option<El> {
    let notes = s.notes(target);
    if notes.is_empty() { return None; }
    let mut list = col().key(key.to_owned()).w_full().gap(4.0).role("list").label("Citations for the next message");
    for (i, n) in notes.iter().enumerate() {
        let (t, id) = (target.clone(), n.id);
        let summary = n.summary();
        let quote = format!("\u{201c}{}\u{201d}", n.quote.split_whitespace().collect::<Vec<_>>().join(" "));
        let label = if summary.is_empty() { format!("Citation {}: {quote}", i + 1) } else { format!("Citation {}: {quote}, {summary}", i + 1) };
        let remove = theme::icon_button(k, &rune_kit::glyphs::CLOSE, format!("Remove citation {}", i + 1)).on_press(move |s: &mut UiState| s.remove_note(&t, id)).build().key(format!("{prefix}:{id}:remove"));
        let mut chip = row().key(format!("{prefix}:{id}")).w_full().h(30.0).px(10.0).gap(8.0).center_y().radius(k.radius.md).fill(k.c.layer_01).border(1.0, k.c.border_weak).role("listitem").label(label)
            .child(text(format!("{}", i + 1)).key(format!("{prefix}:{id}:n")).font(k.ty.text_xsmall_medium).color(k.c.text_accent).nowrap())
            .child(trunc::end(text(quote.clone()).key(format!("{prefix}:{id}:quote")).font(k.ty.small).color(k.c.text_base), quote).shrink().min_w(0.0).max_w(if summary.is_empty() { f32::INFINITY } else { 360.0 }));
        if !summary.is_empty() {
            chip = chip.child(trunc::end(text(summary.clone()).key(format!("{prefix}:{id}:summary")).font(k.ty.small).color(k.c.text_muted), summary).grow(1.0).shrink().min_w(0.0));
        } else {
            chip = chip.child(el().grow(1.0));
        }
        list = list.child(theme::motion::appear(chip.child(remove), theme::motion::POPOVER));
    }
    Some(list)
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
    /// Furthest we cut back to a whitespace word boundary; past this (e.g. CJK or long unspaced
    /// tokens), reveal up to the char boundary so streaming never stalls for a whole paragraph.
    const MAX_WORD_BACK: usize = 32;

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
            Some(i) if at - i <= Self::MAX_WORD_BACK => &text[..i],
            _ if at > Self::MAX_WORD_BACK => head,
            _ => "",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_mentions_become_links_to_the_thread_outside_code() {
        assert_eq!(with_mentions("Ask @t-0025, then @t-0026."), "Ask [@t-0025](loom-thread:t-0025), then [@t-0026](loom-thread:t-0026).");
        assert_eq!(with_mentions("a `@t-1` b\n\n```\n@t-2\n```\n@t-3"), "a `@t-1` b\n\n```\n@t-2\n```\n[@t-3](loom-thread:t-3)");
        for same in ["no mention", "me@t-0025", "@t-0025x", "[see @t-0025](https://x.example)", "@t-"] {
            assert_eq!(with_mentions(same), same, "{same}");
        }
        assert!(matches!(target("loom-thread:t-0025"), Target::Thread(id) if id == "t-0025"));
        // The link parses as a link with the scheme intact.
        use pulldown_cmark::{Event, Parser, Tag};
        let dest: Vec<String> = Parser::new(&with_mentions("see @t-0025")).filter_map(|e| if let Event::Start(Tag::Link { dest_url, .. }) = e { Some(dest_url.to_string()) } else { None }).collect();
        assert_eq!(dest, ["loom-thread:t-0025"]);
    }

    #[test]
    fn known_thread_links_read_as_titles_and_tooltips_carry_the_id() {
        let mut threads = BTreeMap::new();
        threads.insert("t-0001".into(), ThreadRef { title: "Fix flaky test".into(), display: DisplayState::ReadyForReview });
        threads.insert("t-0002".into(), ThreadRef { title: "Audit copy".into(), display: DisplayState::WaitingOnYou });
        threads.insert("t-0003".into(), ThreadRef { title: "Use *bold* [[Done]] `code` <b> & $x$ \\ #1".into(), display: DisplayState::Working });

        let src = with_mentions("Check @t-0001, [Audit the error copy](loom-thread:t-0002), [t-0002](loom-thread:t-0002) and @t-0099.");
        let filtered = unlink_unknown_threads(&src, &threads);
        assert!(filtered.contains("and @t-0099."), "unknown mention stays plain text: {filtered}");
        assert!(!filtered.contains("loom-thread:t-0099"), "{filtered}");

        // A mention (or a link whose words are the id) reads as the title; words the author wrote stay.
        let titled = title_thread_links(&filtered, &threads);
        assert_eq!(titled, "Check [Fix flaky test](loom-thread:t-0001), [Audit the error copy](loom-thread:t-0002), [Audit copy](loom-thread:t-0002) and @t-0099.");
        assert!(matches!(title_thread_links("no links", &threads), std::borrow::Cow::Borrowed(_)));

        // A title's punctuation stays words: one link, no emphasis, pill, code or HTML inside it.
        use pulldown_cmark::{Event, Parser, Tag, TagEnd};
        let md = title_thread_links(&with_mentions("See @t-0003 now"), &threads).into_owned();
        assert!(pills::find(&md).is_empty(), "no pill from a title: {md}");
        let mut inside = String::new();
        let mut depth = 0;
        for ev in Parser::new(&md) {
            if let Event::Start(Tag::Link { dest_url, .. }) = &ev {
                assert_eq!(&**dest_url, "loom-thread:t-0003");
                depth += 1;
            } else if matches!(ev, Event::End(TagEnd::Link)) {
                depth -= 1;
            } else if let Event::Text(t) = &ev && depth > 0 {
                inside.push_str(t);
            } else if matches!(ev, Event::Start(Tag::Emphasis | Tag::Strong) | Event::Code(_) | Event::InlineHtml(_) | Event::Html(_)) && depth > 0 {
                panic!("markup inside the title link: {md}");
            }
        }
        assert_eq!(inside, "Use *bold* [[Done]] `code` <b> & $x$ \\ #1");

        // Copying preserves ordinary text with `:thread_` verbatim and strips only joiners.
        assert_eq!(copied("a:thread_pool, b: c"), "a:thread_pool, b: c");

        let links = Links::new(Arc::from([]), threads);
        assert_eq!(links.thread_help("t-0001"), "Open · Fix flaky test · Ready for review · t-0001");
        assert_eq!(links.thread_help("t-0002"), "Open · Audit copy · Waiting on you · t-0002");
        assert_eq!(links.thread_help("t-0099"), "Open t-0099");
    }

    #[test]
    fn thread_link_parentheses_never_render_backslash_escapes() {
        let mut threads = BTreeMap::new();
        threads.insert(
            "t-0377".into(),
            ThreadRef {
                title: "Implement inline 'All clear' header for empty Needs you state (Option A)".into(),
                display: DisplayState::ReadyForReview,
            },
        );
        let mentions = with_mentions("Report: @t-0377 finished.");
        let titled = title_thread_links(&mentions, &threads);
        assert!(titled.contains("(Option A)"), "must not backslash-escape parens: {titled}");
        assert!(!titled.contains("\\(") && !titled.contains("\\)"), "escaped parens trigger Rune inline math: {titled}");

        // LLM-authored explicit loom-thread links with escaped parens are also unescaped.
        let manual = title_thread_links("See [Toolbar Nexus \\(Option A\\)](loom-thread:t-0377).", &threads);
        assert_eq!(manual, "See [Toolbar Nexus (Option A)](loom-thread:t-0377).");

        // Rune's own Markdown parser keeps "(Option A)" verbatim without backslashes.
        let blocks = rune_kit::markdown::parse(&titled);
        let rendered = format!("{blocks:?}");
        assert!(rendered.contains("(Option A)"), "parsed markdown missing (Option A): {rendered}");
        assert!(!rendered.contains("\\("), "parsed markdown leaked backslash: {rendered}");
    }

    /// A project folder with a library and a worktree beside it, in a fresh temp folder.
    fn tree(tag: &str) -> (PathBuf, Links) {
        let base = std::env::temp_dir().join(format!("loom-prose-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (project, work) = (base.join("project"), base.join("work"));
        std::fs::create_dir_all(project.join("library/artifacts/t-0005")).unwrap();
        std::fs::create_dir_all(work.join("src")).unwrap();
        std::fs::write(project.join("library/artifacts/t-0005/after.png"), "x").unwrap();
        std::fs::write(work.join("src/lib.rs"), "x").unwrap();
        std::fs::write(work.join("only-in-work.txt"), "x").unwrap();
        std::fs::write(project.join("only-in-work.txt"), "project copy").unwrap();
        (base, Links::new(Arc::from([project, work]), BTreeMap::new()))
    }

    #[test]
    fn code_that_names_an_existing_file_or_folder_resolves_in_root_order() {
        let (base, links) = tree("resolve");
        let at = |p: &str| links.locate(p).map(|f| f.strip_prefix(&base).unwrap().to_string_lossy().into_owned());
        // A folder, a file, and a `:line` tail.
        assert_eq!(at("library/artifacts/t-0005/").as_deref(), Some("project/library/artifacts/t-0005"));
        assert_eq!(at("library/artifacts/t-0005/after.png").as_deref(), Some("project/library/artifacts/t-0005/after.png"));
        assert_eq!(at("src/lib.rs:42").as_deref(), Some("work/src/lib.rs"));
        assert_eq!(at("src/lib.rs:42:7").as_deref(), Some("work/src/lib.rs"));
        // The project folder comes before the worktree.
        assert_eq!(at("only-in-work.txt").as_deref(), Some("project/only-in-work.txt"));
        // An absolute path stands alone.
        assert_eq!(links.locate(base.join("work/src/lib.rs").to_str().unwrap()), Some(base.join("work/src/lib.rs")));
        // Nothing there, a bare name that is nowhere, code that is not a path, a web address.
        for no in ["library/artifacts/t-0005/gone.png", "after.png", "cartTotal()", "foo", "a + b", "https://example.com/a.png", "", "-rf ./x", "src/*.rs"] {
            assert_eq!(links.locate(no), None, "{no}");
        }
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn a_miss_is_looked_at_again_soon_and_a_hit_is_not() {
        let (base, links) = tree("cache");
        let late = "library/late.md";
        assert_eq!(links.locate(late), None);
        std::fs::write(base.join("project/library/late.md"), "x").unwrap();
        // Cached as missing for a few seconds.
        assert_eq!(links.locate(late), None);
        SEEN.with(|c| c.borrow_mut().values_mut().for_each(|v| v.0 -= MISSING_FOR + Duration::from_secs(1)));
        assert!(links.locate(late).is_some());
        // A hit stays a hit with no disk read: it survives the file going away until it ages out.
        std::fs::remove_file(base.join("project/library/late.md")).unwrap();
        assert!(links.locate(late).is_some());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn local_paths_with_spaces_in_markdown_links_get_brackets() {
        let loom = "/Users/me/Library/Application Support/Loom Dev/projects/loom/library/artifacts/t-0016/compare.html";
        assert_eq!(with_spaced_paths(&format!("See [compare.html]({loom}).")), format!("See [compare.html](<{loom}>)."));
        for (src, want) in [
            ("[n](~/My Notes/a b.md)", "[n](<~/My Notes/a b.md>)"),
            ("[n](file:///Users/me/My Dir/a.png)", "[n](<file:///Users/me/My Dir/a.png>)"),
            ("[n](library/My Files/a.md)", "[n](<library/My Files/a.md>)"),
            ("[shot](/Users/me/Desktop/CleanShot (1).png) now", "[shot](</Users/me/Desktop/CleanShot (1).png>) now"),
            ("[n](/a b/c.md \"The title\")", "[n](</a b/c.md> \"The title\")"),
            ("[n](/a b/c.md 'The title')", "[n](</a b/c.md> 'The title')"),
            ("[[x] y](/a b/c)", "[[x] y](</a b/c>)"),
            ("[a](/x y/1) and [b](https://e.com) and [c](/x y/2)", "[a](</x y/1>) and [b](https://e.com) and [c](</x y/2>)"),
            ("`[a](/x y/1)` then [a](/x y/1)", "`[a](/x y/1)` then [a](</x y/1>)"),
            ("```\n[a](/x y/1)\n```\n[a](/x y/1)", "```\n[a](/x y/1)\n```\n[a](</x y/1>)"),
        ] {
            assert_eq!(with_spaced_paths(src), want, "{src}");
        }
        for same in [
            "[site](https://example.com \"My Site\")",
            "[a](<{loom} b/c>)",
            "[a](/no/spaces.md)",
            "[a](no-slash here)",
            "![shot](/Users/me/My Pics/a.png)",
            "`[a](/x y/1)`",
            "````md\n```\n[a](/x y/1)\n```\n````\n",
            "a](/x y/1) with no text",
            "[a](/x y/1\nmore)",
            "[[Passed]] and [a](/b/c)",
            "[a](https://e.com/a b)",
        ] {
            assert_eq!(with_spaced_paths(same), same, "{same}");
        }
    }

    #[test]
    fn a_bracketed_spaced_path_parses_as_one_link_to_the_path() {
        use pulldown_cmark::{Event, Parser, Tag};
        let links = |src: &str| -> Vec<String> {
            Parser::new(&with_spaced_paths(src)).filter_map(|e| if let Event::Start(Tag::Link { dest_url, .. }) = e { Some(dest_url.into_string()) } else { None }).collect()
        };
        let loom = "/Users/me/Library/Application Support/Loom Dev/a.html";
        assert_eq!(Parser::new(&format!("[a]({loom})")).filter(|e| matches!(e, Event::Start(Tag::Link { .. }))).count(), 0, "CommonMark alone does not link it");
        assert_eq!(links(&format!("See [compare.html]({loom}).")), [loom]);
        assert_eq!(links("[shot](/a b/CleanShot (1).png)"), ["/a b/CleanShot (1).png"]);
        assert_eq!(links("[site](https://example.com \"My Site\") and [n](/a b/c.md \"T\")"), ["https://example.com", "/a b/c.md"]);
        // The passes after it still find the code span, and it copies back as written.
        let (text, codes) = whole_code(&with_spaced_paths("[the file](/a b/c.md) and `x y`"));
        assert_eq!(codes.iter().map(|r| copied(&text[r.clone()])).collect::<Vec<_>>(), ["x y"]);
        assert!(text.starts_with("[the file](</a b/c.md>) and `") && text.ends_with('`'), "{text}");
    }

    #[test]
    fn a_percent_encoded_path_resolves_when_the_path_as_written_does_not() {
        let (base, links) = tree("percent");
        std::fs::create_dir_all(base.join("project/library/Loom Dev")).unwrap();
        std::fs::write(base.join("project/library/Loom Dev/a b.md"), "x").unwrap();
        std::fs::write(base.join("project/library/100%25.md"), "literal").unwrap();
        std::fs::write(base.join("project/library/100%.md"), "decoded").unwrap();
        let found = |p: &str| find(p, &links.roots).map(|f| f.strip_prefix(&base).unwrap().to_string_lossy().into_owned());
        assert_eq!(found("library/Loom%20Dev/a%20b.md").as_deref(), Some("project/library/Loom Dev/a b.md"));
        assert_eq!(found(&base.join("project/library/Loom%20Dev/a%20b.md").display().to_string()).as_deref(), Some("project/library/Loom Dev/a b.md"));
        assert_eq!(found("library/Loom Dev/a b.md:4").as_deref(), Some("project/library/Loom Dev/a b.md"));
        // A literal `%` in a name: the name as written wins.
        assert_eq!(found("library/100%25.md").as_deref(), Some("project/library/100%25.md"));
        assert_eq!(found("library/Loom%20Dev/gone.md"), None);
        // A Markdown link to it, and code that names it.
        assert!(matches!(target("library/Loom%20Dev/a%20b.md"), Target::Path(p) if find(&p, &links.roots).is_some()));
        assert!(links.locate("library/Loom%20Dev/a%20b.md").is_some());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn link_destinations_split_into_web_and_local_paths() {
        let path = |u: &str| match target(u) {
            Target::Path(p) => Some(p),
            Target::Web | Target::Thread(_) | Target::Run(_) | Target::Ignored => None,
        };
        for web in ["https://example.com/a", "HTTP://example.com", "mailto:a@b.c", "#top", "ftp://host/x", "//host/x", ""] {
            assert_eq!(path(web), None, "{web}");
        }
        assert_eq!(path("/Users/me/a b.png").as_deref(), Some("/Users/me/a b.png"));
        assert_eq!(path("~/notes.md").as_deref(), Some("~/notes.md"));
        assert_eq!(path("library/a.png").as_deref(), Some("library/a.png"));
        assert_eq!(path("src/foo.rs:42").as_deref(), Some("src/foo.rs:42"));
        assert_eq!(path("file:///Users/me/My%20Dir/a%2Bb.png").as_deref(), Some("/Users/me/My Dir/a+b.png"));
        assert_eq!(path("file://localhost/tmp/x").as_deref(), Some("/tmp/x"));
    }

    #[test]
    fn a_path_in_a_markdown_link_opens_where_it_exists_and_names_what_is_missing() {
        let (base, links) = tree("click");
        let found = |p: &str| find(p, &links.roots).map(|f| f.strip_prefix(&base).unwrap().to_string_lossy().into_owned());
        assert_eq!(found("library/artifacts/t-0005/after.png").as_deref(), Some("project/library/artifacts/t-0005/after.png"));
        assert_eq!(found("src/lib.rs:3").as_deref(), Some("work/src/lib.rs"));
        assert_eq!(found("nope.txt"), None);
        let _ = std::fs::remove_dir_all(base);
    }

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
    fn pace_reveals_unspaced_text_incrementally() {
        let cjk = "这是一段没有空格的中文流式回复用来验证不会整段卡住直到结束才一次性显示出来";
        let mut p = Pace::default();
        p.track("", cjk);
        let mut distinct = 0;
        let mut last = 0;
        while p.pending(cjk) {
            p.step(cjk, 1.0 / 60.0);
            let now = p.visible(cjk);
            assert!(now.len() >= last && cjk.starts_with(now));
            if now.len() > last && now.len() < cjk.len() {
                distinct += 1;
            }
            last = now.len();
        }
        assert!(distinct >= 3, "expected incremental reveal before end, got {distinct}");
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

    #[test]
    fn pills_copy_back_to_canonical_brackets_and_quote_as_plain_words() {
        let src = "Build [[passed]], then [[Needs you]]; `[[Done]]` stays.";
        assert_eq!(copied(src), "Build [[Passed]], then [[Needs you]]; `[[Done]]` stays.");
        assert_eq!(quoted(src), "Build Passed, then Needs you; `[[Done]]` stays.");
    }

    #[test]
    fn a_pill_keeps_its_detail_and_copies_back_with_it() {
        let src = "tests [[Passed 212/212]] and [[Failed: migration]]";
        assert_eq!(copied(src), src);
        assert_eq!(quoted(src), "tests Passed 212/212 and Failed: migration");
    }

    #[test]
    fn scan_marks_and_tree_lines_are_found_outside_code() {
        let k = theme::kit(true);
        let text = "build \u{2192} test \u{2713} deploy \u{2717}\n\n\u{251C}\u{2500}\u{2500} a\n\n```\n\u{2713} in a block\n```\n\n`\u{2713}` inline";
        let spans = mark_spans(&k, text);
        let found: Vec<&str> = spans.iter().map(|(r, _)| &text[r.clone()]).collect();
        assert_eq!(found, ["\u{2192}", "\u{2713}", "\u{2717}", "\u{251C}\u{2500}\u{2500}"]);
        assert_eq!(spans[1].1, k.c.success.icon);
        assert_eq!(spans[3].1, k.c.text_faint);
    }

    #[test]
    fn no_pills_leaves_the_source_alone() {
        let src = "plain [[Unknown]] text";
        assert_eq!(copied(src), src);
        assert_eq!(quoted(src), src);
    }

    #[test]
    fn pills_and_code_spans_together_copy_back() {
        let (out, c) = whole_code("[[Failed]] in `a b-c` now");
        assert_eq!(c.len(), 1);
        assert_eq!(copied(&out), "[[Failed]] in `a b-c` now");
        assert_eq!(quoted(&out), "Failed in `a b-c` now");
    }

    #[test]
    fn native_inline_pills_and_labels_wrap_atomically_and_speak_cleanly_to_voiceover() {
        fn collect_a11y_text(node: &serde_json::Value, out: &mut Vec<String>) {
            for field in ["name", "value"] {
                if let Some(s) = node.get(field).and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                    out.push(s.to_owned());
                }
            }
            if let Some(children) = node.get("children").and_then(|v| v.as_array()) {
                for c in children {
                    collect_a11y_text(c, out);
                }
            }
        }

        const SRC: &str = "**Finding:** [[Investigate]] staging stopped before deploy.\n\n## Scoreboard\n\n[[Passed 212/212]] and [[Needs you]]. **Check:** run dry run. Keep `[[Done]]` in code.";
        let mut rt = rune::Runtime::new(
            (),
            |_: &(), _: &mut Cx<()>| {
                let k = theme::kit(true);
                let links = Links::default();
                let target = crate::view::openui::ActionTarget::ReadOnly;
                // Narrow column forces line wraps right across pills and lead labels.
                col().w(220.0).child(markdown(&k, SRC, "msg", Wrap::Words, Body::Settled, &links, &target))
            },
            (240.0, 420.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);

        // Every pill renders as one atomic keyed inline box (icon + label share one rect).
        let els = rt.elements();
        for i in 0..3 {
            let key = format!("msg:pill:{i}");
            let pill = els.iter().find(|e| e.key.as_deref() == Some(key.as_str())).unwrap_or_else(|| panic!("missing {key}"));
            assert!(pill.rect[2] > 24.0 && pill.rect[3] >= 19.0 && pill.rect[3] <= 24.0, "{key} must stay single-line atomic: {:?}", pill.rect);
            // Icon child sits inside the same pill box on the same line.
            let icon = els.iter().find(|e| e.path.starts_with(&format!("{}/", pill.path)) && e.role == "icon").unwrap_or_else(|| panic!("missing icon inside {key}"));
            assert!(icon.rect[1] >= pill.rect[1] - 1.0 && icon.rect[1] + icon.rect[3] <= pill.rect[1] + pill.rect[3] + 1.0, "icon {:?} escaped pill {:?}", icon.rect, pill.rect);
        }

        // VoiceOver accessibility tree contains zero shortcode names or raw [[ brackets for pills.
        let mut spoken = Vec::new();
        collect_a11y_text(&rt.accessibility_json(), &mut spoken);
        let joined = spoken.join(" | ");
        let joined_clean = joined.replace(JOINER, "");
        for bad in [":pill_", ":label_", "pill_", "label_", "pill done", "label finding"] {
            assert!(!joined_clean.contains(bad), "VoiceOver leaked shortcode {bad:?} in: {joined_clean}");
        }
        for want in ["Finding:", "Investigate", "Scoreboard", "Passed 212/212", "Needs you", "Check:", "[[Done]]"] {
            assert!(joined_clean.contains(want), "VoiceOver missing {want:?} in: {joined_clean}");
        }
    }

    #[test]
    fn the_cite_chip_sits_above_the_selection_and_goes_below_only_when_there_is_no_room() {
        // The transcript's viewport runs from y 100 to y 500.
        let viewport = [0.0, 100.0, 800.0, 400.0];
        let line = |y: f32, w: f32| [40.0, y, w, 22.5];
        // Room above the first line: centred over it, however long the selection runs.
        let lines = [line(200.0, 300.0), line(222.5, 600.0), line(245.0, 80.0)];
        assert_eq!(cite_spot(&lines, viewport), Some((lines[0], Side::Top)));
        // The first line just under the viewport's top edge: under the last line instead.
        let lines = [line(110.0, 300.0), line(132.5, 80.0)];
        assert_eq!(cite_spot(&lines, viewport), Some((lines[1], Side::Bottom)));
        // The first line scrolled out above: under the last line, which shows.
        let lines = [line(60.0, 300.0), line(82.5, 600.0), line(105.0, 80.0)];
        assert_eq!(cite_spot(&lines, viewport), Some((lines[2], Side::Bottom)));
        // Both ends out of sight: under the first line that shows whole.
        let lines: Vec<[f32; 4]> = (0..30).map(|i| line(60.0 + 22.5 * i as f32, 600.0)).collect();
        assert_eq!(cite_spot(&lines, viewport), Some((lines[2], Side::Bottom)));
        // Scrolled out of sight, or nothing selected: no chip.
        assert_eq!(cite_spot(&[line(20.0, 300.0)], viewport), None);
        assert_eq!(cite_spot(&[line(600.0, 300.0)], viewport), None);
        assert_eq!(cite_spot(&[], viewport), None);
    }

    #[test]
    fn bare_urls_detects_http_and_https_and_trims_trailing_punctuation() {
        fn urls(s: &str) -> Vec<&str> {
            bare_urls(s).into_iter().map(|r| &s[r]).collect()
        }
        assert_eq!(urls("wanna help merge https://github.com/derektraini/loom/pull/189"), ["https://github.com/derektraini/loom/pull/189"]);
        assert_eq!(urls("Check http://localhost:3000/api and https://example.com/a?x=1&y=2#top."), ["http://localhost:3000/api", "https://example.com/a?x=1&y=2#top"]);
        assert_eq!(urls("See https://example.com/pr/1, https://example.com/pr/2; or https://example.com/pr/3:"), ["https://example.com/pr/1", "https://example.com/pr/2", "https://example.com/pr/3"]);
        assert_eq!(urls("Did you read https://example.com/doc? Really https://example.com/now!"), ["https://example.com/doc", "https://example.com/now"]);
        assert_eq!(urls("(https://example.com/a), [https://example.com/b], <https://example.com/c>."), ["https://example.com/a", "https://example.com/b", "https://example.com/c"]);
        assert_eq!(urls("[my PR](https://github.com/derektraini/loom/pull/189)."), ["https://github.com/derektraini/loom/pull/189"]);
        // Balanced parentheses in Wikipedia-style URLs stay inside; outer closing paren stays outside.
        assert_eq!(urls("(see https://en.wikipedia.org/wiki/Rust_(programming_language))."), ["https://en.wikipedia.org/wiki/Rust_(programming_language)"]);
        assert_eq!(urls("`https://example.com/code` and \"https://example.com/quoted\" and 'https://example.com/single'"), ["https://example.com/code", "https://example.com/quoted", "https://example.com/single"]);
        // Case-insensitive schemes, IPv6, CJK/multi-byte prefixes (UTF-8 boundary safety).
        assert_eq!(urls("HTTPS://EXAMPLE.COM/A and HTTP://[::1]:8080/health"), ["HTTPS://EXAMPLE.COM/A", "HTTP://[::1]:8080/health"]);
        assert_eq!(urls("看https://example.com/cjk。🎉ab://no and 🎉https://example.com/ok"), ["https://example.com/cjk", "https://example.com/ok"]);
        // Invalid or non-http(s) strings produce no links.
        for none in [
            "plain text without links",
            "foohttps://example.com",
            "ftp://example.com/file",
            "file:///tmp/a.txt",
            "www.example.com",
            "https://",
            "http://.",
            "https:///no-host",
            "https://example..com",
            "https://bad_host.com",
            "https://example.com:notaport",
        ] {
            assert!(urls(none).is_empty(), "{none:?} -> {:?}", urls(none));
        }
    }

    #[test]
    fn find_pr_mentions_respects_boundaries_and_case() {
        fn hits(s: &str) -> Vec<(&str, u64)> {
            find_pr_mentions(s).into_iter().map(|(r, n)| (&s[r], n)).collect()
        }
        assert_eq!(hits("Shipped PR #42 and pr #7, plus PR#12."), vec![("PR #42", 42), ("pr #7", 7), ("PR#12", 12)]);
        assert!(hits("EXPR #42, my_pr #1, PR #42a, PR #0, #42").is_empty());
    }

    #[test]
    fn inline_pr_chips_use_five_inks_and_ignore_unknown_or_code() {
        use loom_core::pr::{PrState, PullRequest};
        let mk_pr = |number: u64, state: PrState, review: Option<&str>, failing: &[&str]| PrRef {
            pr: PullRequest {
                number, url: format!("https://github.example.com/derektraini/loom/pull/{number}"), state,
                review: review.map(str::to_owned), head: None, checked: 100, mergeable: None, base_ref: None, head_ref: None,
                failing_checks: failing.iter().map(|s| (*s).to_owned()).collect(), pending_checks: Vec::new(),
                passed_checks: if state == PrState::Open && review == Some("Approved") { 3 } else { 0 }, unresolved_threads: 0, comments: Vec::new(),
            },
            slug: "demo".into(), tid: format!("t-{number:04}"), stale_head: false,
        };
        let prs: BTreeMap<u64, PrRef> = [
            (42, PrState::Open, Some("Approved"), &[][..]), (38, PrState::Merged, None, &[][..]),
            (47, PrState::Draft, None, &[][..]), (49, PrState::Open, None, &["ci/test"][..]), (19, PrState::Closed, None, &[][..]),
        ].into_iter().map(|(n, st, rev, fail)| (n, mk_pr(n, st, rev, fail))).collect();
        let links = Links::default().with_prs(prs);
        let k = theme::kit(true);
        for (n, want) in [(38, k.c.success.icon), (42, k.c.success.icon), (47, k.c.warning.icon), (49, k.c.danger.icon), (19, k.c.text_muted)] {
            assert_eq!(crate::view::review::pr_ink_for(&k, &links.prs[&n].pr, false), want);
        }
        const SRC: &str = "See PR #42, PR #38, PR #47, PR #49, PR #19, unknown PR #999, and code `PR #42`.";
        let mut rt = rune::Runtime::new(
            links,
            |links: &Links, _: &mut Cx<Links>| col().w(640.0).child(markdown(&theme::kit(true), SRC, "msg", Wrap::Words, Body::Settled, links, &crate::view::openui::ActionTarget::ReadOnly)),
            (700.0, 240.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let els = rt.elements();
        let pr_keys: Vec<String> = els.iter().filter_map(|e| e.key.clone()).filter(|k| k.starts_with("msg:pr:")).collect();
        assert_eq!(pr_keys.len(), 5, "expected 5 known PR chips: {pr_keys:?}");
        for n in [42, 38, 47, 49, 19] { assert!(pr_keys.iter().any(|k| k.starts_with(&format!("msg:pr:{n}:")))); }
        assert!(!pr_keys.iter().any(|k| k.starts_with("msg:pr:999:")));
        let merged = els.iter().find(|e| e.key.as_deref().is_some_and(|k| k.starts_with("msg:pr:38:"))).unwrap();
        assert_eq!(merged.role, "button");
        assert!(merged.label.as_deref().unwrap_or("").contains("PR #38"));
        let open_w = els.iter().find(|e| e.key.as_deref().is_some_and(|k| k.starts_with("msg:pr:42:"))).unwrap().rect[2];
        for n in [38, 47, 49, 19] {
            let w = els.iter().find(|e| e.key.as_deref().is_some_and(|k| k.starts_with(&format!("msg:pr:{n}:")))).unwrap().rect[2];
            assert!((open_w - w).abs() <= 0.5, "PR #{n} chip width {w} must equal Open PR #42 width {open_w} across Draft/Open/Merged/Closed");
        }
    }

    #[test]
    fn resolve_project_prs_drops_multi_repo_collisions_and_scopes_threads() {
        use loom_core::model::{ThreadMeta, Workspace};
        use loom_core::pr::{PrState, PullRequest};
        let mk = |id: &str, repo: &str, num: u64, url: &str| -> ThreadMeta {
            let mut t: ThreadMeta = serde_json::from_str(&format!(r#"{{"id":"{id}","title":"T","status":"working","cwd":"/wt/{id}"}}"#)).unwrap();
            t.workspace = Workspace::Worktree { repo: repo.into(), branch: "b".into(), base: "main".into(), base_oid: None };
            t.pr = Some(PullRequest {
                number: num, url: url.into(), state: PrState::Open, review: None, head: None, checked: 10,
                mergeable: None, base_ref: None, head_ref: None, failing_checks: vec![], pending_checks: vec![], passed_checks: 0, unresolved_threads: 0, comments: vec![],
            });
            t
        };
        let threads = vec![
            mk("t-0001", "repo-a", 42, "https://github.example.com/org/repo-a/pull/42"),
            mk("t-0002", "repo-b", 42, "https://github.example.com/org/repo-b/pull/42"),
            mk("t-0003", "repo-a", 7, "https://github.example.com/org/repo-a/pull/7"),
        ];
        // Multi-repo Coordinator (unscoped): even when only repo-a's PR #7 is cached, bare PR #7 stays plain text.
        let coord = resolve_project_prs(&threads, "demo", true, None, None);
        assert!(coord.is_empty(), "multi-repo Coordinator must leave bare PR #N plain text: {coord:?}");
        // Multi-repo project with only one thread cached (repo-a #7) still leaves bare PR #7 plain text in Coordinator.
        let single_cached = resolve_project_prs(&threads[2..], "demo", true, None, None);
        assert!(!single_cached.contains_key(&7), "multi-repo project with only repo-a #7 cached must not resolve bare PR #7");
        // Single-repo project resolves PR #7 in Coordinator.
        let single_repo = resolve_project_prs(&threads[2..], "demo", false, None, None);
        assert_eq!(single_repo.get(&7).map(|p| p.pr.url.as_str()), Some("https://github.example.com/org/repo-a/pull/7"));
        // Thread in repo-b: PR #42 resolves to repo-b's PR #42, and repo-a's PR #7 is NOT resolved.
        let th_b = resolve_project_prs(&threads, "demo", true, Some("t-0002"), Some("repo-b"));
        assert_eq!(th_b.get(&42).map(|p| p.pr.url.as_str()), Some("https://github.example.com/org/repo-b/pull/42"));
        assert!(!th_b.contains_key(&7), "thread in repo-b must never cross-repo resolve repo-a's PR #7");
        // Thread in repo-a resolves repo-a's PR #42 and PR #7 via preferred_repo; repo-less research thread does not.
        let th_a = resolve_project_prs(&threads, "demo", true, Some("t-0003"), Some("repo-a"));
        assert_eq!(th_a.get(&42).map(|p| p.pr.url.as_str()), Some("https://github.example.com/org/repo-a/pull/42"));
        assert!(resolve_project_prs(&threads, "demo", true, Some("t-0004"), None).is_empty());
    }

    #[test]
    fn authored_markdown_pr_link_survives_without_chip_replacement() {
        use loom_core::pr::{PrState, PullRequest};
        let prs: BTreeMap<u64, PrRef> = [(42, PrRef {
            pr: PullRequest {
                number: 42, url: "https://github.example.com/derektraini/loom/pull/42".into(), state: PrState::Open,
                review: None, head: None, checked: 100, mergeable: None, base_ref: None, head_ref: None,
                failing_checks: vec![], pending_checks: vec![], passed_checks: 0, unresolved_threads: 0, comments: vec![],
            },
            slug: "demo".into(), tid: "t-0042".into(), stale_head: false,
        })].into_iter().collect();
        let links = Links::default().with_prs(prs);
        const OTHER_URL: &str = "https://github.example.com/other/repo/pull/42";
        const SRC: &str = "See [PR #42](https://github.example.com/other/repo/pull/42) and bare PR #42.";
        let mut rt = rune::Runtime::new(
            links,
            |links: &Links, _: &mut Cx<Links>| col().w(640.0).child(markdown(&theme::kit(true), SRC, "msg", Wrap::Words, Body::Settled, links, &crate::view::openui::ActionTarget::ReadOnly)),
            (700.0, 200.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let els = rt.elements();
        let pr_keys: Vec<String> = els.iter().filter_map(|e| e.key.clone()).filter(|k| k.starts_with("msg:pr:42:")).collect();
        assert_eq!(pr_keys.len(), 1, "only bare PR #42 should become a chip; authored link must not: {pr_keys:?}");
        assert!(
            els.iter().any(|e| e.role == "link" && e.key.as_deref() == Some(OTHER_URL)),
            "authored markdown link [PR #42]({OTHER_URL}) must survive as a link: {:#?}",
            els.iter().map(|e| (&e.key, &e.role, &e.label, &e.help)).collect::<Vec<_>>(),
        );
    }
}
