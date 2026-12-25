//! Shared listbox navigation, inline trigger matching, and combobox accessibility wiring.
//!
//! Used by all four filtered popup lists in Loom (`slash`, `mention`, `palette`, `prompts`) so
//! highlight movement (including `Home` and `End`), scroll windowing, trigger boundary checks,
//! and WAI-ARIA combobox attributes stay in one place.

use rune::{AutoComplete, El, HasPopup, Icon, Key, KeyEvent, RichStyle, Span, TextEdit, col, el, icon, row, text_input};
use rune_kit::{FieldMetrics, Kit, TextAreaMetrics};

/// What a key press asks an open listbox to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListAction {
    /// Move the highlight to this zero-based index.
    Move(usize),
    /// Choose the currently highlighted item.
    Accept,
    /// Close the popup without choosing.
    Dismiss,
}

/// Case-insensitive subsequence fuzzy scorer: higher is better, `None` when `query` is not a
/// subsequence of `text`. Consecutive character runs (+15), word-start matches (+10 after `/`,
/// `_`, `-`, `.`, or space), and shorter targets rank higher.
pub fn fuzzy(query: &str, text: &str) -> Option<i64> {
    if query.is_empty() {
        return Some(0);
    }
    let t: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
    let mut score = 0i64;
    let mut ti = 0usize;
    let mut last: Option<usize> = None;
    for q in query.chars().flat_map(char::to_lowercase) {
        let found = (ti..t.len()).find(|&i| t[i] == q)?;
        score += 10;
        if last == Some(found.wrapping_sub(1)) {
            score += 15;
        }
        if found == 0 || matches!(t[found - 1], '/' | '_' | '-' | '.' | ' ') {
            score += 10;
        }
        last = Some(found);
        ti = found + 1;
    }
    Some(score - (t.len() as i64) / 4)
}

pub use loom_core::search::{TYPO_COST, TYPO_MIN_LEN, TYPO2_MIN_LEN, fuzzy_typo};

/// Move a highlight index in a list of `len` items for `Down`, `Up`, `Home`, or `End`.
/// `Down` and `Up` wrap around; `Home` jumps to `0`; `End` jumps to `len - 1`.
pub fn step_index(sel: usize, len: usize, key: &Key) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let cur = sel.min(len - 1);
    #[expect(clippy::wildcard_enum_match_arm, reason = "external rune::Key has many non-list variants")]
    match key {
        Key::Down => Some((cur + 1) % len),
        Key::Up => Some((cur + len - 1) % len),
        Key::Home => Some(0),
        Key::End => Some(len - 1),
        _ => None,
    }
}

/// Interpret a plain key press (no modifiers) against an open listbox.
pub fn handle_key(ev: &KeyEvent, sel: usize, len: usize, accept_tab: bool) -> Option<ListAction> {
    let plain = !(ev.mods.cmd || ev.mods.alt || ev.mods.shift || ev.mods.ctrl);
    if !plain {
        return None;
    }
    if let Some(next) = step_index(sel, len, &ev.key) {
        return Some(ListAction::Move(next));
    }
    #[expect(clippy::wildcard_enum_match_arm, reason = "external rune::Key has many non-list variants")]
    match ev.key {
        Key::Enter if len > 0 => Some(ListAction::Accept),
        Key::Tab if accept_tab && len > 0 => Some(ListAction::Accept),
        Key::Escape => Some(ListAction::Dismiss),
        _ => None,
    }
}

/// The first visible row index so `sel` stays inside a window of `visible` rows, moving `top` as
/// little as possible.
pub fn follow_window(top: usize, sel: usize, len: usize, visible: usize) -> usize {
    if visible == 0 {
        return 0;
    }
    let top = top.min(len.saturating_sub(visible));
    if sel < top {
        sel
    } else if sel >= top + visible {
        sel + 1 - visible
    } else {
        top
    }
}

/// Where an inline trigger character may open a match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerBoundary {
    /// Offset 0, after whitespace, or after an opening bracket or quote (as `@mention` does).
    Word,
}

