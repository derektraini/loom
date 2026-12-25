//! The `@` thread picker on both composers, and how a thread mention is drawn.
//!
//! Typing `@` at the start of the draft or after a space lists the project's threads (title,
//! state), filtered as the word after `@` is typed: by the title first, then by id as the
//! fallback (`t-0025`, `0025`, `25`; a row found only by its id shows the id, faint). Up and
//! Down move, Enter or Tab puts the thread in place of the typed word as a chip that reads its
//! title, Esc closes. Focus stays in the composer: its key hook drives the list, as for the slash
//! list.
//!
//! A thread's id is its stable handle: links (`loom-thread:t-0025`), storage, routing and the
//! agents all use it. So a chip carries the id, and the message goes out as `@t-0025` ([`wire`]).
//! People know a thread by its title, so wherever the app draws a mention (a sent message, agent
//! prose, a queued message, a plan step) it shows the title instead ([`titled`]), and the id
//! only in the tooltip.

use crate::compose::{GAP, Target};
use crate::listbox::{self, ComboboxA11y, ListAction, TriggerBoundary, TriggerRule};
use crate::state::UiState;
use crate::{theme, trunc};
use loom_core::model::{DisplayState, ThreadMeta};
use rune::{Align, El, KeyEvent, Link, LinkPaint, Side, Span, TextEdit, Tx, col, row, text};
use rune_kit::Kit;
use std::collections::HashMap;
use std::ops::Range;

/// Rows shown at once; the list scrolls with the selection.
pub const ROWS: usize = 8;

/// The Markdown link scheme a mention becomes in agent prose (`[@t-0025](loom-thread:t-0025)`),
/// and the prefix of a thread chip's pill id in a draft.
pub const SCHEME: &str = "loom-thread:";

#[derive(Clone, Debug, Default)]
pub struct MentionState {
    /// The composer the list is open for, and the highlighted row (an index into the ranked
    /// matches).
    pub open: Option<(Target, usize)>,
    /// Esc closed the list for the `@` at this byte: it stays closed while the caret is in
    /// that word.
    pub dismissed: Option<(Target, usize)>,
    /// The first row drawn, kept as the highlight moves.
    pub top: usize,
}

impl MentionState {
    /// Close the list and forget an Esc: the draft was sent, replaced, or left behind.
    pub fn close(&mut self) {
        self.open = None;
        self.dismissed = None;
        self.top = 0;
    }
}

/// A character that can be part of the word after `@`.
fn word_char(c: char) -> bool {
    listbox::is_word_char(c)
}

/// The word being typed after an `@` that ends at byte `caret`: the `@`'s byte and the query
/// after it (possibly empty). `None` when the caret is not in such a word, or the `@` follows
/// something other than the start of the text or white space (`me@host`, `/@`).
pub fn query(text: &str, caret: usize) -> Option<(usize, &str)> {
    const RULE: TriggerRule = TriggerRule::new('@', TriggerBoundary::Word);
    let m = listbox::match_trigger(text, caret, &RULE)?;
    Some((m.start, m.query))
}

/// The pill id of a thread chip in a draft (`loom-thread:t-0025`).
pub fn chip_id(tid: &str) -> String {
    format!("{SCHEME}{tid}")
}

/// The thread a chip names, from its pill id.
fn chip_thread(id: &str) -> Option<&str> {
    id.strip_prefix(SCHEME)
}

/// A thread at rest (Queued, Stopped, Done, a park that resumes by itself): its mention is drawn
/// in Ink, not in its state's ink, so a screen at rest stays quiet.
pub fn resting(d: DisplayState) -> bool {
    matches!(d, DisplayState::Queued | DisplayState::Stopped | DisplayState::Done | DisplayState::ParkedOnLimit { manual: false })
}

/// A link to a thread says where it goes, as words: "Open · <title> · <state> · <id>". The id
/// ends it: it is the one place a mention shows its id.
pub fn link_help(title: &str, d: DisplayState, id: &str) -> String {
    format!("Open · {title} · {} · {id}", d.label())
}

/// The digits of an id like `t-0025`, without leading zeros (`25`), or `None`.
fn number(id: &str) -> Option<&str> {
    let digits = id.strip_prefix("t-")?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then(|| digits.trim_start_matches('0'))
}

/// How well the lowercase query `q` finds thread `t`, best tier highest: the title first, the id
/// as the fallback. `None` when it does not find it.
/// 6: the title starts with it; 5: a word of the title does; 4: (from two letters) the title
/// holds it; 3: the id starts with it (`t-00`, `0025` and `25` all find `t-0025`); 2: the id
/// holds it; 1: (from two letters) its letters run through the title in order (`apb` finds
/// `Add Apple Pay button`), with the fuzzy score. An empty query finds every thread at tier 0.
fn tier(q: &str, t: &ThreadMeta) -> Option<(i32, i64)> {
    if q.is_empty() {
        return Some((0, 0));
    }
    let title = t.title.to_lowercase();
    let id = t.id.to_lowercase();
    let digits = id.strip_prefix("t-").unwrap_or(&id);
    let long = q.chars().count() >= 2;
    Some(if title.starts_with(q) {
        (6, 0)
    } else if title.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(q)) {
        (5, 0)
    } else if long && title.contains(q) {
        (4, 0)
    } else if id.starts_with(q) || digits.starts_with(q) || number(&id).is_some_and(|n| !n.is_empty() && n.starts_with(q)) {
        (3, 0)
    } else if id.contains(q) {
        (2, 0)
    } else if long {
        if let Some(sc) = listbox::fuzzy(q, &t.title) {
            (1, sc)
        } else if q.chars().count() >= listbox::TYPO_MIN_LEN {
            (-1, listbox::fuzzy_typo(q, &t.title)?.1)
        } else {
            return None;
        }
    } else {
        return None;
    })
}

