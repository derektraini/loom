//! What a running thread is doing right now, in plain words, for the activity strip.
//!
//! The hub owns the truth: every agent event updates the thread's current action and the time
//! the last event arrived, and the ticker hands the UI a small list whenever it changes. The
//! words always name the real tool event ("running cargo test", "editing src/main.rs"); there is
//! no generic filler, so a long wait still says what is being waited on.

use crate::model::{ToolStatus, clip};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One thread with a turn in flight.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ThreadActivity {
    pub tid: String,
    /// The current action as a lower-case phrase that reads after the thread's title.
    pub action: String,
    /// Unix seconds the action became current (for "Still working: …" past ten seconds).
    pub action_since: i64,
    /// Unix seconds the turn started.
    pub turn_started: i64,
    /// Unix seconds of the last event from the worker, of any kind. Coarse: the hub refreshes it
    /// about every five seconds while events flow, which is enough to name a stall in minutes.
    pub last_event: i64,
    /// Messages waiting for the current turn to end (the composer's queue mode).
    #[serde(default)]
    pub queued: usize,
    /// The thread's task list at a glance ("3 of 6", and the running step).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<crate::steps::Glance>,
    /// A planned wait (a `loom-wait` fence): the job and the unix second it should end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<(String, i64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub perm_review: Option<(i64, String)>,
}

pub const STARTING: &str = "starting";
pub const THINKING: &str = "thinking";
pub const WRITING: &str = "writing a reply";

/// The last two components of a path: enough to recognise a file without its whole worktree.
pub fn short_path(path: &str) -> String {
    let mut parts = path.trim_end_matches('/').rsplit('/').filter(|p| !p.is_empty());
    match (parts.next(), parts.next()) {
        (None, _) => path.to_owned(),
        (Some(one), None) => one.to_owned(),
        (Some(file), Some(dir)) => format!("{dir}/{file}"),
    }
}

/// What a tool does, read from its name alone. Claude and Pi name one tool in several ways
/// (`Bash`, `bash`, `shell`); the name is matched without regard to case, and each place that
/// treats tools by what they do asks this once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum ToolKind {
    Run,
    Read,
    Write,
    Edit,
    Search,
    List,
    Fetch,
    WebSearch,
    Agent,
    Todo,
    Ask,
    /// Any other tool, an MCP tool included.
    Other,
}

impl ToolKind {
    pub fn of(name: &str) -> ToolKind {
        match name.to_ascii_lowercase().as_str() {
            "bash" | "shell" | "exec" | "run" => ToolKind::Run,
            "read" | "view" | "cat" => ToolKind::Read,
            "write" | "create" => ToolKind::Write,
            "edit" | "multiedit" | "notebookedit" | "str_replace" | "apply_patch" | "patch" => ToolKind::Edit,
            "grep" | "glob" | "find" | "search" => ToolKind::Search,
            "ls" => ToolKind::List,
            "webfetch" | "fetch" => ToolKind::Fetch,
            "websearch" => ToolKind::WebSearch,
            "task" | "agent" => ToolKind::Agent,
            "todowrite" | "todoread" | "todo" | "taskcreate" | "taskupdate" => ToolKind::Todo,
            "askuserquestion" => ToolKind::Ask,
            _ => ToolKind::Other,
        }
    }

    /// Where a kind of call sits in a longer run's line: changes, then commands, then lookups.
    pub fn rank(self) -> u8 {
        match self {
            ToolKind::Edit | ToolKind::Write => 0,
            ToolKind::Run => 1,
            ToolKind::Other | ToolKind::Agent | ToolKind::Ask => 2,
            ToolKind::Fetch | ToolKind::WebSearch => 3,
            ToolKind::Search | ToolKind::Read | ToolKind::List => 4,
            ToolKind::Todo => 5,
        }
    }
}

/// A tool call as a phrase: "running cargo test", "editing src/main.rs". Claude names tools
/// `Bash`/`Read` with a `file_path`; Pi names them `bash`/`read` with a `path`. Both read alike.
pub fn tool_phrase(name: &str, input: &Value) -> String {
    let pick = |keys: &[&str]| keys.iter().find_map(|k| input.get(*k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()));
    let line = |s: &str| clip(s.lines().next().unwrap_or("").trim(), 48);
    const PATH: &[&str] = &["file_path", "path", "notebook_path"];
    match ToolKind::of(name) {
        ToolKind::Run => pick(&["command", "cmd"]).map(|c| format!("running {}", line(c))).unwrap_or_else(|| "running a command".into()),
        ToolKind::Read => pick(PATH).map(|p| format!("reading {}", short_path(p))).unwrap_or_else(|| "reading a file".into()),
        ToolKind::Write | ToolKind::Edit => pick(PATH).map(|p| format!("editing {}", short_path(p))).unwrap_or_else(|| "editing a file".into()),
        ToolKind::List => pick(PATH).map(|p| format!("listing {}", short_path(p))).unwrap_or_else(|| "listing the files".into()),
        ToolKind::Search => pick(&["pattern"]).map(|p| format!("searching for {}", line(p))).unwrap_or_else(|| "searching the files".into()),
        ToolKind::Fetch => pick(&["url"]).map(|u| format!("fetching {}", line(u.trim_start_matches("https://").trim_start_matches("http://")))).unwrap_or_else(|| "fetching a page".into()),
        ToolKind::WebSearch => pick(&["query"]).map(|q| format!("searching the web for {}", line(q))).unwrap_or_else(|| "searching the web".into()),
        ToolKind::Agent => pick(&["description"]).map(|d| format!("delegating: {}", line(d))).unwrap_or_else(|| "delegating a subtask".into()),
        ToolKind::Todo => "updating its task list".into(),
        ToolKind::Ask | ToolKind::Other => format!("using {}", tool_label(name)),
    }
}