/// How an inline trigger (`/` or `@`) matches before the caret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TriggerRule {
    pub trigger: char,
    pub boundary: TriggerBoundary,
    pub max_len: usize,
}

impl TriggerRule {
    pub const fn new(trigger: char, boundary: TriggerBoundary) -> Self {
        Self { trigger, boundary, max_len: 50 }
    }
}

/// A matched trigger and its query up to the caret (byte offsets into the source text).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TriggerMatch<'a> {
    /// Byte offset where the trigger character starts.
    pub start: usize,
    /// Byte offset of the caret (end of the query).
    pub end: usize,
    /// The text between the trigger character and the caret.
    pub query: &'a str,
}

/// A character allowed inside a trigger query (letters, digits, `-`, `_`, `.`).
pub fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_' | '.')
}

/// Match a trigger character, including its common full-width IME equivalent (`＠`, `／`, `＃`).
fn matches_trigger(c: char, trigger: char) -> bool {
    if c == trigger {
        return true;
    }
    match trigger {
        '@' => c == '＠',
        '/' => c == '／',
        '#' => c == '＃',
        _ => false,
    }
}

/// Find a trigger and query ending at byte `caret`, respecting `rule.boundary` and `rule.max_len`.
pub fn match_trigger<'a>(text: &'a str, caret: usize, rule: &TriggerRule) -> Option<TriggerMatch<'a>> {
    let mut end = caret.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let before = &text[..end];
    let word_start = before.char_indices().rev().take_while(|&(_, c)| is_word_char(c)).last().map_or(end, |(i, _)| i);
    let (start, trig) = before[..word_start].char_indices().next_back()?;
    if !matches_trigger(trig, rule.trigger) {
        return None;
    }
    let lead = before[..start].chars().next_back();
    let boundary_ok = match rule.boundary {
        TriggerBoundary::Word => lead.is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | '{' | '"' | '\'')),
    };
    if !boundary_ok {
        return None;
    }
    let query = &before[word_start..];
    if query.chars().count() > rule.max_len {
        return None;
    }
    Some(TriggerMatch { start, end, query })
}

// ---- combobox AccessKit wiring ----------------------------------------------------------------

/// WAI-ARIA combobox state attached directly to the editable `text_input` element while a popup
/// listbox is controlled by it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComboboxA11y {
    /// Element key of the controlled `listbox` (`"slash-list"`, `"mention-list"`, `"palette-list"`, `"picker-list"`).
    pub list_key: &'static str,
    /// Element key of the currently highlighted `option`, when one exists.
    pub active_option: Option<String>,
    /// Whether the popup listbox is currently expanded.
    pub expanded: bool,
}

/// Attach combobox accessibility properties directly to a `rune::text_input` element.
pub fn apply_combobox(mut field: El, a11y: Option<&ComboboxA11y>) -> El {
    let Some(cb) = a11y else { return field };
    field = field.role("combobox").has_popup(HasPopup::Listbox).expanded(cb.expanded).auto_complete(AutoComplete::List).controls(cb.list_key);
    if cb.expanded
        && let Some(opt) = &cb.active_option
    {
        field = field.active_descendant(opt.clone());
    }
    field
}

fn kit_rich_style(k: &Kit) -> RichStyle {
    RichStyle { link: k.c.text_accent, code_fg: None, code_bg: k.c.layer_03, code_block_bg: k.c.layer_02, quote_bar: k.c.border_strong, marker: Some(k.c.text_muted) }
}