/// Whether the query found `t` by its id and not by its title: its row then shows the id.
pub fn found_by_id(q: &str, t: &ThreadMeta) -> bool {
    tier(&q.to_lowercase(), t).is_some_and(|(n, _)| n == 2 || n == 3)
}

/// Rank threads for a query: indexes into `threads`, best first (see [`tier`]). For an empty
/// query (`@` just typed), active threads rank ahead of Done threads (`Idle` and `Resolved`
/// alike), and all Done threads sort by most-recent activity (`updated` / `resolved_at`, then
/// `created`, then newest index) so just-finished threads appear first (F26).
pub fn rank(q: &str, threads: &[ThreadMeta]) -> Vec<usize> {
    let q = q.to_lowercase();
    let empty = q.is_empty();
    let mut hits: Vec<(i32, i64, bool, i64, i64, usize)> = threads
        .iter()
        .enumerate()
        .filter_map(|(i, t)| {
            tier(&q, t).map(|(n, sc)| {
                let done_last = empty && t.display_state() == DisplayState::Done;
                let activity = t.updated.max(t.state.resolved_at().unwrap_or(0));
                (n, sc, done_last, activity, t.created, i)
            })
        })
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)).then(b.3.cmp(&a.3)).then(b.4.cmp(&a.4)).then(b.5.cmp(&a.5)));
    hits.into_iter().map(|(_, _, _, _, _, i)| i).collect()
}

/// Every `@t-0025` in `text` that the start of the text, white space or an opening bracket comes
/// before and that no word character follows: its byte range (with the `@`) and the id.
pub fn mentions(text: &str) -> Vec<(Range<usize>, String)> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(p) = text[from..].find("@t-").map(|o| from + o) {
        from = p + 1;
        let lead = text[..p].chars().next_back();
        if !lead.is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | '"' | '\'' | '*' | '_')) {
            continue;
        }
        let digits = b[p + 3..].iter().take_while(|c| c.is_ascii_digit()).count();
        let end = p + 3 + digits;
        let trail = text[end..].chars().next();
        if digits == 0 || trail.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-') {
            continue;
        }
        out.push((p..end, text[p + 1..end].to_owned()));
        from = end;
    }
    out
}

/// A title as one line of words: line breaks and other control characters become spaces.
fn one_line(title: &str) -> String {
    title.trim().chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

/// `text` with each `@t-0025` that `title_of` knows replaced by that thread's title, and where
/// each title landed: its byte range in the new text, and the id. A mention `title_of` does not
/// know (another project's thread, one that is gone) stays as written.
pub fn titled(text: &str, title_of: impl Fn(&str) -> Option<String>) -> (String, Vec<(Range<usize>, String)>) {
    let found = mentions(text);
    if found.is_empty() {
        return (text.to_owned(), Vec::new());
    }
    let mut out = String::with_capacity(text.len() + 24 * found.len());
    let mut spots = Vec::with_capacity(found.len());
    let mut at = 0;
    for (r, id) in found {
        let Some(title) = title_of(&id).map(|t| one_line(&t)).filter(|t| !t.is_empty()) else { continue };
        out.push_str(&text[at..r.start]);
        let start = out.len();
        out.push_str(&title);
        spots.push((start..out.len(), id));
        at = r.end;
    }
    out.push_str(&text[at..]);
    (out, spots)
}

/// [`titled`]'s words alone, for text drawn plain (a queued message, a plan step, a thread's
/// reason, a notification): each mention of one of `threads` reads as its title.
pub fn with_titles(threads: &[ThreadMeta], text: &str) -> String {
    if !text.contains("@t-") {
        return text.to_owned();
    }
    titled(text, |id| threads.iter().find(|t| t.id == id).map(|t| t.title.clone())).0
}

/// A draft as it is sent: each thread chip becomes `@t-0025`, kept a whole word (a space goes
/// between it and a letter typed against the chip), and the rest is the text as typed.
pub fn wire(edit: &TextEdit) -> String {
    let t = &edit.text;
    let mut out = String::with_capacity(t.len());
    let mut at = 0;
    for (r, id) in edit.pills() {
        let Some(tid) = chip_thread(id) else { continue };
        out.push_str(&t[at..r.start]);
        if out.chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') {
            out.push(' ');
        }
        out.push('@');
        out.push_str(tid);
        if t[r.end..].chars().next().is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-') {
            out.push(' ');
        }
        at = r.end;
    }
    out.push_str(&t[at..]);
    out
}