/// A tool's name as people read it: an MCP tool `mcp__<server>__<tool>` reads as
/// `<tool> (<server>)`, so the server stays visible and two servers' tools with one name stay
/// apart. Built-in lowercase pi names (`bash`, `edit`, `write`, `read`, `grep`, `find`, `ls`) read
/// in title case so headings like "Bash wants permission" read uniformly. Any other name is shown
/// as it is.
pub fn tool_label(name: &str) -> String {
    match name.strip_prefix("mcp__").and_then(|r| r.split_once("__")) {
        Some((server, tool)) if !server.is_empty() && !tool.is_empty() => format!("{tool} ({})", server_label(server)),
        _ => match name {
            "bash" => "Bash".into(),
            "edit" => "Edit".into(),
            "write" => "Write".into(),
            "read" => "Read".into(),
            "grep" => "Grep".into(),
            "find" => "Find".into(),
            "ls" => "LS".into(),
            _ => name.to_owned(),
        },
    }
}

/// A plugin's MCP server is named `plugin_<plugin>_<server>`: it reads as the server's name, and
/// as `<plugin> <server>` when the two differ (`plugin_atlas_atlas` is "atlas").
fn server_label(server: &str) -> String {
    let Some(rest) = server.strip_prefix("plugin_").filter(|r| !r.is_empty()) else { return server.to_owned() };
    // The plugin's own name is repeated as the server's when a plugin ships one server.
    let half = rest.len() / 2;
    if rest.len() % 2 == 1 && rest.as_bytes()[half] == b'_' && rest[..half] == rest[half + 1..] {
        return rest[..half].to_owned();
    }
    match rest.split_once('_') {
        Some((plugin, inner)) if !plugin.is_empty() && !inner.is_empty() => format!("{plugin} {inner}"),
        _ => rest.to_owned(),
    }
}

/// What a call's input says, in words: an MCP call's detail is its JSON input
/// (`{"command":"cargo test","timeout":600}`), as is a Pi call's in transcripts older Loom builds
/// wrote; the row shows the one argument that names the work (`cargo test`). Detail that is not a
/// JSON object is returned as it is.
pub fn input_summary(tool: &str, detail: &str) -> String {
    // An edit's or write's detail carries its line counts after the path (`path · +12 −3`).
    let detail = if matches!(ToolKind::of(tool), ToolKind::Edit | ToolKind::Write) { split_stats(detail).0 } else { detail };
    const KEYS: &[&str] = &["command", "cmd", "query", "q", "pattern", "prompt", "url", "path", "file_path", "file", "text", "message", "title", "name", "app", "id"];
    // Only an MCP call's detail is JSON by design; any other tool's is JSON only when it came
    // from a stored older transcript, which always starts with `{`.
    if !tool.starts_with("mcp__") && !detail.trim_start().starts_with('{') {
        return detail.to_owned();
    }
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(detail.trim()) else { return detail.to_owned() };
    let scalar = |v: &Value| match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Null | Value::String(_) | Value::Array(_) | Value::Object(_) => None,
    };
    if let Some(v) = KEYS.iter().find_map(|k| map.get(*k).and_then(scalar)) {
        return v;
    }
    // No telling key: the first few plain values, named; with none, the input as the CLI gave it.
    let mut entries: Vec<(&String, &Value)> = map.iter().collect();
    entries.sort_by_key(|(k, _)| *k);
    let parts: Vec<String> = entries.into_iter().filter_map(|(k, v)| scalar(v).map(|s| format!("{k} {s}"))).take(3).collect();
    if parts.is_empty() { detail.to_owned() } else { parts.join(", ") }
}

/// Lines an edit or a write added and removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Diff {
    pub added: usize,
    pub removed: usize,
}

impl Diff {
    /// `+12 −3` (a true minus sign, as the permission card writes it); a side that is zero is
    /// left out (`+48` for a new file), unless both are.
    pub fn words(&self) -> String {
        match (self.added, self.removed) {
            (a, 0) if a > 0 => format!("+{a}"),
            (0, r) if r > 0 => format!("−{r}"),
            (a, r) => format!("+{a} −{r}"),
        }
    }

    /// The stored form, both sides always: `+12 −3`.
    fn stored(&self) -> String {
        format!("+{} −{}", self.added, self.removed)
    }

    fn parse(s: &str) -> Option<Diff> {
        let (a, r) = s.strip_prefix('+')?.split_once(" −")?;
        Some(Diff { added: a.parse().ok()?, removed: r.parse().ok()? })
    }
}

impl std::ops::Add for Diff {
    type Output = Diff;
    fn add(self, o: Diff) -> Diff {
        Diff { added: self.added + o.added, removed: self.removed + o.removed }
    }
}

