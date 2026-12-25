//! A run of consecutive tool calls, told as sentences: `Edited thread.rs +12 −3`,
//! `Ran cargo test 4 of 12 failed`, `Ran ls, rg · Read 3 files`.
//!
//! Pure: the thread view groups the transcript with [`runs`] and draws [`summarize`]'s result.

use loom_core::activity::{ObjectKind, Sentence, Tag, ToolKind, sentence, short_path};
use loom_core::model::{ToolCall, ToolStatus, TranscriptItem};

/// One clause of a run's sentence: a verb, what it worked on, and what came of it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Part {
    pub verb: String,
    /// One named thing (a file, a command) when `chip`; else a count or a list (`3 files`).
    pub object: String,
    pub chip: bool,
    /// The object whole, as the CLI reported it (a chip's tooltip): an absolute path.
    pub full: String,
    pub kind: ObjectKind,
    /// Muted words after the object: an MCP call's argument.
    pub note: String,
    /// Line counts or test counts; for a run of one call, also how it failed.
    pub tag: Option<Tag>,
}

impl Part {
    /// The clause as plain words: `Edited thread.rs +12 −3`.
    pub fn words(&self) -> String {
        let tag = self.tag.as_ref().map(Tag::words);
        [Some(self.verb.as_str()), Some(self.object.as_str()), Some(self.note.as_str()), tag.as_deref()].into_iter().flatten().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
    }
}

/// What a run of tool calls did, and how it went.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RunSummary {
    pub parts: Vec<Part>,
    /// The parts as plain words, joined: `Ran cargo, git · Edited 2 files +40 −8`.
    pub text: String,
    pub calls: usize,
    pub failed: usize,
    pub interrupted: usize,
    pub running: usize,
}

impl RunSummary {
    /// `N call(s)`.
    pub fn count(&self) -> String {
        plural(self.calls, "call", "calls")
    }

    /// The run's status in words. A check when every call worked; else what is still open or
    /// went wrong, worded so it never rests on colour. A run of one call carries its own tag.
    pub fn mark(&self) -> String {
        if self.running > 0 {
            return "running".to_owned();
        }
        let mut bad = Vec::new();
        if self.failed > 0 {
            bad.push(if self.calls == 1 { "failed".to_owned() } else { format!("{} failed", plural(self.failed, "call", "calls")) });
        }
        if self.interrupted > 0 {
            bad.push(if self.calls == 1 { "interrupted".to_owned() } else { format!("{} interrupted", self.interrupted) });
        }
        if bad.is_empty() { "✓".to_owned() } else { bad.join(", ") }
    }

    /// True when a call failed or was cut off.
    pub fn bad(&self) -> bool {
        self.running == 0 && (self.failed > 0 || self.interrupted > 0)
    }

    /// Whether the row needs a status mark beside the sentence: a run of one call that ended
    /// badly already says so in its own tag.
    pub fn shows_mark(&self) -> bool {
        self.calls > 1 || !self.bad()
    }

    /// The whole row as words (also its accessible label): `Read 3 files · 4 calls · done`.
    pub fn line(&self) -> String {
        let status = if self.mark() == "✓" { "done".to_owned() } else { self.mark() };
        if self.calls == 1 {
            return match (self.running > 0, self.shows_mark()) {
                (false, true) => format!("{} · done", self.text),
                _ => self.text.clone(),
            };
        }
        format!("{} · {} · {status}", self.text, self.count())
    }
}

/// Splits transcript items into maximal runs of consecutive `tool` items that started under the
/// same task-list step (`TranscriptItem::step`), so each step's calls get their own row and rail
/// label. Every other item stands alone. Returns index ranges into `items`. A run only ever grows
/// at its end: a later item never changes an earlier run.
pub fn runs(items: &[&TranscriptItem]) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < items.len() {
        let start = i;
        if let Some(first) = items[i].tool_call() {
            while i < items.len() && items[i].tool_call().is_some_and(|c| c.step == first.step) {
                i += 1;
            }
        } else {
            i += 1;
        }
        out.push(start..i);
    }
    out
}

