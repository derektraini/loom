//! Diff line annotation: comments a reviewer leaves on lines of a thread's diff, and the one
//! batched message that sends them to the thread as review feedback.
//!
//! Comments are diff-level, not stream-level: they are plain data saved with the thread
//! (`comments.json`), and sending them is an ordinary message to the thread, so the feature is
//! the same for every provider.

use crate::model::clip;
use serde::{Deserialize, Serialize};

/// Which version of a file a comment's lines belong to: the thread's (`new`) or the one it
/// changed (`old`, a removed line). Any word but `old` reads as `new`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    #[default]
    New,
    Old,
}

impl<'de> Deserialize<'de> for Side {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(if String::deserialize(d)? == "old" { Side::Old } else { Side::New })
    }
}

/// Resolving is manual: the reviewer checks a comment off. Any word but `resolved` reads as open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CommentState {
    #[default]
    Open,
    Resolved,
}

impl<'de> Deserialize<'de> for CommentState {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(if String::deserialize(d)? == "resolved" { CommentState::Resolved } else { CommentState::Open })
    }
}

/// Operations dispatched through [`crate::hub::Command::Comment`].
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub enum CommentOp {
    /// Comment on a line (or a range of lines) of a thread's diff.
    Add { path: String, side: Side, line: u32, end_line: u32, line_text: String, text: String },
    /// Check a comment off, or reopen it. Resolving is manual.
    SetState { id: u64, resolved: bool },
    Delete { id: u64 },
    /// Post the open, unsent comments to the thread as one message of review feedback.
    Send,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DiffComment {
    pub id: u64,
    /// The file, as the diff names it (relative to the worktree).
    pub path: String,
    pub side: Side,
    /// The commented line, or the first line of a commented range (1-based).
    pub line: u32,
    /// The last line of the range; equal to `line` for a single line.
    pub end_line: u32,
    /// The commented line's text when the comment was made (the first line of a range).
    #[serde(default)]
    pub line_text: String,
    pub text: String,
    pub state: CommentState,
    pub created: i64,
    /// When it was sent to the thread. A sent comment stays in the diff.
    #[serde(default)]
    pub sent: Option<i64>,
}

impl DiffComment {
    pub fn is_open(&self) -> bool {
        self.state == CommentState::Open
    }

    /// `src/cart/total.ts:42`, `src/cart/total.ts:42-45`, with a note for a removed line.
    pub fn reference(&self) -> String {
        let lines = if self.end_line > self.line { format!("{}-{}", self.line, self.end_line) } else { self.line.to_string() };
        let removed = if self.side == Side::Old { if self.end_line > self.line { " (removed lines)" } else { " (removed line)" } } else { "" };
        format!("{}:{lines}{removed}", self.path)
    }
}

/// "3 open comments", "1 open comment · 2 resolved", "No comments".
pub fn count_text(comments: &[DiffComment]) -> String {
    let open = comments.iter().filter(|c| c.is_open()).count();
    let resolved = comments.len() - open;
    use crate::words::plural;
    match (open, resolved) {
        (0, 0) => "No comments".to_owned(),
        (o, 0) => plural(o, "open comment"),
        (0, r) => format!("No open comments · {} resolved", crate::words::number(r)),
        (o, r) => format!("{} · {} resolved", plural(o, "open comment"), crate::words::number(r)),
    }
}

/// The comments a "Send comments" would send: open, and not sent before.
pub fn unsent(comments: &[DiffComment]) -> Vec<&DiffComment> {
    let mut v: Vec<&DiffComment> = comments.iter().filter(|c| c.is_open() && c.sent.is_none()).collect();
    v.sort_by(|a, b| (a.path.as_str(), a.line, a.id).cmp(&(b.path.as_str(), b.line, b.id)));
    v
}

/// One message for the whole batch: a numbered list of `file:line` references with each
/// comment, phrased as review feedback for the agent to address.
pub fn batch_message(comments: &[&DiffComment]) -> String {
    let n = comments.len();
    let mut out = format!("Review feedback on your changes: {n} comment{} on the diff. Address each one, then report what you changed (or why you left it).\n", if n == 1 { "" } else { "s" });
    for (i, c) in comments.iter().enumerate() {
        out.push_str(&format!("\n{}. {}", i + 1, c.reference()));
        let quoted = c.line_text.trim();
        if !quoted.is_empty() {
            out.push_str(&format!(" (`{}`)", clip(quoted, 100).replace('`', "'")));
        }
        out.push('\n');
        for line in c.text.trim().lines() {
            out.push_str(&format!("   {line}\n"));
        }
    }
    out
}

/// A citation of a quoted part of an agent's message, waiting in a composer until the next
/// send: the words the user selected, and their optional commentary on them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProseNote {
    pub id: u64,
    /// The words cited, as the user selected them.
    pub quote: String,
    /// The user's commentary on the quote. Empty for a bare citation.
    #[serde(default)]
    pub note: String,
}