/// A plain single-line combobox search field mirroring `rune-kit`'s `TextInput::plain()` at
/// pinned rev `75cb4df` (`crates/rune-kit/src/controls/text_input/mod.rs`), built directly so
/// WAI-ARIA combobox attributes land on the inner editable `input` element. Replace with a
/// `rune-kit` builder hook once `TextInput` exposes combobox wiring upstream.
pub fn plain_combobox_input(
    k: &Kit,
    edit: &TextEdit,
    label: impl Into<String>,
    placeholder: impl Into<String>,
    leading: Option<&'static Icon>,
    a11y: &ComboboxA11y,
    configure: impl FnOnce(El) -> El,
) -> El {
    let c = &k.c;
    let style = k.ty.ui_compact;
    let m = k.metrics.field.unwrap_or_else(|| FieldMetrics::kit(k));
    let height = m.height.max(style.line_px() + 12.0);
    let label = label.into();
    let placeholder = placeholder.into();
    let name = if !label.is_empty() { label } else { placeholder.clone() };
    let field = text_input(edit, style)
        .key("input")
        .color(c.text_base)
        .rich_style(kit_rich_style(k))
        .placeholder(placeholder, c.text_faint)
        .caret(c.text_base, k.selection())
        .single_line()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .label(name);
    let field = configure(apply_combobox(field, Some(a11y)));

    let mut value = row().key("value").grow(1.0).shrink().min_w(0.0).gap(6.0).center_y().clip_rounded(0.0);
    if let Some(i) = leading {
        value = value.child(el().key("leading").pl(m.padding_x).center().child(icon(i, 14.0).color(c.icon_muted)).a11y_hidden());
    } else {
        value = value.child(el().w((m.padding_x - 6.0).max(0.0)));
    }
    value = value.child(field);

    let e = row().h(height).pr(m.padding_x).gap(8.0).w_full().child(value);
    match k.forced {
        Some(highlight) if edit.focused => e.outline(2.0, 2.0, highlight),
        _ => e,
    }
}