/// A draft from text that may hold mentions (a stash put back, a scene): each `@t-0025` of a
/// thread `title_of` knows becomes its chip, and the caret goes to the end.
pub fn chips_from(text: &str, title_of: impl Fn(&str) -> Option<String>) -> TextEdit {
    let (shown, spots) = titled(text, title_of);
    let mut edit = TextEdit::new(shown);
    if !spots.is_empty() {
        edit.set_marks(spots.into_iter().map(|(r, id)| rune::MarkRange::new(r, rune::Mark::Pill(chip_id(&id)))).collect());
    }
    let end = edit.text.len();
    edit.set_caret(end);
    edit
}

/// [`chips_from`] for the open project's threads.
pub fn draft_from(s: &UiState, text: &str) -> TextEdit {
    chips_from(text, |id| s.thread(id).map(|t| t.title.clone()))
}

/// Whether byte `at` of `d` is inside one of its chips: an `@` in a thread's title is not the
/// start of a new mention.
fn in_chip(d: &TextEdit, at: usize) -> bool {
    d.pills().any(|(r, _)| r.start <= at && at < r.end)
}

/// The `@` the caret is typing a mention after, and the query: [`query`], outside chips.
fn typing(d: &TextEdit) -> Option<(usize, &str)> {
    query(&d.text, d.focus).filter(|&(at, _)| !in_chip(d, at))
}

/// A composer's text changed: open, keep, or close its list.
pub fn edited(s: &mut UiState, target: Target) {
    let at = typing(s.draft(target)).map(|(at, _)| at);
    let st = &mut s.mention;
    if st.open.is_some_and(|(t, _)| t != target) {
        st.open = None;
        st.top = 0;
    }
    let Some(at) = at else {
        if st.open.is_some_and(|(t, _)| t == target) {
            st.open = None;
            st.top = 0;
        }
        if st.dismissed.is_some_and(|(t, _)| t == target) {
            st.dismissed = None;
        }
        return;
    };
    if st.dismissed == Some((target, at)) {
        return;
    }
    st.dismissed = None;
    st.open = Some((target, 0));
    st.top = 0;
}

/// The open list: its composer, the `@`'s byte, the ranked matches and the highlighted row
/// (clamped). `None` when nothing is open, the composer is hidden or not live, the caret has
/// left the word, or nothing matches.
pub fn visible(s: &UiState) -> Option<(Target, usize, Vec<usize>, usize)> {
    let (target, sel) = s.mention.open?;
    if !super::slash::composer_live(s, target) {
        return None;
    }
    let (at, q) = typing(s.draft(target))?;
    if s.mention.dismissed == Some((target, at)) {
        return None;
    }
    let list = rank(q, &s.view()?.threads);
    (!list.is_empty()).then(|| {
        let sel = sel.min(list.len() - 1);
        (target, at, list, sel)
    })
}

/// The first row to draw so the highlighted row `sel` is in view, moving `top` as little as
/// possible.
fn follow(top: usize, sel: usize, n: usize) -> usize {
    listbox::follow_window(top, sel, n, ROWS)
}

/// Combobox accessibility state for `target`'s composer while the `@` thread list is open on it.
pub fn combobox(s: &UiState, target: Target) -> Option<ComboboxA11y> {
    let (t, _, list, sel) = visible(s)?;
    if t != target {
        return None;
    }
    let view = s.view()?;
    let tid = &view.threads[list[sel]].id;
    Some(ComboboxA11y { list_key: "mention-list", active_option: Some(format!("mention-item:{tid}")), expanded: true })
}

/// Promote a complete `@t-NNNN` immediately before the caret into its title pill chip when the
/// user presses a single plain Space (never on ⌘Z undo, backspace, or paste, so ⌘Z restores the
/// raw id cleanly) (F10).
fn promote_on_space(s: &mut UiState, target: Target, ev: &KeyEvent) -> bool {
    if ev.mods.cmd || ev.mods.ctrl || ev.mods.alt || !matches!(&ev.key, rune::Key::Text(t) if t == " ") {
        return false;
    }
    let (range, tid, title) = {
        let d = s.draft(target);
        let caret = d.focus;
        if d.anchor != caret || caret == 0 || caret > d.text.len() || !d.text.is_char_boundary(caret) {
            return false;
        }
        let found = mentions(&d.text[..caret]).into_iter().rev().find(|(r, _)| r.end == caret);
        let Some((r, id)) = found else { return false };
        if in_chip(d, r.start) {
            return false;
        }
        let Some(title) = s.thread(&id).map(|t| one_line(&t.title)).filter(|t| !t.is_empty()) else { return false };
        (r, id, title)
    };
    let d = s.draft_mut(target);
    d.replace_with_pill(range, chip_id(&tid), &title);
    d.insert(" ");
    s.mention.close();
    true
}

