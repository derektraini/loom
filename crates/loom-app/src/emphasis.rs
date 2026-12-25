//! Emphasis in agent prose (after pi-emphasis): each pill group's colours, the drawn icon for
//! each pill word and lead label, the ink of a typed inline code span, and the colour of the
//! scan marks (pass, fail, arrow, tree lines). The words live in `loom_core::pills`; this is how
//! they look.
//!
//! Icons draw natively as Rune vector [`Icon`]s inside `Markdown::on_inline_text` inline boxes
//! (`prose.rs`), keeping Markdown's render cache intact, wrapping each icon atomically with its
//! label, and hiding decorative icons from VoiceOver.

use loom_core::pills::PillTone;
use rune::{Color, Icon};
use rune_kit::Kit;

use crate::theme;

macro_rules! icon {
    ($name:ident, $id:literal, $body:literal) => {
        static $name: Icon = Icon { name: $id, view: 16.0, body: $body };
    };
}

// Every shape names its fill: the icons are rasterized as plain SVG, where an unfilled shape is
// black, unlike Rune's own icon renderer.
icon!(X, "emph-x", r#"<path d="M4.5 4.5L11.5 11.5M11.5 4.5L4.5 11.5" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" fill="none"/>"#);
icon!(SLASH_CIRCLE, "emph-blocked", r#"<circle cx="8" cy="8" r="5.25" stroke="currentColor" stroke-width="1.4" fill="none"/><path d="M4.3 11.7L11.7 4.3" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" fill="none"/>"#);
icon!(SHIELD, "emph-shield", r#"<path d="M8 2.5L12.5 4.2V7.8C12.5 10.6 10.6 12.6 8 13.5C5.4 12.6 3.5 10.6 3.5 7.8V4.2Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round" fill="none"/>"#);
icon!(HALF, "emph-partial", r#"<circle cx="8" cy="8" r="5.25" stroke="currentColor" stroke-width="1.4" fill="none"/><path d="M8 2.75A5.25 5.25 0 0 0 8 13.25Z" fill="currentColor"/>"#);
icon!(EYE, "emph-eye", r#"<path d="M1.75 8C3.2 5.3 5.4 3.9 8 3.9C10.6 3.9 12.8 5.3 14.25 8C12.8 10.7 10.6 12.1 8 12.1C5.4 12.1 3.2 10.7 1.75 8Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round" fill="none"/><circle cx="8" cy="8" r="1.9" fill="currentColor"/>"#);
icon!(PENCIL, "emph-pencil", r#"<path d="M10.2 3.3L12.7 5.8L6 12.5L3.2 12.8L3.5 10Z" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round" fill="none"/>"#);
icon!(WRENCH, "emph-wrench", r#"<path d="M12.9 5.2A3.2 3.2 0 0 1 8.7 8.3L4.3 12.7A1.2 1.2 0 0 1 2.6 11L7 6.6A3.2 3.2 0 0 1 10.1 2.4L8.5 4L9 5.9L10.9 6.4Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" fill="none"/>"#);
icon!(STAR, "emph-star", r#"<path d="M8 2.6L9.6 6.1L13.3 6.5L10.5 9L11.3 12.7L8 10.8L4.7 12.7L5.5 9L2.7 6.5L6.4 6.1Z" fill="currentColor"/>"#);
icon!(DOLLAR, "emph-dollar", r#"<path d="M10.8 5.3C10.4 4.4 9.4 3.9 8 3.9C6.4 3.9 5.4 4.7 5.4 5.8C5.4 8.4 10.8 7.1 10.8 10C10.8 11.2 9.6 12.1 8 12.1C6.5 12.1 5.4 11.5 5 10.5M8 2.5V13.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" fill="none"/>"#);
icon!(BULB, "emph-bulb", r#"<path d="M6.2 11.2C6.2 9.8 4.3 8.9 4.3 6.4A3.7 3.7 0 0 1 11.7 6.4C11.7 8.9 9.8 9.8 9.8 11.2Z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" fill="none"/><path d="M6.4 13.3H9.6" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" fill="none"/>"#);
icon!(SEARCH, "emph-search", r#"<circle cx="7" cy="7" r="4.2" stroke="currentColor" stroke-width="1.4" fill="none"/><path d="M10.2 10.2L13.3 13.3" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" fill="none"/>"#);
icon!(USERS, "emph-users", r#"<circle cx="6" cy="5.6" r="2.1" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M2.3 12.6C2.9 10.6 4.2 9.6 6 9.6C7.8 9.6 9.1 10.6 9.7 12.6M10.2 3.6A2.1 2.1 0 0 1 10.2 7.6M11.4 9.8C12.5 10.2 13.3 11.2 13.7 12.6" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" fill="none"/>"#);
icon!(FLAG, "emph-flag", r#"<path d="M3.8 13.5V2.8M3.8 3.2H11.8L10.2 5.9L11.8 8.6H3.8" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(BOLT, "emph-bolt", r#"<path d="M9 2.5L4.3 9H7.8L7 13.5L11.7 7H8.2Z" stroke="currentColor" stroke-width="0.8" stroke-linejoin="round" fill="currentColor"/>"#);
icon!(LIST, "emph-list", r#"<path d="M6.3 4.5H13M6.3 8H13M6.3 11.5H13" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" fill="none"/><circle cx="3.4" cy="4.5" r="0.95" fill="currentColor"/><circle cx="3.4" cy="8" r="0.95" fill="currentColor"/><circle cx="3.4" cy="11.5" r="0.95" fill="currentColor"/>"#);
icon!(UNDO, "emph-undo", r#"<path d="M5.6 4.2L2.9 6.9L5.6 9.6M3.2 6.9H9.4C11.4 6.9 13 8.5 13 10.5C13 12.5 11.4 13.1 9.4 13.1H7.4" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(CODE, "emph-code", r#"<path d="M5.7 4.7L2.5 8L5.7 11.3M10.3 4.7L13.5 8L10.3 11.3" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(BARS, "emph-bars", r#"<path d="M3 13.3H13M4.7 11V8.3M8 11V4.8M11.3 11V6.8" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" fill="none"/>"#);
icon!(PIN, "emph-pin", r#"<path d="M6 2.8H10M7 2.8V6.5L4.8 8.8H11.2L9 6.5V2.8M8 8.8V13.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(FLASK, "emph-flask", r#"<path d="M6.3 2.8H9.7M6.9 2.8V6.4L3.6 12C3.2 12.7 3.7 13.3 4.4 13.3H11.6C12.3 13.3 12.8 12.7 12.4 12L9.1 6.4V2.8" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(SKIP, "emph-skip", r#"<path d="M3.5 4.2L7.8 8L3.5 11.8ZM8.5 4.2L12.8 8L8.5 11.8Z" fill="currentColor"/>"#);

/// The icon a pill word draws before its label.
pub fn pill_icon(label: &str) -> &'static Icon {
    match label {
        "Blocked" => &SLASH_CIRCLE,
        "Failed" | "Broken" | "Rejected" => &X,
        "Unsafe" | "Safe" => &SHIELD,
        "Down" => &theme::ARROW_DOWN,
        "Needs you" | "Owned" => &theme::USER,
        "Decision" | "Merged" => &theme::BRANCH,
        "Unverified" => &theme::ASK,
        "In progress" => &theme::STEP_ACTIVE,
        "Partial" => &HALF,
        "Skipped" => &SKIP,
        "Pending" | "Stale" => &theme::CLOCK,
        "At risk" => &theme::WARN,
        "Review" | "Observed" | "Preview" => &EYE,
        "Todo" => &theme::BOX_OPEN,
        "Draft" | "Changed" => &PENCIL,
        "Fixed" | "Implement" => &WRENCH,
        "Recommended" => &STAR,
        "Live" => &theme::HUB,
        "Keep" => &PIN,
        "Shipped" => &theme::SEND,
        "Destructive" => &theme::TRASH,
        "Irreversible" | "Foreign" => &theme::LOCK,
        "Costs money" => &DOLLAR,
        "Brainstorm" | "Inferred" => &BULB,
        "Investigate" => &SEARCH,
        "Qualify" => &FLASK,
        "Shared" => &USERS,
        "New" => &theme::PLUS,
        "Optional" => &theme::STEP_PENDING,
        _ => &theme::CHECK,
    }
}

/// The icon a lead label or action lead-in draws before its bold word.
pub fn label_icon(word: &str) -> &'static Icon {
    match word {
        "Finding" => &SEARCH,
        "Result" => &FLAG,
        "Status" => &theme::HUB,
        "Evidence" | "Review" | "See" => &EYE,
        "Cause" | "Unblock" => &BOLT,
        "Effect" | "Next" => &theme::ARROW,
        "Fix" => &WRENCH,
        "Risk" => &theme::WARN,
        "Limits" => &SLASH_CIRCLE,
        "Cost" => &DOLLAR,
        "Decision" => &theme::BRANCH,
        "Options" | "Plan" | "Rule" => &LIST,
        "Why" => &theme::ASK,
        "How" => &BULB,
        "Example" => &CODE,
        "Rollback" | "Undo" => &UNDO,
        "Scoreboard" => &BARS,
        "Do" | "Run" => &theme::PLAY,
        "Left" => &theme::BOX_OPEN,
        "Guard" => &SHIELD,
        _ => &theme::CHECK,
    }
}

/// A pill group's chip and ink. Error, warning, success and danger are the state inks; the three
/// groups that say nothing about state take the Value Inks (DESIGN.md, Emphasis inks): kind of
/// work in Path Violet, ownership solid and context tinted in Info Blue. An older reply's pills
/// are `quiet`: they keep their word, not their colour, so only the newest reply is loud.
pub fn tone_inks(k: &Kit, tone: PillTone, quiet: bool) -> (Color, Color) {
    let v = theme::value_inks(k);
    // The Tint, Don't Fill Rule: a pill tints at 13–16%.
    let tint = 0.14;
    if quiet {
        return (k.c.layer_02, k.c.text_muted);
    }
    match tone {
        PillTone::Error => (k.c.danger.bg, k.c.danger.fg),
        PillTone::Warning => (k.c.warning.bg, k.c.warning.fg),
        PillTone::Success => (k.c.success.bg, k.c.success.fg),
        PillTone::Danger => (k.c.danger.icon, k.c.page),
        PillTone::Kind => (v.path.alpha(tint), v.path),
        PillTone::Ownership => (v.info, k.c.page),
        PillTone::Context => (v.info.alpha(tint), v.info),
    }
}

/// The Value Ink of an inline code span by what it holds: a path (`src/cart/total.ts`, `~/x`,
/// `README.md`) in Path Violet, a number or measure (`5923ms`, `40%`, `1.2.0`) in Number Amber,
/// a quoted string in String Green; `None` for anything else (a name, a command), which keeps the
/// kit's code colour.
pub fn code_ink(k: &Kit, code: &str) -> Option<Color> {
    let v = theme::value_inks(k);
    let s = code.trim();
    if s.is_empty() {
        return None;
    }
    let quoted = s.len() >= 2 && matches!((s.as_bytes()[0], s.as_bytes()[s.len() - 1]), (b'"', b'"') | (b'\'', b'\''));
    if quoted {
        return Some(v.string);
    }
    let digits = s.chars().filter(char::is_ascii_digit).count();
    let measure = s.trim_start_matches(['+', '-', '~']).chars().next().is_some_and(|c| c.is_ascii_digit())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ',' | '%' | '/' | ':' | '+' | '-' | '_'))
        && digits * 2 >= s.chars().filter(|c| c.is_ascii_alphanumeric()).count();
    if measure {
        return Some(v.number);
    }
    let spaced = s.contains(' ');
    let pathish = !spaced && (s.contains('/') || s.starts_with('~') || has_extension(s));
    pathish.then_some(v.path)
}

/// `name.ext` with a short, lowercase-led extension and something before the dot.
fn has_extension(s: &str) -> bool {
    let Some((stem, ext)) = s.rsplit_once('.') else { return false };
    !stem.is_empty() && (1..=5).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric()) && ext.starts_with(|c: char| c.is_ascii_lowercase())
}

/// The colour of a scan mark in prose: a pass mark in Ready Green, a fail mark in Failed Red, an
/// arrow in the link colour, tree lines in Faint Ink; `None` for any other character.
pub fn mark_ink(k: &Kit, c: char) -> Option<Color> {
    match c {
        '\u{2713}' | '\u{2714}' => Some(k.c.success.icon),
        '\u{2717}' | '\u{2718}' => Some(k.c.danger.icon),
        '\u{2192}' => Some(k.c.text_accent),
        // Box-drawing tree lines: vertical, branch, corner and the horizontal run.
        '\u{2500}' | '\u{2502}' | '\u{251C}' | '\u{2514}' => Some(k.c.text_faint),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom_core::pills;

    #[test]
    fn every_pill_and_label_has_a_vector_icon() {
        for (label, _) in pills::PILLS {
            assert!(!pill_icon(label).body.is_empty(), "{label}");
        }
        for w in pills::LEAD_LABELS.iter().chain(pills::ACTIONS) {
            assert!(!label_icon(w).body.is_empty(), "{w}");
        }
        assert_eq!(pill_icon("Done").name, pill_icon("Passed").name, "Done and Passed share the check icon");
        assert_ne!(pill_icon("Failed").name, pill_icon("Done").name);
    }

    #[test]
    fn inline_code_takes_the_value_ink_of_what_it_holds() {
        let k = theme::kit(true);
        let v = theme::value_inks(&k);
        for (code, want) in [
            ("src/cart/total.ts", Some(v.path)),
            ("README.md", Some(v.path)),
            ("~/Library/Loom", Some(v.path)),
            ("5923ms", Some(v.number)),
            ("40%", Some(v.number)),
            ("1.2.0", Some(v.number)),
            ("\"Pay now\"", Some(v.string)),
            ("CartTotalsLock", None),
            ("cargo test -p loom-app", None),
            ("applyTax", None),
            ("total(items)", None),
        ] {
            assert_eq!(code_ink(&k, code), want, "{code}");
        }
    }

    #[test]
    fn marks_and_tree_lines_take_their_inks() {
        let k = theme::kit(true);
        assert_eq!(mark_ink(&k, '\u{2713}'), Some(k.c.success.icon));
        assert_eq!(mark_ink(&k, '\u{2717}'), Some(k.c.danger.icon));
        assert_eq!(mark_ink(&k, '\u{2192}'), Some(k.c.text_accent));
        assert_eq!(mark_ink(&k, '\u{251C}'), Some(k.c.text_faint));
        assert_eq!(mark_ink(&k, 'a'), None);
    }
}
