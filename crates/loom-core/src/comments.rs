//! Diff line annotation: comments a reviewer leaves on lines of a thread's diff, and the one
//! batched message that sends them to the thread as review feedback.
//!
//! Comments are diff-level, not stream-level: they are plain data saved with the thread
//! (`comments.json`), and sending them is an ordinary message to the thread, so the feature is
//! the same for every provider.

use crate::model::clip;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DiffComment {
    pub id: u64,
    /// The file, as the diff names it (relative to the worktree).
    pub path: String,
    /// `new` (a line of the thread's version) or `old` (a line it removed).
    pub side: String,
    /// The commented line, or the first line of a commented range (1-based).
    pub line: u32,
    /// The last line of the range; equal to `line` for a single line.
    pub end_line: u32,
    /// The commented line's text when the comment was made (the first line of a range).
    #[serde(default)]
    pub line_text: String,
    pub text: String,
    /// `open` or `resolved`. Resolving is manual: the reviewer checks a comment off.
    pub state: String,
    pub created: i64,
    /// When it was sent to the thread. A sent comment stays in the diff.
    #[serde(default)]
    pub sent: Option<i64>,
}

impl DiffComment {
    pub fn is_open(&self) -> bool {
        self.state != "resolved"
    }

    /// `src/cart/total.ts:42`, `src/cart/total.ts:42-45`, with a note for a removed line.
    pub fn reference(&self) -> String {
        let lines = if self.end_line > self.line { format!("{}-{}", self.line, self.end_line) } else { self.line.to_string() };
        let removed = if self.side == "old" { if self.end_line > self.line { " (removed lines)" } else { " (removed line)" } } else { "" };
        format!("{}:{lines}{removed}", self.path)
    }
}

/// "3 open comments", "1 open comment · 2 resolved", "No comments".
pub fn count_text(comments: &[DiffComment]) -> String {
    let open = comments.iter().filter(|c| c.is_open()).count();
    let resolved = comments.len() - open;
    let plural = |n: usize, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    match (open, resolved) {
        (0, 0) => "No comments".to_owned(),
        (o, 0) => plural(o, "open comment"),
        (0, r) => format!("No open comments · {r} resolved"),
        (o, r) => format!("{} · {r} resolved", plural(o, "open comment")),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn c(id: u64, path: &str, line: u32, text: &str) -> DiffComment {
        DiffComment { id, path: path.into(), side: "new".into(), line, end_line: line, line_text: String::new(), text: text.into(), state: "open".into(), created: 0, sent: None }
    }

    #[test]
    fn references_name_the_file_and_line() {
        assert_eq!(c(1, "src/a.rs", 12, "x").reference(), "src/a.rs:12");
        assert_eq!(DiffComment { end_line: 15, ..c(1, "src/a.rs", 12, "x") }.reference(), "src/a.rs:12-15");
        assert_eq!(DiffComment { side: "old".into(), ..c(1, "README.md", 3, "x") }.reference(), "README.md:3 (removed line)");
    }

    #[test]
    fn the_batch_is_one_numbered_message_of_review_feedback() {
        let all = vec![
            DiffComment { line_text: "let total = round(sum);".into(), ..c(2, "src/cart/total.ts", 42, "Use banker's rounding here.\nThe tax table assumes it.") },
            c(1, "README.md", 3, "Say which Node version this needs."),
            DiffComment { state: "resolved".into(), ..c(3, "src/a.rs", 1, "done already") },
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
        all[0].state = "resolved".into();
        all[1].state = "resolved".into();
        assert_eq!(count_text(&all), "1 open comment · 2 resolved");
        all[2].state = "resolved".into();
        assert_eq!(count_text(&all), "No open comments · 3 resolved");
        assert_eq!(count_text(&[]), "No comments");
    }
}