/// The composer's key hook: Space after a complete `@t-NNNN` promotes it to a title chip; Up,
/// Down, Home, End, Enter, Tab and Esc drive an open list. `true` consumes.
pub fn key(s: &mut UiState, target: Target, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if promote_on_space(s, target, ev) {
        tx.instant();
        return true;
    }
    let Some((t, at, list, sel)) = visible(s) else { return false };
    if t != target {
        return false;
    }
    let Some(action) = listbox::handle_key(ev, sel, list.len(), true) else { return false };
    tx.instant();
    match action {
        ListAction::Move(next) => {
            s.mention.top = follow(s.mention.top, next, list.len());
            s.mention.open = Some((t, next));
        }
        ListAction::Accept => {
            let Some(tid) = s.view().map(|v| v.threads[list[sel]].id.clone()) else { return false };
            pick(s, t, &tid, tx);
        }
        ListAction::Dismiss => {
            s.mention.dismissed = Some((t, at));
            s.mention.open = None;
            s.mention.top = 0;
        }
    }
    true
}

/// Put thread `tid` in place of the typed `@word` (the whole word, also the part after the
/// caret) as a chip that reads its title, the caret after it and a space after that, and close
/// the list. A space that already follows is not doubled.
pub fn pick(s: &mut UiState, target: Target, tid: &str, tx: &mut Tx) {
    let title = s.thread(tid).map(|t| one_line(&t.title)).filter(|t| !t.is_empty()).unwrap_or_else(|| tid.to_owned());
    let edit = s.draft_mut(target);
    if let Some((at, _)) = query(&edit.text, edit.focus) {
        let end = edit.focus + edit.text[edit.focus..].char_indices().find(|&(_, c)| !word_char(c)).map_or(edit.text.len() - edit.focus, |(i, _)| i);
        let spaced = edit.text[end..].starts_with(char::is_whitespace);
        edit.replace_with_pill(at..end, chip_id(tid), &title);
        if spaced {
            // Step over the space that was already there.
            let after = edit.focus + edit.text[edit.focus..].chars().next().map_or(0, char::len_utf8);
            edit.set_caret(after);
        } else {
            edit.insert(" ");
        }
    }
    s.mention.close();
    tx.focus(target.input(), false);
}

/// The look of a mention of a thread in state `d`: its state ink on a 13% tint of it, or Ink on
/// Lifted for a thread at rest ([`resting`]). (chip fill, words)
fn inks(k: &Kit, d: DisplayState) -> (rune::Color, rune::Color) {
    if resting(d) {
        (k.c.layer_03, k.c.text_base)
    } else {
        let ink = theme::state_color(k, d);
        (ink.alpha(0.13), ink)
    }
}

/// How a composer draws its thread chips: the thread icon and the title in the thread's state
/// ink on a tint of it (Ink on Lifted at rest), with chip corners, so a chip in the draft reads
/// as the same thread its link does once sent.
pub fn chip_style(s: &UiState, k: &Kit) -> impl Fn(&str) -> rune::PillStyle + 'static {
    let looks: HashMap<String, (rune::Color, rune::Color)> = s.view().map(|v| v.threads.iter().map(|t| (chip_id(&t.id), inks(k, t.display_state()))).collect()).unwrap_or_default();
    let rest = (k.c.layer_03, k.c.text_base);
    move |id: &str| {
        let (bg, fg) = looks.get(id).copied().unwrap_or(rest);
        rune::PillStyle::new().bg(bg).fg(fg).icon(&theme::THREAD).radius(6.0)
    }
}

/// What copying a chip puts on the clipboard: the mention as it is sent (`@t-0025`), so pasting
/// it back still names the thread.
pub fn chip_copy(id: &str) -> Option<String> {
    chip_thread(id).map(|tid| format!("@{tid}"))
}

/// The spans of a draft: a chip's title in Medium (its colours come from [`chip_style`]), and a
/// typed `@t-0025` that names a thread of the open project in that thread's ink, matching the
/// prose link as soon as it names a real thread.
pub fn draft_spans(s: &UiState, k: &Kit, edit: &TextEdit) -> Vec<Span> {
    let chips: Vec<Range<usize>> = edit.pills().filter(|(_, id)| chip_thread(id).is_some()).map(|(r, _)| r).collect();
    let typed = mentions(&edit.text).into_iter().filter(|(r, _)| !chips.iter().any(|c| c.start < r.end && r.start < c.end)).filter_map(|(r, id)| {
        let st = s.thread(&id)?.display_state();
        Some(Span::new(r.start, r.end).color(inks(k, st).1).weight(500.0))
    });
    typed.chain(chips.iter().map(|r| Span::new(r.start, r.end).weight(500.0))).collect()
}

/// 8 pt filled circle vector icon for live thread status dots in user bubbles.
static STATE_DOT: rune::Icon = rune::Icon {
    name: "loom-state-dot",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="8" fill="currentColor"/>"#,
};

/// A clickable segment inside a rendered user message bubble, in `shown` byte coordinates.
#[derive(Clone, Debug, PartialEq, Eq)]
enum BubbleLink {
    Mention(Range<usize>, String),
    Url(Range<usize>),
}

impl BubbleLink {
    fn start(&self) -> usize {
        match self {
            Self::Mention(r, _) | Self::Url(r) => r.start,
        }
    }
}