/// A plain auto-growing multiline composer field mirroring `rune-kit`'s `TextArea::plain()` at
/// pinned rev `75cb4df` (`crates/rune-kit/src/controls/text_input/area.rs`), attaching WAI-ARIA
/// combobox attributes directly to the inner editable `input` whenever a trigger popup (`slash` or
/// `mention`) is open on it. Replace with a `rune-kit` builder hook once `TextArea` exposes
/// combobox wiring upstream.
#[expect(clippy::too_many_arguments, reason = "each argument is an independent input; a parameter type comes with the type cuts")]
pub fn plain_composer_area(
    k: &Kit,
    edit: &TextEdit,
    label: impl Into<String>,
    placeholder: impl Into<String>,
    disabled: bool,
    min_rows: usize,
    max_rows: usize,
    spans: Vec<Span>,
    a11y: Option<&ComboboxA11y>,
    configure: impl FnOnce(El) -> El,
) -> El {
    let c = &k.c;
    let TextAreaMetrics { style, padding } = k.metrics.text_area.unwrap_or_else(|| TextAreaMetrics::kit(k));
    let label = label.into();
    let placeholder = placeholder.into();
    let name = if !label.is_empty() { label } else { placeholder.clone() };
    let mut field = text_input(edit, style)
        .key("input")
        .color(c.text_base)
        .rich_style(kit_rich_style(k))
        .placeholder(placeholder, c.text_faint)
        .caret(c.text_base, k.selection())
        .spans(spans)
        .w_full()
        .label(name)
        .disabled(disabled);
    field = apply_combobox(field, a11y);
    if !disabled {
        field = configure(field);
    }
    let viewport = rune::auto_grow(field, min_rows, max_rows);
    // Align composer text horizontally to `theme::CARD_PAD` (14 pt) so typed text, image tiles,
    // paste chips, and the action bar below share one exact vertical rail.
    let e = col().px(crate::theme::CARD_PAD).py(padding).w_full().child(viewport);
    let e = match k.forced {
        Some(highlight) if edit.focused && !disabled => e.outline(2.0, 2.0, highlight),
        _ => e,
    };
    if disabled { e.opacity(0.5) } else { e }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Mods;

    fn ev(key: Key) -> KeyEvent {
        KeyEvent { key, mods: Mods::default() }
    }

    #[test]
    fn step_wraps_and_jumps_home_end() {
        assert_eq!(step_index(0, 5, &Key::Down), Some(1));
        assert_eq!(step_index(4, 5, &Key::Down), Some(0));
        assert_eq!(step_index(0, 5, &Key::Up), Some(4));
        assert_eq!(step_index(2, 5, &Key::Home), Some(0));
        assert_eq!(step_index(1, 5, &Key::End), Some(4));
        assert_eq!(step_index(0, 0, &Key::Down), None);
        assert_eq!(step_index(0, 0, &Key::End), None);
    }

    #[test]
    fn handle_key_respects_modifiers_and_tab() {
        assert_eq!(handle_key(&ev(Key::End), 0, 4, false), Some(ListAction::Move(3)));
        assert_eq!(handle_key(&ev(Key::Home), 3, 4, false), Some(ListAction::Move(0)));
        assert_eq!(handle_key(&ev(Key::Enter), 1, 4, false), Some(ListAction::Accept));
        assert_eq!(handle_key(&ev(Key::Tab), 1, 4, false), None);
        assert_eq!(handle_key(&ev(Key::Tab), 1, 4, true), Some(ListAction::Accept));
        assert_eq!(handle_key(&ev(Key::Escape), 0, 0, false), Some(ListAction::Dismiss));
        assert_eq!(handle_key(&ev(Key::Enter), 0, 0, false), None);

        let shifted = KeyEvent { key: Key::End, mods: Mods { shift: true, ..Mods::default() } };
        assert_eq!(handle_key(&shifted, 0, 4, true), None);
    }

    #[test]
    fn follow_window_moves_minimally() {
        assert_eq!(follow_window(0, 0, 12, 8), 0);
        assert_eq!(follow_window(0, 7, 12, 8), 0);
        assert_eq!(follow_window(0, 8, 12, 8), 1);
        assert_eq!(follow_window(0, 11, 12, 8), 4);
        assert_eq!(follow_window(4, 3, 12, 8), 3);
        assert_eq!(follow_window(4, 0, 12, 8), 0);
        assert_eq!(follow_window(3, 1, 4, 8), 0);
    }

    #[test]
    fn match_trigger_enforces_boundaries_and_fullwidth() {
        let mention = TriggerRule::new('@', TriggerBoundary::Word);
        assert_eq!(match_trigger("ask @t-02", 9, &mention), Some(TriggerMatch { start: 4, end: 9, query: "t-02" }));
        assert_eq!(match_trigger("(@t-02", 6, &mention), Some(TriggerMatch { start: 1, end: 6, query: "t-02" }));
        assert_eq!(match_trigger("me@host", 7, &mention), None);
        assert_eq!(match_trigger("hi ＠t-1", "hi ＠t-1".len(), &mention), Some(TriggerMatch { start: 3, end: "hi ＠t-1".len(), query: "t-1" }));
    }

    #[test]
    fn fuzzy_prefers_word_starts_runs_and_shorter_targets() {
        assert_eq!(fuzzy("", "anything"), Some(0));
        assert!(fuzzy("xyz", "Loom Settings").is_none());
        let acronym = fuzzy("ls", "Loom Settings").unwrap();
        let scattered = fuzzy("ls", "A long unrelated sentence").unwrap();
        assert!(acronym > scattered, "word-start match ({acronym}) beats scattered ({scattered})");
        let run = fuzzy("set", "Settings").unwrap();
        let spread = fuzzy("set", "Some extra text").unwrap();
        assert!(run > spread, "consecutive run ({run}) beats spread ({spread})");
    }

    #[test]
    fn fuzzy_typo_enforces_length_bounds_first_letter_and_transposition() {
        assert_eq!(fuzzy_typo("seti", "Settings"), None, "queries under 5 chars allow 0 typos");
        assert_eq!(fuzzy_typo("xettings", "Settings"), None, "first letter must match");
        let one = fuzzy_typo("setings", "Project Settings").expect("len 7 allows 1 typo");
        assert_eq!(one.0, 1);
        let transposed = fuzzy_typo("setitngs", "Project Settings").expect("adjacent transposition counts as 1 edit");
        assert_eq!(transposed.0, 1);
        let two = fuzzy_typo("setitnsg", "Project Settings").expect("len 8 allows 2 typos");
        assert_eq!(two.0, 2);
        assert!(transposed.1 > two.1, "1 typo scores higher than 2 typos");
        assert_eq!(fuzzy_typo("settxnsx", "Project Settings"), None, "3 typos rejected even at len 8");
        assert_eq!(fuzzy_typo("setxng", "Project Settings"), None, "2 typos rejected under len 8");
    }
}
