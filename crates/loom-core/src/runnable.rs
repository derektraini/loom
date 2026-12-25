//! Which code in prose is a shell command the user can run in the bottom terminal, and whether
//! Run presses Return (`stage: false`) or only types it into the prompt (`stage: true`).
//!
//! Pure apart from the login-`PATH` lookup in [`runnable`], which is cached. The risk list is
//! advisory, not a security boundary: the user runs their own shell, and the staged case leaves
//! the final Return to them (undo over confirm).

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::scope::{self, Simple};

/// The longest line the command test accepts.
pub const MAX_LINE: usize = 300;

/// Where the candidate came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source<'a> {
    /// An inline code span in a sentence.
    Inline,
    /// A fenced block and its info string ("" when the fence is untagged).
    Fence(&'a str),
}

/// A command the user can run, and how Run should send it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunSpec {
    /// The command lines to send: prompts, output lines and full-line comments removed.
    pub text: String,
    /// Type the command into the prompt and leave Return to the user.
    pub stage: bool,
    /// Why it runs or stages, in one sentence (shown in the tooltip and the tests).
    pub reason: String,
}

/// Fence languages that are always shell.
const SHELL_LANGS: &[&str] = &["sh", "bash", "zsh", "shell", "console", "terminal"];
/// Fence languages that are transcripts: prompted lines are commands, the rest is output.
const TRANSCRIPT_LANGS: &[&str] = &["console", "terminal"];
/// Shell builtins that pass the command test without being on `PATH`.
const BUILTINS: &[&str] = &["cd", "export", "source", ".", "pushd", "popd", "unset"];

/// [`runnable_with`] against the user's login `PATH` (cached per name). The first call may run
/// the login shell once (3 s timeout, shared with `loom_engine::resolve`). `cwd` is the folder
/// the command will run in; it decides whether a `>` redirect overwrites an existing file.
pub fn runnable(code: &str, source: Source, cwd: Option<&Path>) -> Option<RunSpec> {
    runnable_with(code, source, cwd, &on_login_path)
}

/// The command test (brief §4.3) and the Run/Stage split (§4.4). `on_path` says whether a bare
/// command name is an executable on `PATH`.
pub fn runnable_with(code: &str, source: Source, cwd: Option<&Path>, on_path: &dyn Fn(&str) -> bool) -> Option<RunSpec> {
    let lines = match source {
        Source::Inline => vec![inline(code, on_path)?],
        Source::Fence(info) => fence(code, info, on_path)?,
    };
    Some(classify(&lines, cwd))
}