/// Resolve thread mentions (outside bare URLs) into thread titles, then detect bare `http://`
/// and `https://` URLs outside those mention title ranges, returning the displayed text and all
/// clickable segments in reading order.
fn bubble_links(body: &str, title_of: impl Fn(&str) -> Option<String>) -> (String, Vec<BubbleLink>) {
    let raw_urls = crate::prose::bare_urls(body);
    let found: Vec<(Range<usize>, String)> = mentions(body)
        .into_iter()
        .filter(|(m, _)| !raw_urls.iter().any(|u| u.start < m.end && m.start < u.end))
        .collect();
    let (shown, mention_spots) = if found.is_empty() {
        (body.to_owned(), Vec::new())
    } else {
        let mut out = String::with_capacity(body.len() + 24 * found.len());
        let mut spots = Vec::with_capacity(found.len());
        let mut at = 0;
        for (r, id) in found {
            let Some(title) = title_of(&id).map(|t| one_line(&t)).filter(|t| !t.is_empty()) else { continue };
            out.push_str(&body[at..r.start]);
            let start = out.len();
            out.push_str(&title);
            spots.push((start..out.len(), id));
            at = r.end;
        }
        out.push_str(&body[at..]);
        (out, spots)
    };
    let urls: Vec<Range<usize>> = if raw_urls.is_empty() {
        Vec::new()
    } else {
        crate::prose::bare_urls(&shown)
            .into_iter()
            .filter(|u| !mention_spots.iter().any(|(m, _)| m.start < u.end && u.start < m.end))
            .collect()
    };
    let mut segments = Vec::with_capacity(mention_spots.len() + urls.len());
    segments.extend(mention_spots.into_iter().map(|(r, id)| BubbleLink::Mention(r, id)));
    segments.extend(urls.into_iter().map(BubbleLink::Url));
    segments.sort_by_key(BubbleLink::start);
    (shown, segments)
}

/// A sent message's `body` as the text element `make` builds from the words to show, with:
/// - each `@t-0025` that names a thread of the open project shown as that thread's title: Ink
///   Medium on a hairline underline with an 8 pt state dot ahead of it, pressable to open the
///   thread, and `"Open · <title> · <state> · <id>"` as its tooltip; an unknown id stays plain;
/// - each bare `http://` or `https://` URL styled and pressable like Markdown web links
///   (Loom Indigo with a soft resting underline and a solid hover underline) to open in the
///   default browser.
pub fn linked(s: &UiState, k: &Kit, body: &str, make: impl FnOnce(String) -> El) -> El {
    let (shown, segments) = bubble_links(body, |id| s.thread(id).map(|t| t.title.clone()));
    if segments.is_empty() {
        return make(shown);
    }
    let link_color = k.role_color(rune_kit::TextRole::Link);
    let link_underline = k.alpha(link_color, 0.4);
    let mut spans = Vec::with_capacity(segments.len());
    let mut el = make(shown.clone());
    for seg in &segments {
        match seg {
            BubbleLink::Mention(r, _) => {
                // Ink Medium on a hairline underline: the title's extent reads inside the sentence.
                let mut sp = Span::new(r.start, r.end).color(k.c.text_base).weight(500.0);
                sp.underline = Some(k.c.border_strong);
                spans.push(sp);
            }
            BubbleLink::Url(r) => {
                let mut sp = Span::new(r.start, r.end).color(link_color);
                sp.underline = Some(link_underline);
                spans.push(sp);
            }
        }
    }
    el = el.spans(spans);
    for seg in segments {
        match seg {
            BubbleLink::Mention(r, id) => {
                let Some(t) = s.thread(&id) else { continue };
                let st = t.display_state();
                let help = link_help(&t.title, st, &id);
                el = el
                    .inline_icon(r.start, rune::InlineIcon::glyph(&STATE_DOT).color(theme::state_color(k, st)).size(8.0).gap(4.0))
                    .link(Link::new(r, format!("{SCHEME}{id}")).label(help.clone()).help(help).hover(LinkPaint::new().underline(k.c.text_muted)));
            }
            BubbleLink::Url(r) => {
                let url = shown[r.clone()].to_owned();
                el = el.link(Link::new(r, url).hover(LinkPaint::new().underline(link_color)));
            }
        }
    }
    el.on_link(|s: &mut UiState, link: &str, tx: &mut Tx| {
        if let Some(tid) = link.strip_prefix(SCHEME) {
            open(s, tid, tx);
        } else if tx.open_url(link).is_err() {
            s.toast("Could not open the link.");
        }
    })
}

/// Open the mentioned thread, or say it is not in this project.
pub fn open(s: &mut UiState, tid: &str, tx: &mut Tx) {
    if s.thread(tid).is_some() {
        tx.instant();
        s.screen = crate::state::Screen::Main;
        s.open_thread(tid);
    } else {
        s.toast(format!("No thread {tid} in this project."));
    }
}