/// A sentence's object as a run's row shows it: a path by its last two parts.
fn chip_text(s: &Sentence) -> String {
    if s.kind == ObjectKind::Path { short_path(&s.object) } else { s.object.clone() }
}

/// One clause per kind of call, in the order each kind first appears.
struct Group<'a> {
    kind: ToolKind,
    calls: Vec<(&'a ToolCall, Sentence)>,
    /// The distinct things it touched (programs, paths, patterns, tool names), in order.
    things: Vec<String>,
}

/// One tool call as a clause, its object shown as `shown` (a path relative to the worktree): the
/// sentence of an opened run's own row.
pub fn call_part(it: &ToolCall, shown: impl FnOnce(&str) -> String) -> Part {
    let s = sentence(&it.tool, &it.detail, &it.text);
    let status = it.status;
    let tag = s.tag(status).filter(|t| *t != Tag::Running);
    Part { verb: s.verb_for(status).to_owned(), object: shown(&s.object), chip: s.kind != ObjectKind::None, full: s.object.clone(), kind: s.kind, note: s.note.clone(), tag }
}

/// One summary for a run of tool calls. A run of one call reads as that call's sentence; a
/// longer run, one clause per kind of call, changes and commands first.
pub fn summarize(calls: &[&ToolCall]) -> RunSummary {
    let mut groups: Vec<Group> = Vec::new();
    let (mut failed, mut interrupted, mut running) = (0, 0, 0);
    for it in calls {
        match it.status {
            ToolStatus::Error => failed += 1,
            ToolStatus::Interrupted => interrupted += 1,
            ToolStatus::Running => running += 1,
            ToolStatus::Ok => {}
        }
        let s = sentence(&it.tool, &it.detail, &it.text);
        let kind = s.tool;
        let things = match kind {
            // Every line of the command, not only the first the sentence shows.
            ToolKind::Run => programs(&loom_core::activity::input_summary(&it.tool, &it.detail)),
            ToolKind::Todo => Vec::new(),
            ToolKind::Other => vec![s.object.clone()],
            ToolKind::Read
            | ToolKind::Write
            | ToolKind::Edit
            | ToolKind::Search
            | ToolKind::List
            | ToolKind::Fetch
            | ToolKind::WebSearch
            | ToolKind::Agent
            | ToolKind::Ask => one(&s.object),
        };
        let at = match groups.iter().position(|g| g.kind == kind) {
            Some(at) => at,
            None => {
                groups.push(Group { kind, calls: Vec::new(), things: Vec::new() });
                groups.len() - 1
            }
        };
        let g = &mut groups[at];
        g.calls.push((it, s));
        for t in things {
            if !g.things.contains(&t) {
                g.things.push(t);
            }
        }
    }
    let single = calls.len() == 1;
    // Front-loaded: what changed and what ran come first, so a cut line still says them.
    groups.sort_by_key(|g| g.kind.rank());
    let parts: Vec<Part> = groups.iter().map(|g| part(g, single)).collect();
    let text = parts.iter().map(Part::words).collect::<Vec<_>>().join(" · ");
    RunSummary { parts, text, calls: calls.len(), failed, interrupted, running }
}