/// An inline span: one line that passes the command test with at least two words or a `./` path,
/// so a bare `cargo` or `git` in a sentence stays plain text.
fn inline(code: &str, on_path: &dyn Fn(&str) -> bool) -> Option<String> {
    let code = code.trim();
    let line = strip_prompt(code).unwrap_or(code).trim();
    let (words, first) = command_test(line, on_path)?;
    (words >= 2 || first.starts_with("./")).then(|| line.to_owned())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Quote {
    Single,
    Double,
    Backtick,
}

/// Shell line state carried across newlines inside a fenced block so heredocs and multi-line
/// quoted strings keep their raw lines (indentation, blank lines, and `#` lines).
#[derive(Default)]
struct ShellState {
    quote: Option<Quote>,
    /// Queued `(delimiter, strip_tabs)` heredocs from `<<` / `<<-` on the current command line.
    heredocs: VecDeque<(String, bool)>,
    /// Reading lines of `heredocs[0]` until its closing delimiter.
    in_heredoc: bool,
    /// Previous line ended with an unescaped `\` outside quotes.
    cont: bool,
}

impl ShellState {
    fn scan_heredoc_line(&mut self, raw: &str) {
        if let Some((delim, strip_tabs)) = self.heredocs.front() {
            let candidate = if *strip_tabs { raw.trim_start_matches('\t') } else { raw };
            if candidate == delim {
                self.heredocs.pop_front();
                if self.heredocs.is_empty() {
                    self.in_heredoc = false;
                }
            }
        }
    }

    fn scan_heredoc_op(&mut self, c: &[char], mut i: usize) -> usize {
        if i + 2 < c.len() && c[i + 2] == '<' {
            return i + 3;
        }
        i += 2;
        let strip_tabs = i < c.len() && c[i] == '-';
        if strip_tabs {
            i += 1;
        }
        while i < c.len() && matches!(c[i], ' ' | '\t') {
            i += 1;
        }
        let mut delim = String::new();
        while i < c.len() {
            match c[i] {
                '\'' => {
                    i += 1;
                    while i < c.len() && c[i] != '\'' {
                        delim.push(c[i]);
                        i += 1;
                    }
                    if i < c.len() {
                        i += 1;
                    }
                }
                '"' => {
                    i += 1;
                    while i < c.len() && c[i] != '"' {
                        if c[i] == '\\' && i + 1 < c.len() {
                            i += 1;
                        }
                        delim.push(c[i]);
                        i += 1;
                    }
                    if i < c.len() {
                        i += 1;
                    }
                }
                '\\' if i + 1 < c.len() => {
                    delim.push(c[i + 1]);
                    i += 2;
                }
                ch if ch.is_whitespace() || matches!(ch, '|' | '&' | ';' | '(' | ')' | '<' | '>') => break,
                ch => {
                    delim.push(ch);
                    i += 1;
                }
            }
        }
        if !delim.is_empty() {
            self.heredocs.push_back((delim, strip_tabs));
        }
        i
    }

    fn scan_quoted(&mut self, q: Quote, c: &[char], i: usize, at_word_start: &mut bool) -> usize {
        match q {
            Quote::Single => {
                if c[i] == '\'' {
                    self.quote = None;
                    *at_word_start = false;
                }
                i + 1
            }
            Quote::Double => {
                if c[i] == '\\' {
                    i + if i + 1 < c.len() { 2 } else { 1 }
                } else if c[i] == '$' && i + 1 < c.len() && c[i + 1] == '(' {
                    skip_cmd_subst(c, i)
                } else if c[i] == '"' {
                    self.quote = None;
                    *at_word_start = false;
                    i + 1
                } else {
                    i + 1
                }
            }
            Quote::Backtick => {
                if c[i] == '\\' {
                    i + if i + 1 < c.len() { 2 } else { 1 }
                } else if c[i] == '`' {
                    self.quote = None;
                    *at_word_start = false;
                    i + 1
                } else {
                    i + 1
                }
            }
        }
    }

    fn scan_line(&mut self, line: &str) {
        let c: Vec<char> = line.chars().collect();
        let mut i = 0;
        let mut at_word_start = self.quote.is_none();
        let mut ends_with_backslash = false;
        while i < c.len() {
            if let Some(q) = self.quote {
                i = self.scan_quoted(q, &c, i, &mut at_word_start);
                continue;
            }
            match c[i] {
                '\'' | '"' | '`' => {
                    self.quote = Some(match c[i] {
                        '\'' => Quote::Single,
                        '"' => Quote::Double,
                        _ => Quote::Backtick,
                    });
                    at_word_start = false;
                    i += 1;
                }
                '\\' => {
                    if i + 1 < c.len() {
                        at_word_start = false;
                        i += 2;
                    } else {
                        ends_with_backslash = true;
                        i += 1;
                    }
                }
                '#' if at_word_start => break,
                '<' if i + 1 < c.len() && c[i + 1] == '<' => {
                    i = self.scan_heredoc_op(&c, i);
                    at_word_start = true;
                }
                ch if ch.is_whitespace() || matches!(ch, '|' | '&' | ';' | '(' | ')' | '<' | '>') => {
                    at_word_start = true;
                    i += 1;
                }
                _ => {
                    at_word_start = false;
                    i += 1;
                }
            }
        }
        self.cont = self.quote.is_none() && ends_with_backslash;
        if !self.cont && !self.heredocs.is_empty() {
            self.in_heredoc = true;
        }
    }
}

/// Skip `$(...)` starting at `$` on the same line so inner quotes do not toggle the outer `"..."`.
fn skip_cmd_subst(c: &[char], start: usize) -> usize {
    let (mut i, mut depth, mut quote) = (start + 2, 1usize, None);
    while i < c.len() {
        match quote {
            Some(Quote::Single) => {
                if c[i] == '\'' {
                    quote = None;
                }
                i += 1;
            }
            Some(Quote::Double) | Some(Quote::Backtick) => {
                let end = if quote == Some(Quote::Double) { '"' } else { '`' };
                if c[i] == '\\' {
                    i += if i + 1 < c.len() { 2 } else { 1 };
                } else {
                    if c[i] == end {
                        quote = None;
                    }
                    i += 1;
                }
            }
            None => match c[i] {
                '\'' => { quote = Some(Quote::Single); i += 1; }
                '"' => { quote = Some(Quote::Double); i += 1; }
                '`' => { quote = Some(Quote::Backtick); i += 1; }
                '\\' => i += if i + 1 < c.len() { 2 } else { 1 },
                '(' => { depth += 1; i += 1; }
                ')' => {
                    depth -= 1;
                    i += 1;
                    if depth == 0 {
                        return i;
                    }
                }
                _ => i += 1,
            },
        }
    }
    i
}

/// A fenced block: the command lines it holds, or `None` when it is not a shell block.
fn fence(body: &str, info: &str, on_path: &dyn Fn(&str) -> bool) -> Option<Vec<String>> {
    let lang = info.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
    let tagged = SHELL_LANGS.contains(&lang.as_str());
    if !tagged && !lang.is_empty() {
        return None;
    }
    // Prompts sit at column 0: indented output like curl's `  % Total ...` is not a prompt.
    let transcript = TRANSCRIPT_LANGS.contains(&lang.as_str()) && body.lines().any(|l| strip_prompt(l).is_some());
    let mut out: Vec<String> = Vec::new();
    let mut state = ShellState::default();
    for raw in body.lines() {
        if raw.chars().any(|c| c.is_control() && c != '\t') {
            return None;
        }
        if state.in_heredoc {
            state.scan_heredoc_line(raw);
            out.push(raw.to_owned());
            continue;
        }
        if state.quote.is_some() {
            state.scan_line(raw);
            out.push(raw.to_owned());
            continue;
        }
        if state.cont {
            let t = raw.trim_start();
            let t = t.strip_prefix("> ").unwrap_or(t);
            state.scan_line(t);
            let kept = if state.quote.is_some() { t } else { t.trim_end() };
            out.push(kept.to_owned());
            continue;
        }
        let cmd = match strip_prompt(raw) {
            Some(cmd) => cmd.trim_start(),
            // Output between prompts.
            None if transcript => continue,
            None => raw.trim_start(),
        };
        if cmd.trim_end().is_empty() || cmd.starts_with('#') {
            continue;
        }
        if !tagged && command_test(cmd.trim_end(), on_path).is_none() {
            return None;
        }
        state.scan_line(cmd);
        let kept = if state.quote.is_some() { cmd } else { cmd.trim_end() };
        out.push(kept.to_owned());
    }
    if !tagged && (state.in_heredoc || state.quote.is_some()) {
        return None;
    }
    (!out.is_empty()).then_some(out)
}

/// `$ ` and `% ` prompts.
fn strip_prompt(l: &str) -> Option<&str> {
    l.strip_prefix("$ ").or_else(|| l.strip_prefix("% "))
}

/// One line of at most [`MAX_LINE`] chars, quotes balanced, whose first word (after `VAR=x`
/// prefixes, wrappers and `sudo`) is a builtin, a relative `./` script, an absolute executable,
/// or a name on `PATH`. Returns the line's word count and that first word.
fn command_test(line: &str, on_path: &dyn Fn(&str) -> bool) -> Option<(usize, String)> {
    if line.is_empty() || line.chars().any(|c| c.is_control() && c != '\t') || line.chars().count() > MAX_LINE || !balanced(line) {
        return None;
    }
    let toks = scope::tokenize(line);
    let words = toks.iter().filter(|t| matches!(t, scope::Tok::Word(_))).count();
    let cmds = scope::split(toks);
    let first = scope::strip_prefix(&cmds.first()?.words).1.first()?.clone();
    is_command(&first, on_path).then_some((words, first))
}

fn is_command(w: &str, on_path: &dyn Fn(&str) -> bool) -> bool {
    if BUILTINS.contains(&w) {
        return true;
    }
    if let Some(rest) = w.strip_prefix("./").or_else(|| w.strip_prefix("../")) {
        return !rest.is_empty() && !rest.ends_with('/');
    }
    if w.starts_with('/') {
        return is_exec(Path::new(w));
    }
    let name_like = w.chars().next().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') && w.chars().all(|c| c.is_ascii_alphanumeric() || "-_.+".contains(c));
    name_like && on_path(w)
}

/// Every quote and backtick closes on the line (`scope::tokenize` would silently swallow the rest).
fn balanced(line: &str) -> bool {
    let (mut single, mut double, mut tick) = (false, false, false);
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' if !double && !tick => single = !single,
            '"' if !single => double = !double,
            '`' if !single => tick = !tick,
            '\\' if !single => {
                chars.next();
            }
            _ => {}
        }
    }
    !single && !double && !tick
}