fn mention_item_row(
    k: &Kit,
    t: &loom_core::model::ThreadMeta,
    target: Target,
    q: &str,
    selected: bool,
) -> El {
    let (state, ink) = theme::state_pill(k, t);
    let tid = t.id.clone();
    let by_id = found_by_id(q, t);
    let item = row()
        .key(format!("mention-item:{}", t.id))
        .w_full()
        .px(10.0)
        .py(6.0)
        .gap(8.0)
        .center_y()
        .radius(k.radius.md)
        .fill(if selected { k.c.layer_02 } else { rune::Color::TRANSPARENT })
        .hover(k.c.hover)
        .role("option")
        .label(t.title.clone())
        .description(if by_id { format!("{state}, {}", t.id) } else { state.to_owned() })
        .checked(selected)
        .on_press(move |s: &mut UiState, tx: &mut Tx| pick(s, target, &tid, tx))
        .child(
            trunc::thread_title(
                text(t.title.clone())
                    .key(format!("mention-title:{}", t.id))
                    .font(k.ty.small_medium)
                    .color(k.c.text_base),
                trunc::Mode::End(1),
                &t.title,
                &t.id,
            )
            .grow(1.0)
            .shrink()
            .min_w(0.0),
        )
        .children(by_id.then(|| {
            theme::tech(k, t.id.clone())
                .key(format!("mention-id:{}", t.id))
                .nowrap()
        }))
        .child(theme::pill(k, state, ink).key(format!("mention-state:{}", t.id)));
    col().w_full().px(4.0).child(item)
}