/// The lines an edit or write call's input changes. A write adds its content's lines. An edit's
/// old and new text first lose the lines they share at the start and the end, so a one-line change
/// inside a ten-line block reads `+1 −1`. Reads Claude's and Pi's argument names, one edit or an
/// `edits` list, and an `apply_patch` patch. `None` for other tools or input with no text.
pub fn edit_stats(tool: &str, input: &Value) -> Option<Diff> {
    let field = |v: &Value, keys: &[&str]| keys.iter().find_map(|k| v.get(*k).and_then(Value::as_str)).map(str::to_owned);
    match ToolKind::of(tool) {
        ToolKind::Write => return field(input, &["content", "file_text"]).map(|c| Diff { added: c.lines().count(), removed: 0 }),
        ToolKind::Edit => {}
        ToolKind::Run
        | ToolKind::Read
        | ToolKind::Search
        | ToolKind::List
        | ToolKind::Fetch
        | ToolKind::WebSearch
        | ToolKind::Agent
        | ToolKind::Todo
        | ToolKind::Ask
        | ToolKind::Other => return None,
    }
    if let Some(patch) = field(input, &["patch", "input"]) {
        let lines = patch.lines().filter(|l| !l.starts_with("+++") && !l.starts_with("---"));
        let (added, removed) = lines.fold((0, 0), |(a, r), l| (a + l.starts_with('+') as usize, r + l.starts_with('-') as usize));
        return Some(Diff { added, removed });
    }
    let one = |e: &Value| {
        let (old, new) = (field(e, &["old_string", "oldText", "old"]), field(e, &["new_string", "newText", "new", "new_source"]));
        (old.is_some() || new.is_some()).then(|| line_diff(old.as_deref().unwrap_or(""), new.as_deref().unwrap_or("")))
    };
    match input.get("edits").and_then(Value::as_array) {
        Some(edits) => edits.iter().filter_map(one).reduce(|a, b| a + b),
        None => one(input),
    }
}

/// Added and removed lines between two texts, after their shared first and last lines.
fn line_diff(old: &str, new: &str) -> Diff {
    let (o, n): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let head = o.iter().zip(&n).take_while(|(a, b)| a == b).count();
    let tail = o[head..].iter().rev().zip(n[head..].iter().rev()).take_while(|(a, b)| a == b).count();
    Diff { added: n.len() - head - tail, removed: o.len() - head - tail }
}

/// A tool row's detail with an edit's line counts after it: `path · +12 −3`.
pub fn with_stats(detail: &str, diff: Option<Diff>) -> String {
    match diff {
        Some(d) if !detail.is_empty() => format!("{detail} · {}", d.stored()),
        _ => detail.to_owned(),
    }
}

/// A tool row's detail without the line counts [`with_stats`] put after it, and those counts.
pub fn split_stats(detail: &str) -> (&str, Option<Diff>) {
    match detail.rsplit_once(" · ").and_then(|(head, tail)| Some((head, Diff::parse(tail)?))) {
        Some((head, d)) => (head, Some(d)),
        None => (detail, None),
    }
}

/// How a sentence's object is cut when it does not fit: a path in the middle (its file name is
/// what differs), anything else at the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum ObjectKind {
    /// No object: "Updated the task list".
    None,
    Path,
    Command,
    Text,
    /// A tool's own name (an MCP tool and its server).
    Tool,
}

/// How a result tag is coloured. The words always say the same thing on their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum Tone {
    Quiet,
    Success,
    Warning,
    Danger,
    Accent,
}

/// A call's result, in words: `+12 −3`, `4 of 12 failed`, `failed (exit 1)`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Tag {
    Diff(Diff),
    Tests(crate::logstream::TestCounts),
    /// The call failed; the words say how when its output does.
    Failed(String),
    Interrupted,
    Running,
}

impl Tag {
    pub fn words(&self) -> String {
        match self {
            Tag::Diff(d) => d.words(),
            Tag::Tests(t) if t.failed > 0 => format!("{} of {} failed", t.failed, t.total()),
            Tag::Tests(t) => format!("{} of {} passed", t.passed, t.total()),
            Tag::Failed(w) => w.clone(),
            Tag::Interrupted => "interrupted".into(),
            Tag::Running => "running".into(),
        }
    }

    pub fn tone(&self) -> Tone {
        match self {
            Tag::Diff(_) => Tone::Quiet,
            Tag::Tests(t) if t.failed > 0 => Tone::Danger,
            Tag::Tests(_) => Tone::Success,
            Tag::Failed(_) => Tone::Danger,
            Tag::Interrupted => Tone::Warning,
            Tag::Running => Tone::Accent,
        }
    }

    /// A failure the words name: failed tests or a failed call.
    #[cfg(test)]
    pub fn is_failure(&self) -> bool {
        self.tone() == Tone::Danger
    }
}

/// One tool call as a sentence: verb, object, result. "Edited view/thread.rs +12 −3",
/// "Ran cargo test 4 of 12 failed". Pure: built from what the transcript keeps.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Sentence {
    /// What kind of tool made the call.
    pub tool: ToolKind,
    /// The verb once the call has ended: "Edited".
    pub verb: &'static str,
    /// The verb while it runs: "Editing".
    pub doing: &'static str,
    /// What the call worked on, as the CLI reported it (the view shortens paths).
    pub object: String,
    pub kind: ObjectKind,
    /// Words after the object: an MCP call's argument.
    pub note: String,
    /// What the call produced, when the transcript says: line counts or test counts.
    pub result: Option<Tag>,
    /// How the call failed, when its output says: "failed (exit 1)", "timed out".
    pub failure: Option<String>,
}

impl Sentence {
    /// The verb for a call in `status`.
    pub fn verb_for(&self, status: ToolStatus) -> &'static str {
        if status == ToolStatus::Running { self.doing } else { self.verb }
    }

    /// The result tag for a call in `status`. A failed call always gets a worded tag: its failed
    /// tests when it ran some, else how it failed. Line counts show only for a call that worked.
    pub fn tag(&self, status: ToolStatus) -> Option<Tag> {
        match status {
            ToolStatus::Running => Some(Tag::Running),
            ToolStatus::Interrupted => Some(Tag::Interrupted),
            ToolStatus::Error => match &self.result {
                Some(t @ Tag::Tests(c)) if c.failed > 0 => Some(t.clone()),
                _ => Some(Tag::Failed(self.failure.clone().unwrap_or_else(|| "failed".into()))),
            },
            ToolStatus::Ok => self.result.clone(),
        }
    }

    /// The whole sentence as plain words, with `object` as shown: also the row's accessible label.
    pub fn line(&self, status: ToolStatus, object: &str) -> String {
        let mut out = self.verb_for(status).to_owned();
        for part in [object, self.note.as_str()] {
            if !part.is_empty() {
                out.push(' ');
                out.push_str(part);
            }
        }
        if let Some(t) = self.tag(status) {
            out.push_str(", ");
            out.push_str(&t.words());
        }
        out
    }
}