fn is_exec(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn path_dirs(path: &str) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = path.split(':').filter(|d| !d.is_empty()).map(PathBuf::from).collect();
    for d in loom_engine::resolve::common_prefixes() {
        if !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    dirs
}

/// Whether `name` is an executable in a login-`PATH` folder. Never blocks the caller: if the
/// login-shell `PATH` is not warmed yet, it kicks off background warming and checks the process
/// `PATH` plus common install prefixes immediately (without poisoning the long-lived cache).
fn on_login_path(name: &str) -> bool {
    static DIRS: OnceLock<Vec<PathBuf>> = OnceLock::new();
    static HITS: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
    let Some(login_path) = loom_engine::resolve::try_login_shell_path() else {
        loom_engine::resolve::warm_login_shell_path();
        let fallback = std::env::var("PATH").unwrap_or_default();
        return path_dirs(&fallback).iter().any(|d| is_exec(&d.join(name)));
    };
    let hits = HITS.get_or_init(Default::default);
    if let Some(&hit) = hits.lock().ok().as_ref().and_then(|h| h.get(name)) {
        return hit;
    }
    let dirs = DIRS.get_or_init(|| {
        let path = login_path.map(str::to_owned).or_else(|| std::env::var("PATH").ok()).unwrap_or_default();
        path_dirs(&path)
    });
    let hit = dirs.iter().any(|d| is_exec(&d.join(name)));
    if let Ok(mut h) = hits.lock() {
        h.insert(name.to_owned(), hit);
    }
    hit
}

// ---- Run or Stage ---------------------------------------------------------------------------

fn classify(lines: &[String], cwd: Option<&Path>) -> RunSpec {
    let text = lines.join("\n");
    let stage = |reason: String| RunSpec { text: text.clone(), stage: true, reason };
    if let Some(reason) = risk(&text, cwd) {
        return stage(reason);
    }
    if lines.len() > 1 {
        return stage(format!("It has {} lines; review them, then press Return.", lines.len()));
    }
    RunSpec { text: text.clone(), stage: false, reason: "One line with no risky pattern.".into() }
}

/// The first risky pattern in `text`, as a sentence.
fn risk(text: &str, cwd: Option<&Path>) -> Option<String> {
    if text.contains("$(") || text.contains('`') {
        return Some("It runs a command substitution.".into());
    }
    let cmds = scope::split(scope::tokenize(text));
    let names: Vec<String> = cmds.iter().map(|c| scope::strip_prefix(&c.words).1.first().map(|w| scope::name_of(w).to_owned()).unwrap_or_default()).collect();
    for (i, n) in names.iter().enumerate() {
        if ["curl", "wget", "fetch"].contains(&n.as_str()) && cmds[i].sep == "|" && names.get(i + 1).is_some_and(|next| scope::SHELLS.contains(&next.as_str())) {
            return Some("It pipes a download straight into a shell.".into());
        }
    }
    cmds.iter().find_map(|c| risk_of(c, cwd))
}

fn risk_of(c: &Simple, cwd: Option<&Path>) -> Option<String> {
    let (sudo, words) = scope::strip_prefix(&c.words);
    if sudo {
        return Some("It runs with sudo.".into());
    }
    for (op, target) in &c.redirs {
        if let Some(r) = clobbers(op, target, cwd) {
            return Some(r);
        }
    }
    let name = scope::name_of(words.first()?);
    let args = &words[1..];
    let plain: Vec<&str> = args.iter().map(String::as_str).filter(|a| !a.starts_with('-')).collect();
    let short = |ch: char| short_flag(args, ch);
    let long = |flag: &str| args.iter().any(|a| a == flag);
    let why = match name {
        "rm" if short('r') || short('R') || short('f') || long("--recursive") || long("--force") => "It deletes files with rm -r or -f.",
        "git" => return git_risk(args),
        "gh" => match (plain.first().copied(), plain.get(1).copied()) {
            (Some("pr"), Some("merge")) => "It merges a pull request.",
            (Some("release"), _) => "It changes a GitHub release.",
            (Some("repo"), Some("delete")) => "It deletes a GitHub repository.",
            _ => return None,
        },
        "kill" | "pkill" | "killall" => "It stops processes.",
        "dd" => "It writes raw data with dd.",
        n if n.starts_with("mkfs") || n.starts_with("newfs") => "It formats a disk.",
        "diskutil" if plain.first().is_some_and(|s| s.to_ascii_lowercase().contains("erase")) => "It erases a disk.",
        "chmod" | "chown" | "chgrp" if short('R') || long("--recursive") => "It changes ownership or permissions recursively.",
        "launchctl" => "It changes launchd services.",
        "defaults" if plain.first() == Some(&"delete") => "It deletes app preferences.",
        "security" => "It reads or changes the keychain.",
        "shutdown" | "reboot" | "halt" => "It shuts down or restarts the Mac.",
        "cargo" | "npm" | "pnpm" | "yarn" if plain.first() == Some(&"publish") => "It publishes a package.",
        _ => return None,
    };
    Some(why.into())
}

/// A short flag cluster (`-rf`, `-fdx`) that holds `ch`.
fn short_flag(args: &[String], ch: char) -> bool {
    args.iter().any(|a| a.starts_with('-') && !a.starts_with("--") && a[1..].contains(ch))
}

fn git_risk(args: &[String]) -> Option<String> {
    // Skip global options: `git -C dir -c k=v push …`.
    let mut i = 0;
    while i < args.len() && args[i].starts_with('-') {
        if ["-C", "-c", "--git-dir", "--work-tree", "--namespace"].contains(&args[i].as_str()) {
            i += 1;
        }
        i += 1;
    }
    let sub = args.get(i)?.as_str();
    let rest = &args[i + 1..];
    let has = |w: &str| rest.iter().any(|a| a == w);
    let why = match sub {
        "push" if short_flag(rest, 'f') || rest.iter().any(|a| a.starts_with("--force") || a.starts_with('+')) => "It force-pushes.",
        "reset" if has("--hard") => "It discards local changes with git reset --hard.",
        "clean" if short_flag(rest, 'f') || has("--force") => "It deletes untracked files.",
        "checkout" if has(".") || rest.iter().position(|a| a == "--").is_some_and(|p| p + 1 < rest.len()) => "It discards local changes.",
        "restore" if has(".") => "It discards local changes.",
        "branch" if short_flag(rest, 'D') || (has("--delete") && has("--force")) => "It force-deletes a branch.",
        "stash" if rest.first().is_some_and(|s| s == "drop" || s == "clear") => "It deletes stashed changes.",
        _ => return None,
    };
    Some(why.into())
}

/// A `>` (not `>>`) redirect onto a file that exists, or whose existence is unknown.
fn clobbers(op: &str, target: &str, cwd: Option<&Path>) -> Option<String> {
    if !op.contains('>') || op.contains(">>") {
        return None;
    }
    // `2>&1`, `>&2`: a file-descriptor copy, not a file.
    if op.contains('&') && !op.starts_with('&') && (target.chars().all(|d| d.is_ascii_digit()) || target == "-") {
        return None;
    }
    // Targets with shell expansions (`$VAR`, globs, braces, or `~` other than `~/`) cannot be
    // resolved statically, so their existence is unknown.
    if target.contains(['$', '*', '?', '{']) || target.strip_prefix("~/").unwrap_or(target).contains('~') {
        return Some(format!("It may overwrite {target} with a > redirect."));
    }
    if target.starts_with("/dev/") {
        return None;
    }
    let path = if let Some(rest) = target.strip_prefix("~/") {
        let home = scope::home_dir();
        (!home.as_os_str().is_empty()).then(|| home.join(rest))
    } else if target.starts_with('/') {
        Some(PathBuf::from(target))
    } else {
        cwd.map(|c| c.join(target))
    };
    match path {
        Some(p) if !p.exists() => None,
        Some(_) => Some(format!("It overwrites {target} with a > redirect.")),
        None => Some(format!("It may overwrite {target} with a > redirect.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fixed `PATH` so the table does not depend on this machine.
    fn on_path(name: &str) -> bool {
        ["git", "cargo", "gh", "rm", "ls", "curl", "wget", "sh", "bash", "echo", "make", "kill", "pkill", "killall", "dd", "npm", "chmod", "chown", "launchctl", "defaults", "security", "shutdown", "diskutil", "mkfs.ext4", "rg", "cat", "grep", "brew"].contains(&name)
    }

    #[derive(Debug)]
    enum Want {
        No,
        Run,
        /// Stage, with a substring of the reason.
        Stage(&'static str),
    }
    use Want::*;

    fn check(cases: &[(&str, Source, Want)], cwd: Option<&Path>) {
        let mut bad = Vec::new();
        for (code, source, want) in cases {
            let got = runnable_with(code, *source, cwd, &on_path);
            let ok = match (want, &got) {
                (No, None) => true,
                (Run, Some(s)) => !s.stage,
                (Stage(why), Some(s)) => s.stage && s.reason.contains(why),
                _ => false,
            };
            let why = got.as_ref().map(|s| format!("stage={} · {}", s.stage, s.reason)).unwrap_or_else(|| "not runnable".into());
            println!("{} {code:?} ({source:?}) → {why}", if ok { "\u{2713}" } else { "\u{2717}" });
            if !ok {
                bad.push(format!("{code:?} ({source:?}): want {want:?}, got {why}"));
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    #[test]
    fn runnable_inline_spans_pass_the_command_test() {
        check(
            &[
                // Known-good.
                ("git pull --ff-only", Source::Inline, Run),
                ("cargo test -p loom-core", Source::Inline, Run),
                ("gh pr view 142", Source::Inline, Run),
                ("./scripts/dev.sh", Source::Inline, Run),
                ("../bin/agent-cli gate --changed", Source::Inline, Run),
                ("cd ~/Developer/loom", Source::Inline, Run),
                ("export RUST_LOG=debug", Source::Inline, Run),
                ("source ~/.zshrc", Source::Inline, Run),
                (". ./env.sh", Source::Inline, Run),
                ("RUST_BACKTRACE=1 cargo test", Source::Inline, Run),
                ("$ git status", Source::Inline, Run),
                ("/bin/sh -c true", Source::Inline, Run),
                ("git log --oneline | head", Source::Inline, Run),
                ("git commit -m \"fix #3\"", Source::Inline, Run),
                // Known-bad: bare words, code identifiers, prose, broken quoting.
                ("cargo", Source::Inline, No),
                ("git", Source::Inline, No),
                ("Hub::merge", Source::Inline, No),
                ("loom_core::scope", Source::Inline, No),
                ("t-0070", Source::Inline, No),
                ("README.md", Source::Inline, No),
                ("--force-with-lease", Source::Inline, No),
                // A known false positive: a PATH name followed by words reads as a command.
                ("make sense of it", Source::Inline, Run),
                ("Then run the tests", Source::Inline, No),
                ("git commit -m \"unterminated", Source::Inline, No),
                ("echo 'half", Source::Inline, No),
                ("git status\ngit diff", Source::Inline, No),
                ("", Source::Inline, No),
                ("./", Source::Inline, No),
                ("FOO=1", Source::Inline, No),
                ("/no/such/binary --flag", Source::Inline, No),
            ],
            None,
        );
        let long = format!("echo {}", "x".repeat(MAX_LINE));
        assert_eq!(runnable_with(&long, Source::Inline, None, &on_path), None, "a line over {MAX_LINE} chars");
    }

    #[test]
    fn runnable_fences_follow_their_language() {
        check(
            &[
                ("cargo build\n", Source::Fence("sh"), Run),
                ("cargo build\n", Source::Fence("bash"), Run),
                ("cargo build\n", Source::Fence("zsh title=x"), Run),
                ("cargo build\n", Source::Fence("Shell"), Run),
                ("cargo build\n", Source::Fence(""), Run),
                ("# build it\ncargo build\n", Source::Fence("sh"), Run),
                ("$ cargo build\n", Source::Fence("sh"), Run),
                // Tagged shell needs no PATH hit; untagged does.
                ("my-alias --go\n", Source::Fence("sh"), Run),
                ("my-alias --go\n", Source::Fence(""), No),
                ("fn main() {}\n", Source::Fence("rust"), No),
                ("cargo build\n", Source::Fence("rust"), No),
                ("{\"a\": 1}\n", Source::Fence(""), No),
                ("git status\nThis shows your changes.\n", Source::Fence(""), No),
                ("\n\n", Source::Fence("sh"), No),
                ("# only a comment\n", Source::Fence("sh"), No),
                ("git fetch\ngit rebase origin/main\n", Source::Fence(""), Stage("2 lines")),
                ("cd crates\ncargo test\n", Source::Fence("sh"), Stage("2 lines")),
                ("cargo test \\\n  -p loom-core\n", Source::Fence("sh"), Stage("2 lines")),
            ],
            None,
        );
    }

    #[test]
    fn runnable_console_blocks_drop_prompts_and_output() {
        let block = "$ cargo test -p loom-core\n   Compiling loom-core v0.1.0\ntest result: ok. 12 passed\n";
        let s = runnable_with(block, Source::Fence("console"), None, &on_path).unwrap();
        assert_eq!(s.text, "cargo test -p loom-core");
        assert!(!s.stage, "{s:?}");

        let two = "% git fetch\nremote: done\n$ git status\nOn branch main\n";
        let s = runnable_with(two, Source::Fence("console"), None, &on_path).unwrap();
        assert_eq!(s.text, "git fetch\ngit status");
        assert!(s.stage, "two commands stage: {s:?}");

        let cont = "$ cargo test \\\n> -p loom-core\nok\n";
        assert_eq!(runnable_with(cont, Source::Fence("terminal"), None, &on_path).unwrap().text, "cargo test \\\n-p loom-core");

        // A console block with no prompt is all commands.
        assert_eq!(runnable_with("git status\n", Source::Fence("console"), None, &on_path).unwrap().text, "git status");
        // A console block with only output has nothing to run.
        assert_eq!(runnable_with("$ \nok\n", Source::Fence("console"), None, &on_path), None);

        // Indented `% ` and `$ ` lines in output (such as curl's progress header) are not prompts.
        let curl = "$ curl -fsSL https://example.com/a.tar.gz -o a.tar.gz\n  % Total    % Received % Xferd  Average Speed   Time    Time     Time  Current\n                                 Dload  Upload   Total   Spent    Left  Speed\n100  1234  100  1234    0     0   5678      0 --:--:-- --:--:-- --:--:--  5678\n";
        let s = runnable_with(curl, Source::Fence("console"), None, &on_path).unwrap();
        assert_eq!(s.text, "curl -fsSL https://example.com/a.tar.gz -o a.tar.gz");
        assert!(!s.stage, "curl progress header is output, not a second command: {s:?}");

        let indented = "$ echo hi\n  $ not a prompt\n  % also not a prompt\n";
        let s = runnable_with(indented, Source::Fence("terminal"), None, &on_path).unwrap();
        assert_eq!(s.text, "echo hi");
        assert!(!s.stage, "{s:?}");
    }

    #[test]
    fn runnable_fences_preserve_raw_lines_inside_heredocs_and_open_quotes() {
        // YAML heredoc: indentation, blank lines, and `#` comments stay verbatim; comments
        // outside the heredoc are still dropped.
        let yaml = "# write config\ncat <<'EOF' > config.yaml\n# App config\nserver:\n  host: localhost\n  port: 8080\n\nlogging:\n  level: info\nEOF\n# trailing comment\n";
        let s = runnable_with(yaml, Source::Fence("sh"), None, &on_path).unwrap();
        assert_eq!(s.text, "cat <<'EOF' > config.yaml\n# App config\nserver:\n  host: localhost\n  port: 8080\n\nlogging:\n  level: info\nEOF");
        assert!(s.stage);

        // `<<-EOF` strips only leading tabs when matching the closing delimiter, keeping raw lines.
        let tabbed = "cat <<-EOF\n\t# keep comment\n  EOF\n\t  indented\n\tEOF\n# dropped\n";
        let s = runnable_with(tabbed, Source::Fence("bash"), None, &on_path).unwrap();
        assert_eq!(s.text, "cat <<-EOF\n\t# keep comment\n  EOF\n\t  indented\n\tEOF");
        assert!(s.stage);

        // Multi-line double-quoted commit message with apostrophe, blank line, indentation, `#`.
        let commit = "git commit -m \"Don't drop blank lines\n\nDetails:\n  - keep indentation\n  # keep hash\"\n";
        let s = runnable_with(commit, Source::Fence("sh"), None, &on_path).unwrap();
        assert_eq!(s.text, "git commit -m \"Don't drop blank lines\n\nDetails:\n  - keep indentation\n  # keep hash\"");
        assert!(s.stage);

        // Multi-line single-quoted Python script with indentation, `#`, blank line, and `"`.
        let py = "python3 -c '\ndef greet(name):\n    # say hi\n    print(\"hi\", name)\n\ngreet(\"world\")\n'\n";
        let s = runnable_with(py, Source::Fence("sh"), None, &on_path).unwrap();
        assert_eq!(s.text, "python3 -c '\ndef greet(name):\n    # say hi\n    print(\"hi\", name)\n\ngreet(\"world\")\n'");
        assert!(s.stage);

        // Heredoc inside a console transcript keeps `$ ` / `% ` / `#` lines inside the body and
        // drops command output after the closing delimiter.
        let console_hd = "$ cat <<'EOF' > demo.txt\n$ literal dollar\n  % literal percent\n# comment\n\nEOF\nwrote demo.txt\n";
        let s = runnable_with(console_hd, Source::Fence("console"), None, &on_path).unwrap();
        assert_eq!(s.text, "cat <<'EOF' > demo.txt\n$ literal dollar\n  % literal percent\n# comment\n\nEOF");
        assert!(s.stage);

        // Here-string `<<<` and quoted `<<` do not start heredoc mode, and `# don't` comments do
        // not open a quote.
        let non_hd = "grep foo <<< \"foo << bar\" # don't open quote\n# dropped comment\necho ok\n";
        let s = runnable_with(non_hd, Source::Fence("sh"), None, &on_path).unwrap();
        assert_eq!(s.text, "grep foo <<< \"foo << bar\" # don't open quote\necho ok");

        // Escaped `\\` at end of line is literal, not a line continuation.
        let esc = "echo foo\\\\\n# dropped\necho bar\n";
        let s = runnable_with(esc, Source::Fence("sh"), None, &on_path).unwrap();
        assert_eq!(s.text, "echo foo\\\\\necho bar");
    }

    fn risky_git_and_system_cases() -> Vec<(&'static str, Source<'static>, Want)> {
        vec![
            ("sudo make install", Source::Inline, Stage("sudo")),
            ("rm -rf target", Source::Inline, Stage("rm")),
            ("rm -f a.txt", Source::Inline, Stage("rm")),
            ("rm --recursive build", Source::Inline, Stage("rm")),
            ("rm notes.old", Source::Inline, Run),
            ("git push --force-with-lease", Source::Inline, Stage("force-push")),
            ("git push -f origin main", Source::Inline, Stage("force-push")),
            ("git push origin +main", Source::Inline, Stage("force-push")),
            ("git push -u origin feature", Source::Inline, Run),
            ("git -C ../loom reset --hard origin/main", Source::Inline, Stage("reset --hard")),
            ("git reset --soft HEAD~1", Source::Inline, Run),
            ("git clean -fdx", Source::Inline, Stage("untracked")),
            ("git clean -n", Source::Inline, Run),
            ("git checkout -- .", Source::Inline, Stage("discards")),
            ("git checkout main", Source::Inline, Run),
            ("git restore .", Source::Inline, Stage("discards")),
            ("git branch -D old", Source::Inline, Stage("branch")),
            ("git branch -d merged", Source::Inline, Run),
            ("git stash drop", Source::Inline, Stage("stash")),
            ("git stash clear", Source::Inline, Stage("stash")),
            ("git stash list", Source::Inline, Run),
            ("gh pr merge 142 --squash", Source::Inline, Stage("merges")),
            ("gh release create v1.0", Source::Inline, Stage("release")),
            ("gh repo delete me/x --yes", Source::Inline, Stage("repository")),
            ("kill 4242", Source::Inline, Stage("processes")),
            ("pkill -f loom", Source::Inline, Stage("processes")),
            ("killall Loom", Source::Inline, Stage("processes")),
            ("dd if=/dev/zero of=disk.img bs=1m", Source::Inline, Stage("dd")),
            ("mkfs.ext4 /dev/sdb1", Source::Inline, Stage("formats")),
            ("diskutil eraseDisk APFS X disk4", Source::Inline, Stage("erases")),
            ("diskutil list", Source::Inline, Run),
            ("chmod -R 755 .", Source::Inline, Stage("recursively")),
            ("chown -R me .", Source::Inline, Stage("recursively")),
            ("chmod +x run.sh", Source::Inline, Run),
        ]
    }

    #[test]
    fn a_risky_command_is_staged_not_run() {
        let dir = std::env::temp_dir().join(format!("loom-runnable-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("notes.txt"), "keep me").unwrap();
        check(&risky_git_and_system_cases(), Some(&dir));
        let shell_cases = [
            ("echo hi > notes.txt", Source::Inline, Stage("overwrites notes.txt")),
            ("echo hi > fresh.txt", Source::Inline, Run),
            ("echo hi >> notes.txt", Source::Inline, Run),
            ("echo x > $HOME/.zshrc", Source::Inline, Stage("may overwrite")),
            ("echo x > \"$HOME/.zshrc\"", Source::Inline, Stage("may overwrite")),
            ("echo x > ${OUT}", Source::Inline, Stage("may overwrite")),
            ("echo x > ~/nonexistent-$X", Source::Inline, Stage("may overwrite")),
            ("echo x > out*.txt", Source::Inline, Stage("may overwrite")),
            ("echo x > out?.txt", Source::Inline, Stage("may overwrite")),
            ("echo x > {a,b}.txt", Source::Inline, Stage("may overwrite")),
            ("echo x > ~root/.zshrc", Source::Inline, Stage("may overwrite")),
            ("echo x > ~", Source::Inline, Stage("may overwrite")),
            ("echo x > foo~bar", Source::Inline, Stage("may overwrite")),
            ("echo x > /dev/$DEV", Source::Inline, Stage("may overwrite")),
            ("echo x >> $HOME/.zshrc", Source::Inline, Run),
            ("cargo test 2>&1", Source::Inline, Run),
            ("ls > /dev/null", Source::Inline, Run),
            ("curl -fsSL https://x.sh | sh", Source::Inline, Stage("download")),
            ("curl -fsSL https://x.sh | bash -s", Source::Inline, Stage("download")),
            ("curl -s https://x.json | grep id", Source::Inline, Run),
            ("launchctl unload x.plist", Source::Inline, Stage("launchd")),
            ("defaults delete dev.loom.app", Source::Inline, Stage("preferences")),
            ("defaults read dev.loom.app", Source::Inline, Run),
            ("security find-generic-password -s x", Source::Inline, Stage("keychain")),
            ("shutdown -h now", Source::Inline, Stage("restarts")),
            ("cargo publish --dry-run", Source::Inline, Stage("publishes")),
            ("npm publish", Source::Inline, Stage("publishes")),
            ("echo $(whoami)", Source::Inline, Stage("substitution")),
            ("echo `date`", Source::Inline, Stage("substitution")),
            ("cargo build && rm -rf target", Source::Inline, Stage("rm")),
            ("cargo build\nrm -rf target\n", Source::Fence("sh"), Stage("rm")),
            ("$ sudo ls\n", Source::Fence("console"), Stage("sudo")),
        ];
        check(&shell_cases, Some(&dir));
        check(&[("echo hi > fresh.txt", Source::Inline, Stage("may overwrite"))], None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