fn part(g: &Group, single: bool) -> Part {
    let (n, k) = (g.calls.len(), g.things.len().max(1));
    let (first, s) = (&g.calls[0].0, &g.calls[0].1);
    // A run of one call is that call's sentence, its object a chip. In a longer run only a
    // changed file keeps its name (the work a reader looks for); reads, searches and commands
    // are counted or named by program, so the folded line stays short.
    let named = matches!(g.kind, ToolKind::Edit | ToolKind::Write) && g.things.len() == 1;
    if single || named {
        let status = if single { first.status } else { ToolStatus::Ok };
        // A run of one call: its tag says how it failed (the verb already says it runs).
        let tag = if single { s.tag(status).filter(|t| *t != Tag::Running) } else { content_tag(g) };
        let chip = s.kind != ObjectKind::None;
        let note = if !single && n > 1 { format!("\u{00d7}{n}") } else { s.note.clone() };
        return Part { verb: s.verb_for(status).to_owned(), object: chip_text(s), chip, full: s.object.clone(), kind: s.kind, note, tag };
    }
    let list = |words: &[String]| words.join(", ");
    let (verb, object, kind) = match g.kind {
        ToolKind::Run if g.things.is_empty() => ("Ran", plural(n, "command", "commands"), ObjectKind::Text),
        ToolKind::Run if g.things.len() == 1 && n > 1 => ("Ran", format!("{} \u{00d7}{n}", g.things[0]), ObjectKind::Command),
        ToolKind::Run => ("Ran", list(&g.things), ObjectKind::Command),
        ToolKind::Other => ("Used", counted_tools(g), ObjectKind::Tool),
        ToolKind::Read => ("Read", plural(k, "file", "files"), ObjectKind::Text),
        ToolKind::Write => ("Wrote", plural(k, "file", "files"), ObjectKind::Text),
        ToolKind::Edit => ("Edited", plural(k, "file", "files"), ObjectKind::Text),
        ToolKind::Search => ("Searched", plural(k, "pattern", "patterns"), ObjectKind::Text),
        ToolKind::List => ("Listed", plural(k, "folder", "folders"), ObjectKind::Text),
        ToolKind::Fetch => ("Fetched", plural(k, "page", "pages"), ObjectKind::Text),
        ToolKind::WebSearch => ("Searched the web", if n == 1 { "once".to_owned() } else { format!("{n} times") }, ObjectKind::Text),
        ToolKind::Agent => ("Delegated", plural(n, "task", "tasks"), ObjectKind::Text),
        ToolKind::Todo => ("Updated the task list", if n > 1 { format!("{n} times") } else { String::new() }, if n > 1 { ObjectKind::Text } else { ObjectKind::None }),
        ToolKind::Ask => ("Asked", plural(n, "question", "questions"), ObjectKind::Text),
    };
    Part { verb: verb.to_owned(), full: object.clone(), object, chip: false, kind, note: String::new(), tag: content_tag(g) }
}