/// A tool call as a sentence, from its tool name, its stored detail and its output (`text`).
/// Line counts come from the detail (`path · +12 −3`, or an older transcript's JSON input); test
/// counts and the failure's words from the output.
pub fn sentence(tool: &str, detail: &str, text: &str) -> Sentence {
    let object = input_summary(tool, detail).trim().to_owned();
    let tool_kind = ToolKind::of(tool);
    let mut s = Sentence { tool: tool_kind, verb: "Used", doing: "Using", object, kind: ObjectKind::Text, note: String::new(), result: None, failure: None };
    let json = || serde_json::from_str::<Value>(detail.trim()).ok().filter(Value::is_object);
    let (verb, doing, kind) = match tool_kind {
        ToolKind::Run => {
            s.result = crate::logstream::test_counts(text).map(Tag::Tests);
            s.failure = failure_words(text);
            s.object = command_object(&s.object);
            ("Ran", "Running", ObjectKind::Command)
        }
        ToolKind::Read => ("Read", "Reading", ObjectKind::Path),
        ToolKind::List => ("Listed", "Listing", ObjectKind::Path),
        ToolKind::Search => ("Searched for", "Searching for", ObjectKind::Text),
        ToolKind::Fetch => {
            s.object = s.object.trim_start_matches("https://").trim_start_matches("http://").to_owned();
            ("Fetched", "Fetching", ObjectKind::Text)
        }
        ToolKind::WebSearch => ("Searched the web for", "Searching the web for", ObjectKind::Text),
        ToolKind::Agent => ("Delegated", "Delegating", ObjectKind::Text),
        ToolKind::Todo => {
            s.object.clear();
            ("Updated the task list", "Updating the task list", ObjectKind::None)
        }
        ToolKind::Ask => {
            let q = json().and_then(|v| v.get("questions").map(crate::questions::parse)).and_then(|qs| qs.into_iter().next()).map(|q| q.question);
            s.object = q.unwrap_or_default();
            ("Asked", "Asking", ObjectKind::Text)
        }
        ToolKind::Write | ToolKind::Edit => {
            s.result = split_stats(detail).1.or_else(|| json().and_then(|v| edit_stats(tool, &v))).map(Tag::Diff);
            if tool_kind == ToolKind::Write { ("Wrote", "Writing", ObjectKind::Path) } else { ("Edited", "Editing", ObjectKind::Path) }
        }
        ToolKind::Other => {
            // Any other tool names itself; its input, when it says something, follows.
            s.note = if s.object == detail.trim() && s.object.starts_with('{') { String::new() } else { std::mem::take(&mut s.object) };
            s.object = tool_label(tool);
            ("Used", "Using", ObjectKind::Tool)
        }
    };
    (s.verb, s.doing, s.kind) = (verb, doing, kind);
    if s.object.is_empty() && kind != ObjectKind::Tool {
        s.kind = ObjectKind::None;
    }
    s
}

/// A command as a sentence's object: its first line, without the `cd <dir> &&` that only picks
/// where it runs.
fn command_object(cmd: &str) -> String {
    let mut c = cmd.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    while let Some(rest) = c.strip_prefix("cd ")
        && let Some((_, after)) = rest.split_once("&&")
    {
        c = after.trim_start();
    }
    c.to_owned()
}

/// How a command failed, when its output's end says: Pi's `Command exited with code 1`, Claude's
/// `Exit code 1`, a timeout.
fn failure_words(text: &str) -> Option<String> {
    let tail: Vec<&str> = text.lines().rev().map(str::trim).filter(|l| !l.is_empty()).take(3).collect();
    let first = text.lines().map(str::trim).find(|l| !l.is_empty());
    for l in tail.iter().copied().chain(first) {
        let low = l.to_ascii_lowercase();
        if low.contains("timed out") {
            return Some("timed out".into());
        }
        let code = low.strip_prefix("command exited with code ").or_else(|| low.strip_prefix("exit code "));
        if let Some(n) = code.and_then(|c| c.trim().parse::<i32>().ok()) {
            return Some(format!("failed (exit {n})"));
        }
    }
    None
}

/// The target path or argument carried by a permission card's `detail` (taking the last non-empty
/// line when a description precedes it, and stripping any ` · …` size/diff suffix).
fn detail_target(detail: &str) -> Option<&str> {
    let line = detail.lines().rev().map(str::trim).find(|l| !l.is_empty())?;
    let head = line.split(" · ").next().unwrap_or(line).trim();
    (!head.is_empty()).then_some(head)
}

/// Verb-specific heading for a tool permission card: `"Run command?"`, `"Write notes/spec.md?"`,
/// `"Edit src/theme.rs?"`, or `"Allow <tool>?"` for MCP and other tools.
pub fn permission_heading(tool: &str, detail: &str) -> String {
    match ToolKind::of(tool) {
        ToolKind::Run => "Run command?".into(),
        ToolKind::Write => detail_target(detail).map(|p| format!("Write {}?", short_path(p))).unwrap_or_else(|| "Write file?".into()),
        ToolKind::Edit => detail_target(detail).map(|p| format!("Edit {}?", short_path(p))).unwrap_or_else(|| "Edit file?".into()),
        ToolKind::Read => detail_target(detail).map(|p| format!("Read {}?", short_path(p))).unwrap_or_else(|| "Read file?".into()),
        ToolKind::Fetch => "Fetch web page?".into(),
        ToolKind::WebSearch => "Search the web?".into(),
        ToolKind::Search | ToolKind::List | ToolKind::Agent | ToolKind::Todo | ToolKind::Ask | ToolKind::Other => {
            format!("Allow {}?", tool_label(tool))
        }
    }
}

