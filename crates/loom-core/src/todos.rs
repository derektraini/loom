//! A project's todo list (`projects/<slug>/todos.json`): text, a done checkbox, and a
//! "blocks merge" flag. The guarded merge refuses while any blocking todo is unchecked and names
//! the unchecked blockers in its refusal. A todo can be made from a diff comment, keeping the
//! comment's `file:line` reference.

use crate::comments::DiffComment;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Todo {
    pub id: u64,
    pub text: String,
    #[serde(default)]
    pub done: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub blocks_merge: bool,
    pub created: i64,
    /// Where it came from, for a todo made from a diff comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<TodoSource>,
}

/// The diff comment a todo was made from: its thread, file, side and lines, and its id there.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TodoSource {
    pub thread: String,
    pub path: String,
    /// `new` or `old` (a removed line).
    pub side: String,
    pub line: u32,
    pub end_line: u32,
    /// The commented line's text when the comment was made.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub line_text: String,
    /// The comment's id in that thread's `comments.json` (the comment itself is removed).
    pub comment: u64,
}

impl TodoSource {
    /// The same `file:line` reference the comment had (`src/a.rs:12-15 (removed lines)`).
    pub fn reference(&self) -> String {
        self.as_comment().reference()
    }
    fn as_comment(&self) -> DiffComment {
        DiffComment { id: self.comment, path: self.path.clone(), side: self.side.clone(), line: self.line, end_line: self.end_line, line_text: self.line_text.clone(), text: String::new(), state: "open".into(), created: 0, sent: None }
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// A change to one todo; `None` leaves a field as it is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TodoPatch {
    pub text: Option<String>,
    pub done: Option<bool>,
    pub blocks_merge: Option<bool>,
}

/// Bound on a todo's text.
pub const TEXT_LIMIT: usize = 400;

/// One line of text, trimmed and bounded; `None` when empty.
pub fn clean_text(text: &str) -> Option<String> {
    let t = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let t: String = t.chars().take(TEXT_LIMIT).collect();
    (!t.is_empty()).then_some(t)
}

pub fn next_id(todos: &[Todo]) -> u64 {
    todos.iter().map(|t| t.id).max().unwrap_or(0) + 1
}

/// The todo a diff comment becomes: the comment's text, its reference kept as the source.
pub fn from_comment(c: &DiffComment, thread: &str, id: u64, blocks_merge: bool, now: i64) -> Todo {
    let text = clean_text(&c.text).unwrap_or_else(|| c.reference());
    Todo {
        id,
        text,
        done: false,
        blocks_merge,
        created: now,
        source: Some(TodoSource { thread: thread.to_owned(), path: c.path.clone(), side: c.side.clone(), line: c.line, end_line: c.end_line.max(c.line), line_text: c.line_text.clone(), comment: c.id }),
    }
}

/// The unchecked todos that block a merge, in list order.
pub fn blockers(todos: &[Todo]) -> Vec<&Todo> {
    todos.iter().filter(|t| t.blocks_merge && !t.done).collect()
}

/// The refusal as a headline over a list that names the blockers itself (the Review page's
/// banner): the count and what to do, without repeating each todo's text. `None` when the merge
/// may go ahead.
pub fn refusal_headline(todos: &[Todo]) -> Option<String> {
    let n = blockers(todos).len();
    (n > 0).then(|| format!("Merge refused: {n} blocking todo{} {} unchecked. Check {} off to merge.", if n == 1 { "" } else { "s" }, if n == 1 { "is" } else { "are" }, if n == 1 { "it" } else { "them" }))
}

/// The refusal the guarded merge gives while blockers remain, naming each one (the hub's own
/// words, shown where there is no list beside it); `None` when the merge may go ahead.
pub fn refusal(todos: &[Todo]) -> Option<String> {
    let b = blockers(todos);
    if b.is_empty() {
        return None;
    }
    let names = b.iter().map(|t| format!("\"{}\"", crate::model::clip(&t.text, 80))).collect::<Vec<_>>().join(", ");
    let n = b.len();
    Some(format!("Merge refused: {n} blocking todo{} {} unchecked: {names}. Check {} off to merge.", if n == 1 { "" } else { "s" }, if n == 1 { "is" } else { "are" }, if n == 1 { "it" } else { "them" }))
}

/// "3 todos · 1 blocks merge", "No todos".
pub fn count_text(todos: &[Todo]) -> String {
    let open = todos.iter().filter(|t| !t.done).count();
    let blocking = blockers(todos).len();
    match (todos.len(), open, blocking) {
        (0, _, _) => "No todos".to_owned(),
        (_, 0, _) => format!("All {} done", todos.len()),
        (_, o, 0) => format!("{o} open"),
        (_, o, b) => format!("{o} open · {b} block{} merge", if b == 1 { "s" } else { "" }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: u64, text: &str, done: bool, blocks: bool) -> Todo {
        Todo { id, text: text.into(), done, blocks_merge: blocks, created: 0, source: None }
    }

    fn comment(path: &str, side: &str, line: u32, end_line: u32) -> DiffComment {
        DiffComment { id: 4, path: path.into(), side: side.into(), line, end_line, line_text: "let x = 1;".into(), text: "  Use a constant\nhere. ".into(), state: "open".into(), created: 0, sent: None }
    }

    #[test]
    fn only_unchecked_blocking_todos_refuse_and_each_is_named() {
        let mut list = vec![t(1, "Update the changelog", false, false), t(2, "Add a regression test", false, true), t(3, "Run the migration", true, true)];
        assert_eq!(blockers(&list).iter().map(|t| t.id).collect::<Vec<_>>(), [2]);
        assert_eq!(refusal(&list).unwrap(), "Merge refused: 1 blocking todo is unchecked: \"Add a regression test\". Check it off to merge.");
        assert_eq!(refusal_headline(&list).unwrap(), "Merge refused: 1 blocking todo is unchecked. Check it off to merge.");
        list.push(t(4, "Ask legal", false, true));
        let r = refusal(&list).unwrap();
        assert!(r.starts_with("Merge refused: 2 blocking todos are unchecked: \"Add a regression test\", \"Ask legal\"."), "{r}");
        list[1].done = true;
        list[3].done = true;
        assert_eq!(refusal(&list), None, "a non-blocking open todo never refuses");
    }

    #[test]
    fn a_comment_becomes_a_todo_that_keeps_its_reference() {
        let todo = from_comment(&comment("src/a.rs", "new", 12, 12), "t-0001", 7, true, 99);
        assert_eq!((todo.id, todo.text.as_str(), todo.blocks_merge, todo.done, todo.created), (7, "Use a constant here.", true, false, 99));
        let src = todo.source.unwrap();
        assert_eq!((src.thread.as_str(), src.comment, src.reference()), ("t-0001", 4, "src/a.rs:12".to_owned()));
        assert_eq!(from_comment(&comment("src/a.rs", "new", 12, 15), "t-0001", 1, false, 0).source.unwrap().reference(), "src/a.rs:12-15");
        assert_eq!(from_comment(&comment("README.md", "old", 3, 3), "t-0001", 1, false, 0).source.unwrap().reference(), "README.md:3 (removed line)");
        assert_eq!(from_comment(&comment("README.md", "old", 3, 5), "t-0001", 1, false, 0).source.unwrap().reference(), "README.md:3-5 (removed lines)");
    }

    #[test]
    fn text_is_one_bounded_line_and_counts_read_as_a_sentence() {
        assert_eq!(clean_text("  a\n b  ").as_deref(), Some("a b"));
        assert_eq!(clean_text(" \n "), None);
        assert_eq!(clean_text(&"x".repeat(900)).unwrap().len(), TEXT_LIMIT);
        assert_eq!(count_text(&[]), "No todos");
        assert_eq!(count_text(&[t(1, "a", false, false), t(2, "b", false, true)]), "2 open · 1 blocks merge");
        assert_eq!(count_text(&[t(1, "a", false, false)]), "1 open");
        assert_eq!(count_text(&[t(1, "a", true, true)]), "All 1 done");
        assert_eq!(next_id(&[t(3, "a", false, false)]), 4);
    }
}
