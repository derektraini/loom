//! Motion rules, checked in the source.
//!
//! 1. A keyboard-initiated action never animates: the app's `on_key` and every control's
//!    `.on_key(...)` handler calls `tx.instant()` (directly, or in the named function it hands
//!    over to) before it changes anything. A shortcut must land in the frame it was pressed.
//! 2. Bridge-wide `tx.animated()` is on its way out: motion belongs on the mounted element that
//!    moves (token fades on its root), not on every change a poll makes. The calls that remain
//!    are listed in `ANIMATED_ALLOWED` and the count may only go down.
//!
//! `motion_budget.rs` measures the same rules at runtime (keyboard transitions settle in at most
//! two frames); this file names the line that breaks them.

use std::path::{Path, PathBuf};

const SRC: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src");

/// Files that may still call `tx.animated()`, and how many times at most.
const ANIMATED_ALLOWED: &[(&str, usize)] = &[("bridge.rs", 1)];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Source without `#[cfg(test)]` modules and comments, so prose and tests do not count.
fn code(text: &str) -> String {
    let text = text.find("#[cfg(test)]").map_or(text, |i| &text[..i]);
    text.lines().map(|l| l.split_once("//").map_or(l, |(a, _)| a)).collect::<Vec<_>>().join("\n")
}

/// The text of the balanced `(...)` that starts at `open` (an index of `(`).
fn balanced(text: &str, open: usize) -> &str {
    let mut depth = 0;
    for (i, c) in text[open..].char_indices() {
        match c {
            '(' | '{' | '[' => depth += 1,
            ')' | '}' | ']' => {
                depth -= 1;
                if depth == 0 {
                    return &text[open..=open + i];
                }
            }
            _ => {}
        }
    }
    &text[open..]
}

/// The body of `fn name`, wherever it is defined in the crate.
fn fn_body<'a>(all: &'a [(PathBuf, String)], name: &str) -> Option<&'a str> {
    for (_, t) in all {
        if let Some(i) = t.find(&format!("fn {name}(")) {
            let open = t[i..].find('{')? + i;
            return Some(balanced(t, open));
        }
    }
    None
}

fn line_of(text: &str, at: usize) -> usize {
    text[..at].matches('\n').count() + 1
}

fn sources() -> Vec<(PathBuf, String)> {
    let mut files = Vec::new();
    rust_files(Path::new(SRC), &mut files);
    files.sort();
    files.into_iter().map(|p| {
        let t = code(&std::fs::read_to_string(&p).unwrap());
        (p, t)
    }).collect()
}

#[test]
fn keyboard_handlers_call_instant() {
    let all = sources();
    let mut bad = Vec::new();
    // The app-wide handler: `tx.instant()` before the first branch that acts.
    let lib = fn_body(&all, "on_key").expect("lib.rs has on_key");
    let instant = lib.find("tx.instant()").expect("the app's on_key calls tx.instant()");
    let first_branch = lib.find("if rune_kit::shell::is_sidebar_toggle").unwrap_or(usize::MAX);
    if instant > first_branch {
        bad.push("lib.rs on_key: tx.instant() comes after the first shortcut".to_owned());
    }
    for (path, text) in &all {
        let mut from = 0;
        while let Some(i) = text[from..].find(".on_key(") {
            let at = from + i;
            let args = balanced(text, at + ".on_key".len());
            from = at + 1;
            if args.contains("instant()") {
                continue;
            }
            // A handler named rather than written inline: look inside that function.
            let name: String = args.trim_start_matches('(').chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == ':').collect();
            let name = name.rsplit("::").next().unwrap_or("");
            if !name.is_empty() && fn_body(&all, name).is_some_and(|b| b.contains("instant()")) {
                continue;
            }
            // A handler that only reads the key and changes nothing returns false without acting.
            if !args.contains("s.") && !args.contains("tx.") {
                continue;
            }
            bad.push(format!("{}:{}: an .on_key handler does not call tx.instant()", path.strip_prefix(SRC).unwrap().display(), line_of(text, at)));
        }
    }
    assert!(bad.is_empty(), "keyboard actions must not animate:\n{}", bad.join("\n"));
}

#[test]
fn bridge_wide_animation_only_shrinks() {
    let all = sources();
    let mut bad = Vec::new();
    for (path, text) in &all {
        let n = text.matches("tx.animated()").count();
        if n == 0 {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let allowed = ANIMATED_ALLOWED.iter().find(|(f, _)| *f == name).map_or(0, |(_, n)| *n);
        if n > allowed {
            bad.push(format!("{name}: {n} tx.animated() calls (allowed {allowed}); put a token fade on the mounted element instead"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