pub fn permission_phrase(tool: &str) -> String {
    format!("waiting for permission to use {}", tool_label(tool))
}

/// What part of the work a tool call belongs to, for the muted group labels between transcript
/// entries ("Exploring", "Editing", "Testing"). Derived from the call alone, so it never changes
/// once the call is recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Phase {
    Exploring,
    Editing,
    Testing,
}

impl Phase {
    pub fn words(self) -> &'static str {
        match self {
            Phase::Exploring => "Exploring",
            Phase::Editing => "Editing",
            Phase::Testing => "Testing",
        }
    }
}

/// The phase of one tool call, from its tool name and stored detail: reads and searches explore,
/// edits and writes edit, builds, checks and test runs test. A command that only looks (`ls`,
/// `rg`, `git diff`) explores. Anything else (a commit, a task list, an MCP call) has no phase
/// and keeps the one before it. Cheap enough to run for every run on every frame.
pub fn phase(tool: &str, detail: &str) -> Option<Phase> {
    match ToolKind::of(tool) {
        ToolKind::Read | ToolKind::List | ToolKind::Search | ToolKind::Fetch | ToolKind::WebSearch => Some(Phase::Exploring),
        ToolKind::Run => command_phase(&command_object(detail)),
        ToolKind::Write | ToolKind::Edit => Some(Phase::Editing),
        ToolKind::Agent | ToolKind::Todo | ToolKind::Ask | ToolKind::Other => None,
    }
}

/// A command's phase from its first program and subcommand (past `VAR=value` and `cd … &&`).
fn command_phase(cmd: &str) -> Option<Phase> {
    let first = cmd.split(['|', ';']).next().unwrap_or("").split("&&").next().unwrap_or("");
    let mut words = first.split_whitespace().skip_while(|w| w.contains('=') && !w.starts_with('-'));
    let prog = words.next()?.rsplit('/').next().unwrap_or("");
    let sub = words.find(|w| !w.starts_with('-')).unwrap_or("");
    const TESTERS: [&str; 7] = ["pytest", "jest", "vitest", "nextest", "xcodebuild", "ctest", "tox"];
    const CHECKS: [&str; 9] = ["test", "build", "check", "clippy", "gate", "checks", "nextest", "lint", "tsc"];
    const LOOKS: [&str; 15] = ["ls", "cat", "sed", "head", "tail", "rg", "grep", "find", "fd", "wc", "tree", "less", "bat", "file", "stat"];
    match prog {
        p if TESTERS.contains(&p) => Some(Phase::Testing),
        "cargo" | "npm" | "pnpm" | "yarn" | "bun" | "go" | "swift" | "make" | "agent-cli" | "just" if CHECKS.contains(&sub) => Some(Phase::Testing),
        p if LOOKS.contains(&p) => Some(Phase::Exploring),
        "git" if matches!(sub, "log" | "diff" | "show" | "status" | "grep" | "blame" | "ls-files") => Some(Phase::Exploring),
        _ => None,
    }
}

/// A run of tool calls' phase: the first call that has one. A run only ever grows at its end, so
/// its phase (and the label over it) never changes once shown.
pub fn run_phase<'a>(calls: impl IntoIterator<Item = (&'a str, &'a str)>) -> Option<Phase> {
    calls.into_iter().find_map(|(tool, detail)| phase(tool, detail))
}

/// A group label on the activity rail: the task-list step that was running when a run started
/// (`TranscriptItem::step`), or else the run's phase.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Label<'a> {
    Step(&'a str),
    Phase(Phase),
}

impl<'a> Label<'a> {
    pub fn words(self) -> &'a str {
        match self {
            Label::Step(s) => s,
            Label::Phase(p) => p.words(),
        }
    }
}