impl ProseNote {
    /// The commentary on one line; empty for a bare citation.
    pub fn summary(&self) -> String {
        self.note.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

/// The citations as one numbered list: each quote, then the commentary under it, if any.
/// Empty when there are none.
pub fn format_prose_notes(notes: &[ProseNote]) -> String {
    if notes.is_empty() {
        return String::new();
    }
    let mut out = format!("Cited from your earlier message{}:\n", if notes.len() == 1 { "" } else { "s" });
    for (i, n) in notes.iter().enumerate() {
        let quote = n.quote.split_whitespace().collect::<Vec<_>>().join(" ");
        out.push_str(&format!("\n{}. \"{}\"\n", i + 1, clip(&quote, 280)));
        for line in n.note.trim().lines().map(str::trim_end).filter(|l| !l.trim().is_empty()) {
            out.push_str(&format!("   {line}\n"));
        }
    }
    out.trim_end().to_owned()
}

/// `message` with the citations before it. With no message, just the citations; with none,
/// just the message.
pub fn prepend_prose_notes(notes: &[ProseNote], message: &str) -> String {
    let notes = format_prose_notes(notes);
    let message = message.trim();
    match (notes.is_empty(), message.is_empty()) {
        (true, _) => message.to_owned(),
        (false, true) => notes,
        (false, false) => format!("{notes}\n\n{message}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(id: u64, quote: &str, text: &str) -> ProseNote {
        ProseNote { id, quote: quote.into(), note: text.into() }
    }

    #[test]
    fn a_bare_citation_is_one_numbered_quote() {
        let n = [note(1, "half-cent amounts  round\ndown", "")];
        assert_eq!(format_prose_notes(&n), "Cited from your earlier message:\n\n1. \"half-cent amounts round down\"");
        assert_eq!(n[0].summary(), "");
    }

    #[test]
    fn several_citations_are_numbered_in_order_with_commentary_under_them() {
        let n = [note(4, "the tax table is keyed by day", "Which table?\n\nThe EU one?"), note(9, "`new Date()`", "Use a fixed clock.")];
        let out = format_prose_notes(&n);
        assert!(out.starts_with("Cited from your earlier messages:\n"), "{out}");
        assert!(out.contains("\n1. \"the tax table is keyed by day\"\n   Which table?\n   The EU one?\n"), "{out}");
        assert!(out.ends_with("\n2. \"`new Date()`\"\n   Use a fixed clock."), "{out}");
        assert_eq!(n[0].summary(), "Which table? The EU one?");
    }

    #[test]
    fn citations_go_before_the_message_or_stand_alone() {
        let n = [note(1, "Friday", "")];
        assert_eq!(prepend_prose_notes(&n, "  Thanks.  "), format!("{}\n\nThanks.", format_prose_notes(&n)));
        assert_eq!(prepend_prose_notes(&n, " \n"), format_prose_notes(&n), "an empty message sends the citations alone");
        assert_eq!(prepend_prose_notes(&[], " Thanks. "), "Thanks.");
        assert_eq!(format_prose_notes(&[]), "");
    }

    fn c(id: u64, path: &str, line: u32, text: &str) -> DiffComment {
        DiffComment { id, path: path.into(), side: Side::New, line, end_line: line, line_text: String::new(), text: text.into(), state: CommentState::Open, created: 0, sent: None }
    }

    #[test]
    fn references_name_the_file_and_line() {
        assert_eq!(c(1, "src/a.rs", 12, "x").reference(), "src/a.rs:12");
        assert_eq!(DiffComment { end_line: 15, ..c(1, "src/a.rs", 12, "x") }.reference(), "src/a.rs:12-15");
        assert_eq!(DiffComment { side: Side::Old, ..c(1, "README.md", 3, "x") }.reference(), "README.md:3 (removed line)");
    }

    #[test]
    fn the_batch_is_one_numbered_message_of_review_feedback() {
        let all = vec![
            DiffComment { line_text: "let total = round(sum);".into(), ..c(2, "src/cart/total.ts", 42, "Use banker's rounding here.\nThe tax table assumes it.") },
            c(1, "README.md", 3, "Say which Node version this needs."),
            DiffComment { state: CommentState::Resolved, ..c(3, "src/a.rs", 1, "done already") },
            DiffComment { sent: Some(5), ..c(4, "src/a.rs", 2, "sent before") },
        ];
        let batch = unsent(&all);
        assert_eq!(batch.iter().map(|c| c.id).collect::<Vec<_>>(), [1, 2], "open and unsent only, in file order");
        let msg = batch_message(&batch);
        assert!(msg.starts_with("Review feedback on your changes: 2 comments on the diff. Address each one"), "{msg}");
        assert!(msg.contains("\n1. README.md:3\n   Say which Node version this needs.\n"), "{msg}");
        assert!(msg.contains("\n2. src/cart/total.ts:42 (`let total = round(sum);`)\n   Use banker's rounding here.\n   The tax table assumes it.\n"), "{msg}");
        assert!(!msg.contains("done already") && !msg.contains("sent before"));
        assert!(batch_message(&[&all[1]]).starts_with("Review feedback on your changes: 1 comment on the diff."));
    }

    #[test]
    fn counts_read_as_a_sentence() {
        let mut all = vec![c(1, "a", 1, "x"), c(2, "a", 2, "y"), c(3, "a", 3, "z")];
        assert_eq!(count_text(&all), "3 open comments");
        all[0].state = CommentState::Resolved;
        all[1].state = CommentState::Resolved;
        assert_eq!(count_text(&all), "1 open comment · 2 resolved");
        all[2].state = CommentState::Resolved;
        assert_eq!(count_text(&all), "No open comments · 3 resolved");
        assert_eq!(count_text(&[]), "No comments");
    }

    #[test]
    fn comment_words_round_trip_and_an_odd_word_reads_as_the_default() {
        for s in [Side::New, Side::Old] {
            assert_eq!(serde_json::from_value::<Side>(serde_json::to_value(s).unwrap()).unwrap(), s);
        }
        for s in [CommentState::Open, CommentState::Resolved] {
            assert_eq!(serde_json::from_value::<CommentState>(serde_json::to_value(s).unwrap()).unwrap(), s);
        }
        assert_eq!(serde_json::from_value::<Side>(serde_json::json!("middle")).unwrap(), Side::New);
        assert_eq!(serde_json::from_value::<CommentState>(serde_json::json!("sent")).unwrap(), CommentState::Open);
        let c: DiffComment = serde_json::from_value(serde_json::json!({"id": 1, "path": "a", "side": "old", "line": 2, "end_line": 2, "line_text": "", "text": "t", "state": "resolved", "created": 0})).unwrap();
        assert_eq!((c.side, c.state), (Side::Old, CommentState::Resolved));
    }
}