/// The list over its composer, when open. A row is the thread's title (end-cut; the tooltip
/// holds the whole title and the id), the id in Tech only when the query found the thread by
/// it, and the state pill.
pub fn popup(s: &UiState, k: &Kit, layer: &mut Vec<El>) {
    let Some((target, _, list, sel)) = visible(s) else { return };
    let Some(view) = s.view() else { return };
    let q = typing(s.draft(target)).map_or("", |(_, q)| q);
    let start = follow(s.mention.top, sel, list.len());
    let mut body = col().key("mention-list").w_full().py(4.0).role("listbox").label("Threads");
    for (i, &idx) in list.iter().enumerate().skip(start).take(ROWS) {
        let t = &view.threads[idx];
        let selected = i == sel;
        body = body.child(mention_item_row(k, t, target, q, selected));
    }
    let hint = "↑↓ move · ↩ pick · Esc close";
    let foot = row()
        .w_full()
        .px(12.0)
        .py(6.0)
        .gap(8.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
        .child(trunc::end(theme::faint(k, hint), hint).grow(1.0).shrink())
        .child(
            theme::faint(k, loom_core::words::plural(list.len(), "thread"))
                .nowrap()
                .key("mention-count"),
        );
    let width = match target {
        Target::Coordinator => s.composer_w,
        Target::Thread => s.thread_composer_w,
    };
    let panel = col()
        .key("mention")
        .w(if width > 1.0 { width } else { 460.0 })
        .radius(k.radius.lg)
        .fill(k.c.layer_01)
        .border(1.0, k.alpha(k.c.std_border, 0.5))
        .clip_rounded(k.radius.lg)
        .role("dialog")
        .label("Threads")
        .anchored_fit(target.anchor(), Side::Top, Align::Start, GAP)
        .origin(0.0, 1.0)
        .child(super::popover_hit_shield())
        .child(body)
        .child(foot);
    layer.push(theme::motion::appear(k.elevate(panel, &k.elevation.md), theme::motion::POPOVER));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(id: &str, title: &str, updated: i64) -> ThreadMeta {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": title, "state": "idle", "provider": "pi", "native_session_id": "",
            "model": "", "effort": "", "kind": "code", "cwd": "/tmp", "origin": "user", "created": 0, "updated": updated,
        }))
        .unwrap()
    }

    fn known(id: &str) -> Option<String> {
        match id {
            "t-0001" => Some("Fix flaky checkout test".into()),
            "t-0002" => Some("Add [Apple] Pay\nbutton".into()),
            _ => None,
        }
    }

    #[test]
    fn the_query_is_the_word_after_an_at_that_starts_a_word() {
        assert_eq!(query("@", 1), Some((0, "")));
        assert_eq!(query("@t-00", 5), Some((0, "t-00")));
        assert_eq!(query("see @rese", 9), Some((4, "rese")));
        assert_eq!(query("line one\n@x", 11), Some((9, "x")));
        // The caret decides: in the middle of the word, the query is what comes before it.
        assert_eq!(query("ask @t-0025 now", 7), Some((4, "t-")));
        assert_eq!(query("ask @t-0025 now", 13), None, "the caret has left the word");
        assert_eq!(query("me@host", 7), None, "an @ inside a word is not a mention");
        assert_eq!(query("/@", 2), None);
        assert_eq!(query("@a b", 4), None);
        assert_eq!(query("", 0), None);
        assert_eq!(query("é@", 3), None);
        assert_eq!(query("é @", 4), Some((3, "")));
    }

    #[test]
    fn threads_rank_by_title_then_by_id() {
        let all = vec![meta("t-0001", "Map the loom repo", 10), meta("t-0025", "UX research: Rethink the Todos feature", 30), meta("t-0026", "Global settings research", 40)];
        let ids = |q: &str| rank(q, &all).into_iter().map(|i| all[i].id.as_str()).collect::<Vec<_>>();
        assert_eq!(ids(""), ["t-0026", "t-0025", "t-0001"], "newest first");
        assert_eq!(ids("research"), ["t-0026", "t-0025"], "a title word");
        assert_eq!(ids("todo"), ["t-0025"]);
        assert_eq!(ids("thin"), ["t-0025"], "inside a title word, from two letters");
        assert_eq!(ids("t-0025"), ["t-0025"], "the id is the fallback");
        assert_eq!(ids("25"), ["t-0025"], "the number without its zeros");
        assert_eq!(ids("002"), ["t-0026", "t-0025"]);
        assert_eq!(ids("T-00"), ["t-0026", "t-0025", "t-0001"], "case does not matter");
        assert!(ids("zzz").is_empty());
        // The title comes first: `12` finds the title "12 launch locales" before the id t-0012,
        // and the start of a title beats a later word.
        let mixed = vec![meta("t-0012", "Map the repo", 50), meta("t-0040", "Translate the 12 launch locales", 10), meta("t-0041", "Add tests", 5), meta("t-0042", "Map, then add the cache", 60)];
        let ids = |q: &str| rank(q, &mixed).into_iter().map(|i| mixed[i].id.as_str()).collect::<Vec<_>>();
        assert_eq!(ids("12"), ["t-0040", "t-0012"]);
        assert_eq!(ids("add"), ["t-0041", "t-0042"]);
        assert!(found_by_id("12", &mixed[0]) && !found_by_id("12", &mixed[1]), "only an id match shows the id");
        assert!(!found_by_id("", &mixed[0]) && !found_by_id("map", &mixed[0]));
        // Second-pass typo fallback ranks below exact/subsequence and never triggers found_by_id.
        let typo_set = vec![
            meta("t-0050", "Global settings research", 10),
            meta("t-0051", "Setitngs exact word match", 10),
        ];
        assert!(listbox::fuzzy("setitngs", &typo_set[0].title).is_none(), "must exercise typo pass, not subsequence");
        let ranked = rank("setitngs", &typo_set);
        assert_eq!(ranked, [1, 0], "exact match ranks above typo fallback");
        assert_eq!(rank("setitngs", &typo_set[..1]), [0], "typo fallback finds Settings");
        assert_eq!(tier("setitngs", &typo_set[0]).map(|(n, _)| n), Some(-1));
        assert!(!found_by_id("setitngs", &typo_set[0]), "typo fallback must not trigger found_by_id");

        // Empty query puts active threads ahead of Done threads, and sorts ALL Done threads
        // (both Idle research and Resolved landed code threads) together by most-recent activity (F26).
        let mut old_idle = meta("t-0351", "Old research thread", 1_000);
        old_idle.state = loom_core::model::ThreadState::Idle { why: String::new() };
        let mut just_merged = meta("t-0376", "Just merged code thread", 9_000);
        just_merged.state = loom_core::model::ThreadState::Resolved { at: Some(9_500), why: "Merged PR #406".into() };
        let mut working = meta("t-0378", "Active audit thread", 2_000);
        working.state = loom_core::model::ThreadState::Working;
        let done_mix = vec![old_idle, just_merged, working];
        let order: Vec<&str> = rank("", &done_mix).into_iter().map(|i| done_mix[i].id.as_str()).collect();
        assert_eq!(order, ["t-0378", "t-0376", "t-0351"]);
    }

    #[test]
    fn mentions_are_whole_ids_after_an_at() {
        let found = |s: &str| mentions(s).into_iter().map(|(r, id)| (s[r].to_owned(), id)).collect::<Vec<_>>();
        assert_eq!(found("ask @t-0025, then (@t-7)."), [("@t-0025".into(), "t-0025".into()), ("@t-7".into(), "t-7".into())]);
        assert!(found("me@t-0025 @t-0025x @t- @t-12-b").is_empty());
        assert_eq!(found("@t-0001"), [("@t-0001".into(), "t-0001".into())]);
    }

    #[test]
    fn known_mentions_read_as_titles_and_unknown_ones_stay_as_written() {
        let (shown, spots) = titled("Is @t-0001 blocked on @t-0002? And @t-0099?", known);
        assert_eq!(shown, "Is Fix flaky checkout test blocked on Add [Apple] Pay button? And @t-0099?");
        let at: Vec<(&str, &str)> = spots.iter().map(|(r, id)| (&shown[r.clone()], id.as_str())).collect();
        assert_eq!(at, [("Fix flaky checkout test", "t-0001"), ("Add [Apple] Pay button", "t-0002")], "each title's range in the new text, with its id");
        assert_eq!(titled("no mention here", known).0, "no mention here");
        let threads = vec![meta("t-0001", "Fix flaky checkout test", 1)];
        assert_eq!(with_titles(&threads, "Pin the clock — @t-0001 and @t-0002"), "Pin the clock — Fix flaky checkout test and @t-0002");
    }

    #[test]
    fn a_chip_shows_the_title_and_goes_out_as_the_mention() {
        let mut d = chips_from("Compare @t-0001 with @t-0099 and @t-0002", known);
        assert_eq!(d.text, "Compare Fix flaky checkout test with @t-0099 and Add [Apple] Pay button");
        let chips: Vec<(String, String)> = d.pills().map(|(r, id)| (d.text[r].to_owned(), id.to_owned())).collect();
        assert_eq!(chips, [("Fix flaky checkout test".into(), "loom-thread:t-0001".into()), ("Add [Apple] Pay button".into(), "loom-thread:t-0002".into())]);
        assert_eq!(d.focus, d.text.len(), "the caret goes to the end");
        assert_eq!(wire(&d), "Compare @t-0001 with @t-0099 and @t-0002", "the agents get the ids back");
        // Text typed against a chip stays apart from the mention it sends.
        d.insert("s");
        assert_eq!(wire(&d), "Compare @t-0001 with @t-0099 and @t-0002 s");
        let mut e = TextEdit::new("see");
        e.insert_pill(chip_id("t-0001"), "Fix flaky checkout test");
        e.insert(" now");
        assert_eq!(wire(&e), "see @t-0001 now");
        assert_eq!(e.pills().count(), 1, "typing after a chip does not grow it");
        // A draft with no chips goes out as typed.
        assert_eq!(wire(&TextEdit::new("plain @t-0001 typed")), "plain @t-0001 typed");
        assert_eq!(chip_copy("loom-thread:t-0001").as_deref(), Some("@t-0001"));
        assert_eq!(chip_copy("other"), None);
    }

    #[test]
    fn an_at_inside_a_chip_opens_no_list() {
        let d = chips_from("@t-0003", |_| Some("Ping @ops".into()));
        assert_eq!(d.text, "Ping @ops");
        assert_eq!(query(&d.text, d.focus), Some((5, "ops")), "the bare text looks like a mention");
        assert_eq!(typing(&d), None, "but it is inside the chip");
        let mut d = d;
        d.insert(" @fi");
        assert_eq!(typing(&d), Some((10, "fi")), "a new `@` after the chip opens it");
    }

    #[test]
    fn link_tooltips_end_with_the_id() {
        assert_eq!(link_help("Fix flaky test", DisplayState::ReadyForReview, "t-0001"), "Open · Fix flaky test · Ready for review · t-0001");
        assert!(resting(DisplayState::Done) && resting(DisplayState::ParkedOnLimit { manual: false }) && !resting(DisplayState::ParkedOnLimit { manual: true }) && !resting(DisplayState::Working));
    }

    #[test]
    fn bubble_links_combines_mentions_and_bare_urls_in_reading_order() {
        let (shown, segs) = bubble_links("Check https://example.com/1, @t-0001, and (https://example.com/2).", known);
        assert_eq!(shown, "Check https://example.com/1, Fix flaky checkout test, and (https://example.com/2).");
        let got: Vec<(&str, &str)> = segs
            .iter()
            .map(|seg| match seg {
                BubbleLink::Url(r) => ("url", &shown[r.clone()]),
                BubbleLink::Mention(r, id) => (id.as_str(), &shown[r.clone()]),
            })
            .collect();
        assert_eq!(got, [("url", "https://example.com/1"), ("t-0001", "Fix flaky checkout test"), ("url", "https://example.com/2")]);

        // A `@t-NNNN` inside a bare URL is not rewritten into a thread title.
        let (shown, segs) = bubble_links("See https://example.com/(@t-0001) now", known);
        assert_eq!(shown, "See https://example.com/(@t-0001) now");
        assert_eq!(segs, [BubbleLink::Url(4..33)]);

        // A thread title that contains a URL stays one thread link, not an overlapping web link.
        let (shown, segs) = bubble_links("Look at @t-0001 and https://example.com/pr", |id| (id == "t-0001").then(|| "Fix https://inner.example/bug".into()));
        assert_eq!(shown, "Look at Fix https://inner.example/bug and https://example.com/pr");
        assert_eq!(segs, [BubbleLink::Mention(8..37, "t-0001".into()), BubbleLink::Url(42..64)]);

        // Link ink meets WCAG AA (>= 4.5:1) on the user bubble surface in both dark and light themes.
        for dark in [true, false] {
            let k = theme::kit(dark);
            let link = k.role_color(rune_kit::TextRole::Link);
            let ratio = theme::contrast(link, k.c.layer_02);
            assert!(ratio >= 4.5, "dark={dark}: link contrast on bubble {ratio:.2} < 4.5");
        }
    }

    #[test]
    fn f19_done_threads_sort_by_most_recent_activity() {
        let done = |id: &str, title: &str, created: i64, updated: i64, resolved_at: Option<i64>| -> ThreadMeta {
            let mut t = meta(id, title, updated);
            t.created = created;
            t.state = loom_core::model::ThreadState::Resolved { at: resolved_at, why: "Merged".into() };
            t
        };
        let mut active = meta("t-0010", "Active thread", 100);
        active.state = loom_core::model::ThreadState::Working;
        let threads = vec![
            done("t-0001", "Oldest done", 10, 1000, None),
            done("t-0002", "Same updated newer created", 900, 1000, None),
            done("t-0003", "Resolved most recently via resolved_at", 200, 2000, Some(5000)),
            done("t-0004", "Updated recently", 300, 4000, Some(3000)),
            active,
        ];
        let ids: Vec<&str> = rank("", &threads).into_iter().map(|i| threads[i].id.as_str()).collect();
        assert_eq!(ids, ["t-0010", "t-0003", "t-0004", "t-0002", "t-0001"]);
    }
}