/// A run's label: the step its first call carries, or else its phase ([`run_phase`]). Both are
/// fixed once the run's first call is recorded, so the label never changes once shown.
pub fn run_label<'a, 'b>(step: &'a str, calls: impl IntoIterator<Item = (&'b str, &'b str)>) -> Option<Label<'a>> {
    match step.trim() {
        "" => run_phase(calls).map(Label::Phase),
        s => Some(Label::Step(s)),
    }
}

/// Which entries of one turn get a group label: an entry whose label differs from the last label
/// seen before it. Entries without one (prose, cards) never get a label and keep the last. An
/// entry's result depends only on the entries before it, so a growing turn never moves a label.
pub fn group_labels<T: Copy + PartialEq>(labels: &[Option<T>]) -> Vec<Option<T>> {
    let mut last = None;
    labels
        .iter()
        .map(|l| match l {
            Some(l) if last != Some(*l) => {
                last = Some(*l);
                Some(*l)
            }
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mcp_tools_read_as_tool_and_server() {
        assert_eq!(tool_label("mcp__xcode__BuildProject"), "BuildProject (xcode)");
        assert_eq!(tool_label("mcp__code-search__search_code"), "search_code (code-search)");
        assert_eq!(tool_label("mcp__plugin_atlas_atlas__take_screenshot"), "take_screenshot (atlas)");
        assert_eq!(tool_label("mcp__plugin_helpers_echo__say"), "say (helpers echo)");
        assert_eq!(tool_label("Bash"), "Bash");
        assert_eq!(tool_label("bash"), "Bash");
        assert_eq!(tool_label("edit"), "Edit");
        assert_eq!(tool_label("write"), "Write");
        assert_eq!(tool_label("read"), "Read");
        assert_eq!(tool_label("grep"), "Grep");
        assert_eq!(tool_label("find"), "Find");
        assert_eq!(tool_label("ls"), "LS");
        assert_eq!(tool_label("custom"), "custom");
        assert_eq!(tool_label("mcp__"), "mcp__");
    }

    #[test]
    fn tool_events_become_specific_phrases() {
        assert_eq!(tool_phrase("Bash", &json!({"command": "cargo test\n--all"})), "running cargo test");
        assert_eq!(tool_phrase("Edit", &json!({"file_path": "/Users/x/wt/src/main.rs"})), "editing src/main.rs");
        assert_eq!(tool_phrase("Read", &json!({"file_path": "README.md"})), "reading README.md");
        assert_eq!(tool_phrase("Grep", &json!({"pattern": "fn main"})), "searching for fn main");
        assert_eq!(tool_phrase("WebFetch", &json!({"url": "https://example.com/a"})), "fetching example.com/a");
        assert_eq!(tool_phrase("Custom", &json!({})), "using Custom");
        assert_eq!(tool_phrase("Bash", &json!({})), "running a command");
        assert!(tool_phrase("Bash", &json!({"command": "x".repeat(400)})).chars().count() <= 8 + 48);
    }

    #[test]
    fn pi_tool_events_read_like_claude_ones() {
        assert_eq!(tool_phrase("bash", &json!({"command": "cd /w && git log -1\nx", "timeout": 60})), "running cd /w && git log -1");
        assert_eq!(tool_phrase("read", &json!({"path": "/Users/x/wt/src/main.rs", "offset": 10})), "reading src/main.rs");
        assert_eq!(tool_phrase("write", &json!({"path": "/a/docs/c.md", "content": "# Big\nbody"})), "editing docs/c.md");
        assert_eq!(tool_phrase("edit", &json!({"path": "/a/b.rs", "oldText": "x", "newText": "y"})), "editing a/b.rs");
        assert_eq!(tool_phrase("grep", &json!({"pattern": "fn main", "path": "src"})), "searching for fn main");
        assert_eq!(tool_phrase("find", &json!({"pattern": "*.rs"})), "searching for *.rs");
        assert_eq!(tool_phrase("ls", &json!({"path": "/w/crates/loom-core"})), "listing crates/loom-core");
        assert_eq!(tool_phrase("ls", &json!({})), "listing the files");
        assert_eq!(tool_phrase("read", &json!({})), "reading a file");
        assert_eq!(tool_phrase("BASH", &json!({"cmd": "make"})), "running make");
        // An unknown lower-case tool keeps its own name, and an MCP tool still reads as tool and server.
        assert_eq!(tool_phrase("custom", &json!({})), "using custom");
        assert_eq!(tool_phrase("mcp__rex__run", &json!({"command": "ls"})), "using run (rex)");
    }

    #[test]
    fn every_tool_name_keeps_its_kind_rank_and_verb() {
        use ToolKind::*;
        let table: [(&[&str], ToolKind, u8, &str); 12] = [
            (&["bash", "shell", "exec", "run"], Run, 1, "Ran"),
            (&["read", "view", "cat"], Read, 4, "Read"),
            (&["write", "create"], Write, 0, "Wrote"),
            (&["edit", "multiedit", "notebookedit", "str_replace", "apply_patch", "patch"], Edit, 0, "Edited"),
            (&["grep", "glob", "find", "search"], Search, 4, "Searched for"),
            (&["ls"], List, 4, "Listed"),
            (&["webfetch", "fetch"], Fetch, 3, "Fetched"),
            (&["websearch"], WebSearch, 3, "Searched the web for"),
            (&["task", "agent"], Agent, 2, "Delegated"),
            (&["todowrite", "todoread", "todo", "taskcreate", "taskupdate"], Todo, 5, "Updated the task list"),
            (&["askuserquestion"], Ask, 2, "Asked"),
            (&["skill", "subagent", "mcp__rex__run", "notebookread", ""], Other, 2, "Used"),
        ];
        for (names, kind, rank, verb) in table {
            for name in names {
                for name in [name.to_string(), name.to_ascii_uppercase()] {
                    assert_eq!((ToolKind::of(&name), ToolKind::of(&name).rank(), sentence(&name, "x", "").verb), (kind, rank, verb), "{name}");
                }
            }
        }
    }

    #[test]
    fn paths_are_shortened_to_two_components() {
        assert_eq!(short_path("/a/b/c/d.rs"), "c/d.rs");
        assert_eq!(short_path("d.rs"), "d.rs");
        assert_eq!(short_path("/d.rs"), "d.rs");
        assert_eq!(short_path("dir/"), "dir");
    }

    #[test]
    fn edit_stats_count_changed_lines() {
        let d = |added, removed| Some(Diff { added, removed });
        assert_eq!(edit_stats("write", &json!({"path": "/a.md", "content": "# A\nb\nc\n"})), d(3, 0));
        // Shared first and last lines are not changes.
        assert_eq!(edit_stats("Edit", &json!({"file_path": "/a.rs", "old_string": "a\nb\nc", "new_string": "a\nB\nB2\nc"})), d(2, 1));
        assert_eq!(edit_stats("edit", &json!({"path": "/a.rs", "oldText": "x", "newText": ""})), d(0, 1));
        assert_eq!(edit_stats("edit", &json!({"path": "/a.rs", "edits": [{"oldText": "a", "newText": "b"}, {"oldText": "c", "newText": "d\ne"}]})), d(3, 2));
        assert_eq!(edit_stats("MultiEdit", &json!({"edits": [{"old_string": "a", "new_string": "a\nb"}]})), d(1, 0));
        assert_eq!(edit_stats("apply_patch", &json!({"input": "--- a/x\n+++ b/x\n@@\n-old\n+new\n+more\n ctx"})), d(2, 1));
        assert_eq!(edit_stats("Edit", &json!({"file_path": "/a.rs"})), None);
        assert_eq!(edit_stats("Read", &json!({"content": "x"})), None);
    }

    #[test]
    fn stats_ride_after_the_path_and_come_off_again() {
        let detail = with_stats("/w/src/a.rs", Some(Diff { added: 12, removed: 3 }));
        assert_eq!(detail, "/w/src/a.rs · +12 −3");
        assert_eq!(split_stats(&detail), ("/w/src/a.rs", Some(Diff { added: 12, removed: 3 })));
        assert_eq!(input_summary("edit", &detail), "/w/src/a.rs");
        assert_eq!(split_stats("/w/a · b.rs"), ("/w/a · b.rs", None));
        assert_eq!(with_stats("", Some(Diff::default())), "");
        // Shown, a zero side is left out; stored, both sides stay so the detail parses back.
        assert_eq!(with_stats("/a.md", Some(Diff { added: 48, removed: 0 })), "/a.md · +48 −0");
        assert_eq!((Diff { added: 48, removed: 0 }.words(), Diff { added: 0, removed: 3 }.words(), Diff::default().words()), ("+48".into(), "−3".into(), "+0 −0".into()));
        // Only an edit's or write's detail loses a tail that looks like counts.
        assert_eq!(input_summary("Bash", "echo x · +1 −1"), "echo x · +1 −1");
    }

    fn status_of(word: &str) -> ToolStatus {
        serde_json::from_value(serde_json::json!(word)).unwrap()
    }

    #[test]
    fn tool_calls_read_as_sentences() {
        let line = |tool: &str, detail: &str, text: &str, status: &str| {
            let s = sentence(tool, detail, text);
            s.line(status_of(status), &s.object)
        };
        assert_eq!(line("Edit", "view/thread.rs · +12 −3", "", "ok"), "Edited view/thread.rs, +12 −3");
        assert_eq!(line("edit", "view/thread.rs", "", "running"), "Editing view/thread.rs, running");
        assert_eq!(line("Read", "/w/a.rs", "", "ok"), "Read /w/a.rs");
        assert_eq!(line("Grep", "fn main", "", "ok"), "Searched for fn main");
        assert_eq!(line("ls", "/w/crates", "", "ok"), "Listed /w/crates");
        assert_eq!(line("WebFetch", "https://example.com/a", "", "ok"), "Fetched example.com/a");
        assert_eq!(line("WebSearch", "rust", "", "ok"), "Searched the web for rust");
        assert_eq!(line("Task", "Explore the store", "", "ok"), "Delegated Explore the store");
        assert_eq!(line("TodoWrite", "", "", "ok"), "Updated the task list");
        assert_eq!(line("mcp__rex__run", r#"{"command":"cargo test","timeout":600}"#, "", "ok"), "Used run (rex) cargo test");
        assert_eq!(line("mcp__xcode__List", "{}", "", "ok"), "Used List (xcode)");
        assert_eq!(line("Skill", "", "", "ok"), "Used Skill");
        assert_eq!(sentence("TodoWrite", "", "").kind, ObjectKind::None);
        assert_eq!(sentence("Read", "/a", "").kind, ObjectKind::Path);
    }

    #[test]
    fn commands_drop_their_cd_and_carry_test_counts() {
        let s = sentence("Bash", "cd \"/w t\" && cd crates && cargo test -p loom-core\n--all", "test result: FAILED. 8 passed; 4 failed; 0 ignored\nCommand exited with code 101");
        assert_eq!((s.object.as_str(), s.kind), ("cargo test -p loom-core", ObjectKind::Command));
        assert_eq!(s.line(ToolStatus::Error, &s.object), "Ran cargo test -p loom-core, 4 of 12 failed");
        let ok = sentence("bash", "cargo test", "test result: ok. 12 passed; 0 failed");
        assert_eq!(ok.tag(ToolStatus::Ok).map(|t| (t.words(), t.tone())), Some(("12 of 12 passed".into(), Tone::Success)));
        // A failed command with no test counts says how it failed, in words.
        assert_eq!(sentence("bash", "make", "error: x\nCommand exited with code 2").tag(ToolStatus::Error), Some(Tag::Failed("failed (exit 2)".into())));
        assert_eq!(sentence("Bash", "make", "Exit code 1\nerror: x").tag(ToolStatus::Error), Some(Tag::Failed("failed (exit 1)".into())));
        assert_eq!(sentence("bash", "sleep 99", "Command timed out after 60 seconds").tag(ToolStatus::Error), Some(Tag::Failed("timed out".into())));
        assert_eq!(sentence("bash", "false", "").tag(ToolStatus::Error), Some(Tag::Failed("failed".into())));
        assert_eq!(sentence("bash", "sleep 9", "").tag(ToolStatus::Interrupted), Some(Tag::Interrupted));
        // Every failure tag is worded and Danger; a pass or a diff is not a failure.
        assert!(Tag::Failed("failed".into()).is_failure() && !Tag::Diff(Diff::default()).is_failure());
    }

    #[test]
    fn a_failed_edit_shows_no_line_counts() {
        let s = sentence("Edit", "/a.rs · +2 −1", "String not found");
        assert_eq!(s.tag(ToolStatus::Ok), Some(Tag::Diff(Diff { added: 2, removed: 1 })));
        assert_eq!(s.tag(ToolStatus::Error), Some(Tag::Failed("failed".into())));
        assert_eq!(s.object, "/a.rs");
    }

    #[test]
    fn older_json_details_still_give_line_counts() {
        let s = sentence("write", r##"{"content":"# Todos\nbody","path":"/w/b.md"}"##, "");
        assert_eq!((s.verb, s.object.as_str(), s.result.clone()), ("Wrote", "/w/b.md", Some(Tag::Diff(Diff { added: 2, removed: 0 }))));
        let s = sentence("edit", r#"{"path":"/w/a.rs","oldText":"a","newText":"b"}"#, "");
        assert_eq!(s.line(ToolStatus::Ok, "a.rs"), "Edited a.rs, +1 −1");
    }

    #[test]
    fn tool_calls_fall_into_phases() {
        let p = phase;
        assert_eq!(p("Read", "/w/a.rs"), Some(Phase::Exploring));
        assert_eq!(p("grep", "fn main"), Some(Phase::Exploring));
        assert_eq!(p("WebSearch", "rust"), Some(Phase::Exploring));
        assert_eq!(p("Edit", "/w/a.rs · +2 −1"), Some(Phase::Editing));
        assert_eq!(p("write", "/w/b.md"), Some(Phase::Editing));
        assert_eq!(p("apply_patch", ""), Some(Phase::Editing));
        assert_eq!(p("Bash", "cd \"/w t\" && cargo test -p loom-core"), Some(Phase::Testing));
        assert_eq!(p("bash", "RUSTC_WRAPPER= cargo clippy --all"), Some(Phase::Testing));
        assert_eq!(p("bash", "./bin/agent-cli gate --changed"), Some(Phase::Testing));
        assert_eq!(p("bash", "pytest -x tests"), Some(Phase::Testing));
        assert_eq!(p("bash", "sed -n 1,40p src/a.rs | head"), Some(Phase::Exploring));
        assert_eq!(p("bash", "git diff --stat"), Some(Phase::Exploring));
        // A commit, a task list or an MCP call has no phase of its own.
        assert_eq!(p("bash", "git commit -m x"), None);
        assert_eq!(p("bash", "cargo run --bin x"), None);
        assert_eq!(p("TodoWrite", ""), None);
        assert_eq!(p("mcp__rex__run", "{}"), None);
        assert_eq!(p("bash", ""), None);
    }

    #[test]
    fn a_run_takes_its_first_phase_and_labels_mark_changes() {
        let run = [("TodoWrite", ""), ("Read", "/a.rs"), ("Edit", "/a.rs")];
        assert_eq!(run_phase(run), Some(Phase::Exploring));
        assert_eq!(run_phase([("TodoWrite", "")]), None);
        use Phase::*;
        let labels = group_labels(&[Some(Exploring), None, Some(Exploring), Some(Editing), None, Some(Testing), Some(Editing)]);
        assert_eq!(labels, vec![Some(Exploring), None, None, Some(Editing), None, Some(Testing), Some(Editing)]);
        assert_eq!(group_labels::<Phase>(&[None, None]), vec![None, None]);
        assert_eq!(Testing.words(), "Testing");
    }

    #[test]
    fn a_running_step_labels_its_runs_before_the_phase() {
        use Label::*;
        // The step a run's first call carries wins; without one, the calls' phase.
        assert_eq!(run_label("Reading the rail code", [("Edit", "/a.rs")]), Some(Step("Reading the rail code")));
        assert_eq!(run_label("  ", [("Edit", "/a.rs")]), Some(Phase(super::Phase::Editing)));
        assert_eq!(run_label("", [("mcp__rex__run", "{}")]), None);
        assert_eq!(Step("Running the gate").words(), "Running the gate");
        assert_eq!(Phase(super::Phase::Testing).words(), "Testing");
        // A turn that starts on phases and then writes a task list: the earlier labels stay put,
        // a step repeats no label until the work moves on, and a run after the list ends falls
        // back to its phase.
        let ex = Some(Phase(super::Phase::Exploring));
        let (a, b) = (Some(Step("Reading the code")), Some(Step("Adding the label")));
        let labels = group_labels(&[ex, None, a, a, None, b, ex, b]);
        assert_eq!(labels, vec![ex, None, a, None, None, b, ex, b]);
        // Labels depend only on what came before: a longer turn never changes a shown one.
        let turn = [ex, a, None, b, b, ex];
        for n in 1..turn.len() {
            assert_eq!(group_labels(&turn[..n]), group_labels(&turn)[..n]);
        }
    }

    #[test]
    fn permission_headings_are_verb_specific_and_readable() {
        assert_eq!(permission_heading("Bash", "cargo test"), "Run command?");
        assert_eq!(permission_heading("bash", "pnpm add -D foo"), "Run command?");
        assert_eq!(permission_heading("Write", "/Users/you/notes/apple-pay.md · 24 lines"), "Write notes/apple-pay.md?");
        assert_eq!(permission_heading("write", ""), "Write file?");
        assert_eq!(permission_heading("Edit", "/w/src/theme.rs · −3 +12 lines"), "Edit src/theme.rs?");
        assert_eq!(permission_heading("MultiEdit", "/w/src/app.rs · 2 edits (−1 +4 lines)"), "Edit src/app.rs?");
        assert_eq!(permission_heading("Read", "/etc/hosts"), "Read etc/hosts?");
        assert_eq!(permission_heading("WebFetch", "https://example.com"), "Fetch web page?");
        assert_eq!(permission_heading("WebSearch", "rust"), "Search the web?");
        assert_eq!(permission_heading("mcp__xcode__BuildProject", "Build"), "Allow BuildProject (xcode)?");
    }
}