/// Each distinct `ToolKind::Other` tool in order of first use, suffixed with `×N` when called
/// more than once so the folded summary reconciles with the row's total call count.
fn counted_tools(g: &Group) -> String {
    g.things
        .iter()
        .map(|name| {
            let count = g.calls.iter().filter(|(_, s)| &s.object == name).count();
            if count > 1 { format!("{name} \u{00d7}{count}") } else { name.clone() }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// What a clause of a longer run produced: the line counts of its edits that worked, summed; the
/// test counts of its latest command that ran tests.
fn content_tag(g: &Group) -> Option<Tag> {
    match g.kind {
        ToolKind::Edit | ToolKind::Write => g.calls.iter().filter(|(it, _)| it.status == ToolStatus::Ok).filter_map(|(_, s)| match s.result {
            Some(Tag::Diff(d)) => Some(d),
            _ => None,
        }).reduce(|a, b| a + b).map(Tag::Diff),
        ToolKind::Run => g.calls.iter().rev().find_map(|(_, s)| s.result.clone().filter(|t| matches!(t, Tag::Tests(_)))),
        ToolKind::Read
        | ToolKind::Search
        | ToolKind::List
        | ToolKind::Fetch
        | ToolKind::WebSearch
        | ToolKind::Agent
        | ToolKind::Todo
        | ToolKind::Ask
        | ToolKind::Other => None,
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn one(detail: &str) -> Vec<String> {
    if detail.is_empty() { Vec::new() } else { vec![detail.to_owned()] }
}

/// Words that start a segment but are not the program it runs: skipped, and the next word is
/// read instead.
const PREFIXES: &[&str] = &["sudo", "env", "time", "nohup", "exec", "command", "builtin", "nice", "timeout", "xargs", "then", "else", "do", "if", "elif", "while", "until", "!", "{", "}", "("];
/// Segments that only change the shell's own state, or are shell syntax: no program to name.
const SKIP: &[&str] = &["cd", "pushd", "popd", "export", "unset", "set", "source", ".", "for", "case", "esac", "fi", "done", "local", "declare", "shopt", "alias", "return", "exit", "true", "false", ":", "wait", "[", "[["];

/// The programs a shell command runs, in order of first use, without `cd`, wrappers, shell
/// keywords, assignments and glue (`&&`, `||`, `;`, `|`, `$(…)`).
pub fn programs(cmd: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for seg in segments(&strip_heredocs(cmd)) {
        let mut words = seg.iter().map(String::as_str);
        let mut prev = "";
        let prog = loop {
            let Some(w) = words.next() else { break None };
            let w = w.trim_start_matches(['(', '{']).trim_end_matches([')', '}']);
            if w.is_empty() || is_assignment(w) || w.starts_with('-') || is_redirect(w) {
                continue;
            }
            // `timeout 10 cmd`, `nice -n 5 cmd`: a number after a wrapper is its argument.
            if matches!(prev, "timeout" | "nice") && w.starts_with(|c: char| c.is_ascii_digit()) {
                continue;
            }
            if PREFIXES.contains(&w) {
                prev = w;
                continue;
            }
            break Some(w);
        };
        let Some(prog) = prog else { continue };
        if SKIP.contains(&prog) {
            continue;
        }
        let name = prog.rsplit('/').next().unwrap_or(prog);
        if name.is_empty() || name.contains('$') {
            continue;
        }
        if !out.iter().any(|o| o == name) {
            out.push(name.to_owned());
        }
    }
    out
}

fn is_assignment(w: &str) -> bool {
    match w.find('=') {
        Some(at) if at > 0 => w[..at].chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
        _ => false,
    }
}

fn is_redirect(w: &str) -> bool {
    let w = w.trim_start_matches(|c: char| c.is_ascii_digit());
    w.starts_with('>') || w.starts_with('<') || w.starts_with('&')
}

/// Drops heredoc bodies (`<<EOF` … `EOF`), so their lines do not read as commands.
fn strip_heredocs(cmd: &str) -> String {
    let mut out = String::new();
    let mut until: Option<String> = None;
    for line in cmd.lines() {
        if let Some(d) = &until {
            if line.trim() == d {
                until = None;
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
        if let Some(at) = line.find("<<") {
            let rest = line[at + 2..].trim_start_matches(['-', '<']).trim_start();
            let d: String = rest.trim_start_matches(['\'', '"']).chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            if !d.is_empty() {
                until = Some(d);
            }
        }
    }
    out
}

/// Splits a command into its simple commands: words, quote-aware, broken at `&&`, `||`, `;`,
/// `|`, `&`, newlines, `$(`, `(` and backticks.
fn segments(cmd: &str) -> Vec<Vec<String>> {
    let mut segs: Vec<Vec<String>> = vec![Vec::new()];
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut chars = cmd.chars().peekable();
    let flush = |word: &mut String, segs: &mut Vec<Vec<String>>| {
        if !word.is_empty() && let Some(last) = segs.last_mut() {
            last.push(std::mem::take(word));
        }
    };
    let cut = |word: &mut String, segs: &mut Vec<Vec<String>>| {
        flush(word, segs);
        if segs.last().is_some_and(|last| !last.is_empty()) {
            segs.push(Vec::new());
        }
    };
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else if c == '\\' && q == '"' {
                if let Some(n) = chars.next() {
                    word.push(n);
                }
            } else {
                word.push(c);
            }
            continue;
        }
        match c {
            '\'' | '"' => quote = Some(c),
            '\\' => {
                // A line continuation joins lines; any other escape keeps the next character.
                match chars.next() {
                    Some('\n') | None => {}
                    Some(n) => word.push(n),
                }
            }
            ' ' | '\t' => flush(&mut word, &mut segs),
            ';' | '|' | '&' | '\n' | '`' | '(' | ')' => {
                // `2>&1` and `&>` are redirects, not glue.
                if c == '&' && (word.ends_with('>') || chars.peek() == Some(&'>')) {
                    word.push(c);
                    continue;
                }
                // `$(`: the `$` belongs to the substitution, not the word before it.
                if c == '(' && word.ends_with('$') {
                    word.pop();
                }
                cut(&mut word, &mut segs);
            }
            _ => word.push(c),
        }
    }
    flush(&mut word, &mut segs);
    segs.retain(|s| !s.is_empty());
    segs
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom_core::model::{Item, PermissionAsk, ReqStatus};

    fn tool(name: &str, detail: &str, status: &str) -> ToolCall {
        ToolCall { text: String::new(), tool: name.into(), id: String::new(), status: serde_json::from_value(serde_json::json!(status)).unwrap(), detail: detail.into(), step: String::new(), duration_ms: None, exit_code: None }
    }

    fn sum(items: &[ToolCall]) -> RunSummary {
        summarize(&items.iter().collect::<Vec<_>>())
    }

    #[test]
    fn programs_skip_cd_wrappers_and_glue() {
        assert_eq!(programs(r#"cd "t-0005-fix-the-dither-animation-dra" && sed -n 500,540p crates/loom-app/src/view/thread.rs"#), ["sed"]);
        assert_eq!(programs("d=$(ls -d ~/.cargo/git/checkouts/rune-*/7f12372* 2>/dev/null | head -1); echo $d; cat x"), ["ls", "head", "echo", "cat"]);
        assert_eq!(programs(r#"cd ~/x && grep -rn "pub fn pin(" . | head -20"#), ["grep", "head"]);
        assert_eq!(programs("ls; rg foo | sed 's/a|b/c/'; ls -la"), ["ls", "rg", "sed"]);
        assert_eq!(programs("FOO=1 sudo -E env BAR=2 /usr/bin/git status 2>&1 | tee out.log"), ["git", "tee"]);
        assert_eq!(programs("timeout 10 cargo test || true"), ["cargo"]);
        assert_eq!(programs("for f in *.rs; do wc -l \"$f\"; done"), ["wc"]);
        assert_eq!(programs("if [ -f a ]; then make; fi"), ["make"]);
        assert_eq!(programs("cat > out.txt <<'EOF'\nrm -rf nothing\nEOF\ngit add out.txt"), ["cat", "git"]);
        assert_eq!(programs("cargo build \\\n  --release && ./scripts/verify.sh"), ["cargo", "verify.sh"]);
        assert_eq!(programs("cd /tmp"), Vec::<String>::new());
        assert_eq!(programs(""), Vec::<String>::new());
    }

    #[test]
    fn bash_runs_name_their_programs() {
        let s = sum(&[tool("Bash", "ls -la", "ok"), tool("Bash", "rg foo && sed -n 1,2p x", "ok")]);
        assert_eq!(s.line(), "Ran ls, rg, sed · 2 calls · done");
        assert_eq!(s.mark(), "✓");
        // A run of one command reads as its sentence: the command, without its `cd`.
        assert_eq!(sum(&[tool("Bash", "cd /w && cargo test -p loom-core", "ok")]).line(), "Ran cargo test -p loom-core · done");
    }

    #[test]
    fn other_tools_read_as_verb_phrases_changes_first() {
        let s = sum(&[
            tool("Read", "/w/a.rs", "ok"),
            tool("Grep", "fn main", "ok"),
            tool("Read", "/w/b.rs", "ok"),
            tool("Read", "/w/a.rs", "ok"),
            tool("Edit", "/w/a.rs", "ok"),
            tool("MultiEdit", "/w/b.rs", "ok"),
            tool("Bash", "cargo test", "ok"),
            tool("Glob", "**/*.md", "ok"),
            tool("Write", "/w/src/c.rs", "ok"),
        ]);
        // Changes and commands come first; only a changed file keeps its name (by its last two
        // parts), on a chip.
        assert_eq!(s.text, "Edited 2 files · Wrote src/c.rs · Ran cargo · Read 2 files · Searched 2 patterns");
        assert_eq!(s.parts.iter().map(|p| p.chip).collect::<Vec<_>>(), [false, true, false, false, false]);
        assert_eq!(s.count(), "9 calls");
        let s = sum(&[tool("WebFetch", "https://a", "ok"), tool("WebSearch", "rust", "ok"), tool("Task", "Explore", "ok"), tool("TodoWrite", "", "ok"), tool("mcp__rex__run", "{}", "ok"), tool("Skill", "", "ok")]);
        // An MCP tool keeps its server (loom-daily: the user's MCP servers must stay apart).
        assert_eq!(s.text, "Delegated 1 task · Used run (rex), Skill · Fetched 1 page · Searched the web once · Updated the task list");
        // Reads are counted, by distinct file.
        assert_eq!(sum(&[tool("Read", "/w/a.rs", "ok"), tool("Read", "/w/a.rs", "ok"), tool("Bash", "ls", "ok")]).text, "Ran ls · Read 1 file");
    }

    #[test]
    fn pi_lowercase_tool_names_are_understood() {
        assert_eq!(sum(&[tool("bash", "ls", "ok"), tool("read", "/x", "ok"), tool("edit", "/x", "ok")]).text, "Edited x · Ran ls · Read 1 file");
    }

    #[test]
    fn pi_json_details_from_older_transcripts_read_as_their_arguments() {
        let s = sum(&[
            tool("bash", r#"{"command":"cd \"/w t\" && git log -1 && rg -il todo | head -80"}"#, "ok"),
            tool("bash", r#"{"command":"cargo build"}"#, "ok"),
            tool("read", r#"{"path":"/w/a.rs"}"#, "ok"),
            tool("write", r##"{"content":"# Todos\nbody","path":"/w/b.md"}"##, "ok"),
        ]);
        assert_eq!(s.text, "Wrote w/b.md +2 · Ran git, rg, head, cargo · Read 1 file");
    }

    #[test]
    fn edits_sum_their_line_counts_and_commands_carry_test_counts() {
        let s = sum(&[
            tool("Edit", "/w/view/thread.rs · +12 −3", "ok"),
            tool("Edit", "/w/src/tool_runs.rs · +30 −5", "ok"),
            tool("Edit", "/w/src/x.rs · +9 −9", "error"),
            ToolCall { text: "test result: FAILED. 8 passed; 4 failed; 0 ignored".into(), ..tool("Bash", "cargo test", "error") },
        ]);
        // A failed edit changed nothing, so its counts are left out.
        assert_eq!(s.text, "Edited 3 files +42 −8 · Ran cargo 4 of 12 failed");
        assert_eq!(s.line(), "Edited 3 files +42 −8 · Ran cargo 4 of 12 failed · 4 calls · 2 calls failed");
        // The latest test run wins: a fix that passes reads as passed.
        let s = sum(&[
            ToolCall { text: "test result: FAILED. 8 passed; 4 failed".into(), ..tool("Bash", "cargo test", "error") },
            ToolCall { text: "test result: ok. 12 passed; 0 failed".into(), ..tool("Bash", "cargo test", "ok") },
        ]);
        assert_eq!(s.parts[0].tag.as_ref().map(|t| t.words()), Some("12 of 12 passed".into()));
    }

    #[test]
    fn a_run_of_one_call_carries_its_own_worded_status() {
        let one = |it: ToolCall| sum(&[it]);
        let s = one(tool("Edit", "/w/view/thread.rs · +12 −3", "ok"));
        assert_eq!((s.text.as_str(), s.shows_mark()), ("Edited view/thread.rs +12 −3", true));
        let s = one(ToolCall { text: "error: x\nCommand exited with code 2".into(), ..tool("bash", "make", "error") });
        assert_eq!((s.line(), s.shows_mark(), s.bad()), ("Ran make failed (exit 2)".into(), false, true));
        let s = one(tool("Bash", "cargo test", "running"));
        assert_eq!((s.text.as_str(), s.mark().as_str()), ("Running cargo test", "running"));
        assert_eq!(one(tool("Bash", "sleep 9", "interrupted")).text, "Ran sleep 9 interrupted");
    }

    #[test]
    fn the_mark_says_how_the_run_went() {
        assert_eq!(sum(&[tool("Bash", "ls", "ok"), tool("Bash", "rg x", "error"), tool("Read", "/a", "error")]).line(), "Ran ls, rg · Read 1 file · 3 calls · 2 calls failed");
        assert_eq!(sum(&[tool("Bash", "ls", "ok"), tool("Bash", "sleep 9", "running")]).mark(), "running");
        assert_eq!(sum(&[tool("Bash", "ls", "error"), tool("Bash", "sleep 9", "interrupted")]).mark(), "1 call failed, 1 interrupted");
    }

    #[test]
    fn runs_group_only_consecutive_tools() {
        let row = |body| TranscriptItem { n: 0, ts: 0, body };
        let said = || row(Item::Assistant { text: String::new() });
        let call = |name, detail| row(Item::Tool(tool(name, detail, "ok")));
        let ask = row(Item::Permission(PermissionAsk { text: String::new(), tool: "Bash".into(), id: String::new(), status: ReqStatus::Open, detail: String::new(), scope: None, review: None }));
        let items = [said(), call("Bash", "ls"), call("Read", "/a"), ask, call("Bash", "ls"), said()];
        assert_eq!(runs(&items.iter().collect::<Vec<_>>()), [0..1, 1..3, 3..4, 4..5, 5..6]);
        // A new task-list step starts a new run, even with no prose between.
        let step = |name: &str, step: &str| row(Item::Tool(ToolCall { step: step.into(), ..tool(name, "", "ok") }));
        let items = [step("Read", ""), step("Read", "Reading"), step("Grep", "Reading"), step("Edit", "Editing"), step("Bash", "")];
        assert_eq!(runs(&items.iter().collect::<Vec<_>>()), [0..1, 1..3, 3..4, 4..5]);
    }

    #[test]
    fn repeated_codemode_and_grouped_calls_show_counts() {
        // Reconciles the folded summary with the right-hand total: 3 + 2 + 1 + 2 = 8 calls.
        let s = sum(&[
            tool("codemode", "{}", "ok"),
            tool("codemode", "{}", "error"),
            tool("codemode", "{}", "ok"),
            tool("Read", "/w/a.rs", "ok"),
            tool("Read", "/w/b.rs", "ok"),
            tool("LS", "/w/src", "ok"),
            tool("Grep", "foo", "ok"),
            tool("Grep", "bar", "ok"),
        ]);
        assert_eq!(s.text, "Used codemode \u{00d7}3 · Read 2 files · Listed 1 folder · Searched 2 patterns");
        assert_eq!(s.count(), "8 calls");
        assert_eq!(s.mark(), "1 call failed");

        // Mixed ToolKind::Other calls count only repeated tools.
        let s = sum(&[tool("mcp__rex__run", "{}", "ok"), tool("mcp__rex__run", "{}", "ok"), tool("Skill", "", "ok")]);
        assert_eq!(s.text, "Used run (rex) \u{00d7}2, Skill");

        // Repeated edits to a single file show ×N before their summed diff.
        let s = sum(&[
            tool("Edit", "/w/view/thread.rs · +2 −1", "ok"),
            tool("Edit", "/w/view/thread.rs · +2 −1", "ok"),
            tool("Edit", "/w/view/thread.rs · +2 −1", "ok"),
            tool("Read", "/w/a.rs", "ok"),
        ]);
        assert_eq!(s.text, "Edited view/thread.rs \u{00d7}3 +6 −3 · Read 1 file");
        assert_eq!(s.count(), "4 calls");

        // Repeated single-program shell runs show ×N.
        let s = sum(&[tool("Bash", "cargo check", "ok"), tool("Bash", "cargo test", "ok"), tool("Bash", "cargo clippy", "ok")]);
        assert_eq!(s.text, "Ran cargo \u{00d7}3");

        // Repeated TodoWrite calls show how many times.
        let s = sum(&[tool("TodoWrite", "", "ok"), tool("TodoWrite", "", "ok"), tool("Read", "/w/a.rs", "ok")]);
        assert_eq!(s.text, "Read 1 file · Updated the task list 2 times");
    }
}
