//! The CLIs' own session stores, read-only (Q3 session import).
//!
//! - claude 2.1.326 keeps `<config dir>/projects/<cwd with every non-alphanumeric character as
//!   '-'>/<session id>.jsonl` (config dir: `CLAUDE_CONFIG_DIR`, else `~/.claude`). The lines are
//!   JSON: bookkeeping first (`session-owner`, `queue-operation`, `ai-title`, ...), then `user` /
//!   `assistant` records with `cwd`, `sessionId`, `timestamp`, `message`, `gitBranch`,
//!   `isSidechain`, and a `cost-state` line after each turn whose `totalCostUSD` is the session's
//!   cumulative cost. A `--resume` continues that counter (verified live on 2026-11-29: a second
//!   process reported $0.818 after a first one reported $0.366).
//! - pi 1.7.0 keeps `<agent dir>/sessions/--<cwd, leading '/' dropped, '/' '\' ':' as '-'>--/<timestamp>_<id>.jsonl`
//!   (agent dir: `PI_CODING_AGENT_DIR`, else `~/.pi/agent`). The first line is the header
//!   `{"type":"session","version":3,"id","timestamp","cwd"}`, then `message` entries. `pi --mode rpc
//!   --session <file>` continues the session in that same file and `get_session_stats` continues
//!   its cumulative cost (verified live on 2026-11-29).
//!
//! Nothing here writes, moves or deletes anything: Loom never changes a session record itself;
//! only the CLI does, when Loom resumes the session through it.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::BufRead;
use std::path::{Path, PathBuf};

/// Which on-disk format a store uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoreKind {
    Claude,
    Pi,
}

/// A provider's session store: where it is and whether the provider can resume from it.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionStore {
    pub kind: StoreKind,
    pub root: PathBuf,
    /// The provider continues a stored session through its own resume mechanism.
    pub resumes: bool,
}

/// One session found in a store, as the import list shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NativeSession {
    pub provider: String,
    pub id: String,
    pub file: PathBuf,
    pub cwd: PathBuf,
    /// The first thing the user asked, on one line, clipped.
    pub first_prompt: String,
    /// Unix seconds: when the record was last written.
    pub last_active: i64,
    #[serde(default)]
    pub branch: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EntryKind {
    User,
    Assistant,
    Tool,
}

/// One item of a stored conversation, in Loom's terms.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionEntry {
    pub kind: EntryKind,
    pub text: String,
    /// Tool name and call id (tools only).
    pub tool: String,
    pub tool_id: String,
    /// The tool's input in one short line (tools only).
    pub detail: String,
    pub is_error: bool,
    /// The tool call got a result in the record.
    pub finished: bool,
    pub ts: i64,
}

/// A whole stored session.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionRecord {
    pub id: String,
    pub cwd: PathBuf,
    pub title: Option<String>,
    pub entries: Vec<SessionEntry>,
    /// The cumulative cost the provider will report for this session when it continues it
    /// (claude: the last `cost-state`; pi: the sum of its assistant messages' costs). `None` when
    /// the record holds none.
    pub cost_total: Option<f64>,
    /// Lines that were not JSON (a torn write) and were skipped.
    pub skipped_lines: usize,
}

/// claude's folder name for a working directory.
pub fn claude_folder(cwd: &str) -> String {
    cwd.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// pi's folder name for a working directory.
pub fn pi_folder(cwd: &str) -> String {
    let trimmed = cwd.strip_prefix('/').or_else(|| cwd.strip_prefix('\\')).unwrap_or(cwd);
    format!("--{}--", trimmed.chars().map(|c| if matches!(c, '/' | '\\' | ':') { '-' } else { c }).collect::<String>())
}

/// `dir` is one of `dirs` or inside one of them (path components, not string prefixes).
pub fn within(dir: &Path, dirs: &[PathBuf]) -> bool {
    dirs.iter().any(|d| dir == d || dir.starts_with(d))
}

/// Default store roots, from the environment the CLIs themselves read.
pub fn default_root(kind: StoreKind) -> Option<PathBuf> {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let home = env("HOME");
    match kind {
        StoreKind::Claude => env("CLAUDE_CONFIG_DIR").or_else(|| home.map(|h| h.join(".claude"))),
        StoreKind::Pi => env("PI_CODING_AGENT_DIR").or_else(|| home.map(|h| h.join(".pi/agent"))),
    }
}

/// `2026-11-30T02:27:37.442Z` (or with an offset) → unix seconds.
pub fn parse_iso(s: &str) -> Option<i64> {
    let s = s.trim();
    let (date, rest) = s.split_once('T')?;
    let mut d = date.split('-').map(|p| p.parse::<i64>());
    let (y, m, day) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
    let time: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == ':' || *c == '.').collect();
    let mut t = time.split(':');
    let (hh, mm) = (t.next()?.parse::<i64>().ok()?, t.next()?.parse::<i64>().ok()?);
    let ss = t.next().and_then(|x| x.split('.').next()).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
    let tz = &rest[time.len()..];
    let offset = match tz.chars().next() {
        Some(sign @ ('+' | '-')) => {
            let digits: String = tz[1..].chars().filter(char::is_ascii_digit).collect();
            let (oh, om) = (digits.get(0..2)?.parse::<i64>().ok()?, digits.get(2..4).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0));
            let o = oh * 3600 + om * 60;
            if sign == '+' { o } else { -o }
        }
        _ => 0,
    };
    // Days from civil (Howard Hinnant).
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss - offset)
}

fn mtime(p: &Path) -> i64 {
    std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// One line, whitespace collapsed, at most `max` characters.
pub fn one_line(s: &str, max: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max { flat } else { flat.chars().take(max.saturating_sub(1)).collect::<String>() + "…" }
}

/// A compact rendering of a tool input for a transcript pill.
pub fn tool_detail(input: &Value) -> String {
    for k in ["command", "file_path", "path", "pattern", "url", "query", "description", "prompt"] {
        if let Some(v) = input.get(k).and_then(Value::as_str) {
            return one_line(v, 300);
        }
    }
    if input.is_null() || input.as_object().is_some_and(|o| o.is_empty()) { String::new() } else { one_line(&input.to_string(), 300) }
}

/// Text that the CLI writes as a user record but the user did not type (slash-command echoes,
/// local command output, interruption markers).
fn noise(text: &str) -> bool {
    let t = text.trim_start();
    t.is_empty() || t.starts_with("<command-") || t.starts_with("<local-command") || t.starts_with("Caveat: ") || t.starts_with("[Request interrupted")
}

/// Bounded line reader: stops after `max_lines` lines or `max_bytes` bytes, skips torn lines.
fn lines(path: &Path, max_lines: usize, max_bytes: u64) -> impl Iterator<Item = Value> {
    let file = std::fs::File::open(path).ok();
    let reader = file.map(|f| std::io::BufReader::new(std::io::Read::take(f, max_bytes)));
    reader.into_iter().flat_map(|r| r.lines()).take(max_lines).map_while(Result::ok).filter_map(|l| serde_json::from_str::<Value>(&l).ok())
}

/// The text a claude user record carries, when the user typed it (not a tool result).
fn claude_user_text(v: &Value) -> Option<String> {
    if v["isSidechain"] == true || v["isMeta"] == true {
        return None;
    }
    let text = match &v["message"]["content"] {
        Value::String(s) => s.clone(),
        Value::Array(parts) if !parts.iter().any(|p| p["type"] == "tool_result") => parts.iter().filter(|p| p["type"] == "text").filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => return None,
    };
    (!noise(&text)).then_some(text)
}

fn pi_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts.iter().filter(|p| p["type"] == "text").filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

const HEAD_LINES: usize = 4_000;
const HEAD_BYTES: u64 = 16 << 20;

impl SessionStore {
    pub fn provider(&self) -> &'static str {
        match self.kind {
            StoreKind::Claude => "claude",
            StoreKind::Pi => "pi",
        }
    }

    /// The sessions whose working directory is one of `dirs` or inside one, newest first.
    /// Unreadable, empty and torn files are skipped, never fatal.
    pub fn list(&self, dirs: &[PathBuf]) -> Vec<NativeSession> {
        let (base, prefixes): (PathBuf, Vec<String>) = match self.kind {
            StoreKind::Claude => (self.root.join("projects"), dirs.iter().map(|d| claude_folder(&d.to_string_lossy())).collect()),
            StoreKind::Pi => (self.root.join("sessions"), dirs.iter().map(|d| pi_folder(&d.to_string_lossy()).trim_end_matches('-').to_owned()).collect()),
        };
        let Ok(folders) = std::fs::read_dir(&base) else { return Vec::new() };
        let mut out = Vec::new();
        for folder in folders.flatten() {
            let name = folder.file_name().to_string_lossy().into_owned();
            // A cheap first cut on the folder name; the record's own cwd decides.
            let maybe = prefixes.iter().any(|p| name.starts_with(p.as_str()));
            if !maybe || !folder.path().is_dir() {
                continue;
            }
            let Ok(files) = std::fs::read_dir(folder.path()) else { continue };
            for f in files.flatten() {
                let path = f.path();
                if path.extension().is_none_or(|e| e != "jsonl") || !path.is_file() {
                    continue;
                }
                let found = match self.kind {
                    StoreKind::Claude => claude_head(&path),
                    StoreKind::Pi => pi_head(&path),
                };
                if let Some(s) = found.filter(|s| within(&s.cwd, dirs)) {
                    out.push(s);
                }
            }
        }
        out.sort_by(|a, b| b.last_active.cmp(&a.last_active).then_with(|| a.id.cmp(&b.id)));
        out
    }

    /// Read one session's whole record.
    pub fn read(&self, file: &Path) -> anyhow::Result<SessionRecord> {
        let text = std::fs::read_to_string(file).map_err(|e| anyhow::anyhow!("cannot read {}: {e}", file.display()))?;
        Ok(match self.kind {
            StoreKind::Claude => parse_claude(&text, file),
            StoreKind::Pi => parse_pi(&text),
        })
    }
}

fn claude_head(path: &Path) -> Option<NativeSession> {
    let id = path.file_stem()?.to_string_lossy().into_owned();
    let (mut cwd, mut prompt, mut branch) = (None::<String>, None::<String>, None::<String>);
    for v in lines(path, HEAD_LINES, HEAD_BYTES) {
        if v["isSidechain"] == true {
            continue;
        }
        if cwd.is_none() {
            cwd = v["cwd"].as_str().map(str::to_owned);
        }
        if branch.is_none() {
            branch = v["gitBranch"].as_str().filter(|b| !b.is_empty() && *b != "HEAD").map(str::to_owned);
        }
        if prompt.is_none() && v["type"] == "user" {
            prompt = claude_user_text(&v);
        }
        if cwd.is_some() && prompt.is_some() {
            break;
        }
    }
    // A record with nothing the user said is not a conversation to continue.
    Some(NativeSession { provider: "claude".into(), id, file: path.to_path_buf(), cwd: PathBuf::from(cwd?), first_prompt: one_line(&prompt?, 200), last_active: mtime(path), branch })
}

fn pi_head(path: &Path) -> Option<NativeSession> {
    let mut it = lines(path, HEAD_LINES, HEAD_BYTES);
    let head = it.next().filter(|h| h["type"] == "session")?;
    let (id, cwd) = (head["id"].as_str()?.to_owned(), head["cwd"].as_str()?.to_owned());
    let prompt = it.filter(|v| v["type"] == "message" && v["message"]["role"] == "user").map(|v| pi_text(&v["message"]["content"])).find(|t| !t.trim().is_empty())?;
    Some(NativeSession { provider: "pi".into(), id, file: path.to_path_buf(), cwd: PathBuf::from(cwd), first_prompt: one_line(&prompt, 200), last_active: mtime(path), branch: None })
}

fn tool_entry(name: &str, id: &str, input: &Value, ts: i64) -> SessionEntry {
    SessionEntry { kind: EntryKind::Tool, text: String::new(), tool: name.to_owned(), tool_id: id.to_owned(), detail: tool_detail(input), is_error: false, finished: false, ts }
}

fn text_entry(kind: EntryKind, text: String, ts: i64) -> SessionEntry {
    SessionEntry { kind, text, tool: String::new(), tool_id: String::new(), detail: String::new(), is_error: false, finished: false, ts }
}

fn finish_tool(entries: &mut [SessionEntry], id: &str, excerpt: String, is_error: bool) {
    if let Some(e) = entries.iter_mut().rev().find(|e| e.kind == EntryKind::Tool && e.tool_id == id) {
        e.finished = true;
        e.is_error = is_error;
        e.text = one_line(&excerpt, 400);
    }
}

fn parse_claude(text: &str, file: &Path) -> SessionRecord {
    let mut r = SessionRecord { id: file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(), ..SessionRecord::default() };
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            r.skipped_lines += 1;
            continue;
        };
        let ts = v["timestamp"].as_str().and_then(parse_iso).unwrap_or(0);
        match v["type"].as_str().unwrap_or("") {
            "ai-title" => r.title = v["aiTitle"].as_str().map(str::to_owned),
            "cost-state" => r.cost_total = v["totalCostUSD"].as_f64().or(r.cost_total),
            "user" if v["isSidechain"] != true => {
                if r.cwd.as_os_str().is_empty() {
                    r.cwd = v["cwd"].as_str().map(PathBuf::from).unwrap_or_default();
                }
                if let Some(t) = claude_user_text(&v) {
                    r.entries.push(text_entry(EntryKind::User, t.trim().to_owned(), ts));
                } else if let Some(parts) = v["message"]["content"].as_array() {
                    for p in parts.iter().filter(|p| p["type"] == "tool_result") {
                        let excerpt = match &p["content"] {
                            Value::String(s) => s.clone(),
                            other => pi_text(other),
                        };
                        finish_tool(&mut r.entries, p["tool_use_id"].as_str().unwrap_or(""), excerpt, p["is_error"] == true);
                    }
                }
            }
            "assistant" if v["isSidechain"] != true => {
                let mut said = String::new();
                for p in v["message"]["content"].as_array().into_iter().flatten() {
                    match p["type"].as_str() {
                        Some("text") => {
                            if !said.is_empty() {
                                said.push_str("\n\n");
                            }
                            said.push_str(p["text"].as_str().unwrap_or(""));
                        }
                        Some("tool_use") => {
                            if !said.trim().is_empty() {
                                r.entries.push(text_entry(EntryKind::Assistant, std::mem::take(&mut said).trim().to_owned(), ts));
                            }
                            r.entries.push(tool_entry(p["name"].as_str().unwrap_or("tool"), p["id"].as_str().unwrap_or(""), &p["input"], ts));
                        }
                        _ => {}
                    }
                }
                if !said.trim().is_empty() {
                    r.entries.push(text_entry(EntryKind::Assistant, said.trim().to_owned(), ts));
                }
            }
            _ => {}
        }
    }
    r
}

fn parse_pi(text: &str) -> SessionRecord {
    let mut r = SessionRecord::default();
    let mut cost: Option<f64> = None;
    let mut add = |c: Option<f64>| {
        if let Some(c) = c.filter(|c| c.is_finite()) {
            cost = Some(cost.unwrap_or(0.0) + c);
        }
    };
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            r.skipped_lines += 1;
            continue;
        };
        let ts = v["timestamp"].as_str().and_then(parse_iso).unwrap_or(0);
        match v["type"].as_str().unwrap_or("") {
            "session" => {
                r.id = v["id"].as_str().unwrap_or("").to_owned();
                r.cwd = v["cwd"].as_str().map(PathBuf::from).unwrap_or_default();
            }
            "session_info" => {
                if let Some(n) = v["name"].as_str().filter(|n| !n.trim().is_empty()) {
                    r.title = Some(n.to_owned());
                }
            }
            "usage" => add(v["usage"]["cost"]["total"].as_f64()),
            "compaction" => add(v["usage"]["cost"]["total"].as_f64()),
            "message" => {
                let m = &v["message"];
                match m["role"].as_str().unwrap_or("") {
                    "user" => {
                        let t = pi_text(&m["content"]);
                        if !t.trim().is_empty() {
                            r.entries.push(text_entry(EntryKind::User, t.trim().to_owned(), ts));
                        }
                    }
                    "assistant" => {
                        add(m["usage"]["cost"]["total"].as_f64());
                        let mut said = String::new();
                        for p in m["content"].as_array().into_iter().flatten() {
                            match p["type"].as_str() {
                                Some("text") => {
                                    if !said.is_empty() {
                                        said.push_str("\n\n");
                                    }
                                    said.push_str(p["text"].as_str().unwrap_or(""));
                                }
                                Some("toolCall") => {
                                    if !said.trim().is_empty() {
                                        r.entries.push(text_entry(EntryKind::Assistant, std::mem::take(&mut said).trim().to_owned(), ts));
                                    }
                                    r.entries.push(tool_entry(p["name"].as_str().unwrap_or("tool"), p["id"].as_str().unwrap_or(""), &p["arguments"], ts));
                                }
                                _ => {}
                            }
                        }
                        if !said.trim().is_empty() {
                            r.entries.push(text_entry(EntryKind::Assistant, said.trim().to_owned(), ts));
                        }
                    }
                    "toolResult" => finish_tool(&mut r.entries, m["toolCallId"].as_str().unwrap_or(""), pi_text(&m["content"]), m["isError"] == true),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    r.cost_total = cost;
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_times() {
        assert_eq!(parse_iso("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(parse_iso("2026-11-30T02:27:37.442Z"), Some(1_796_005_657));
        assert_eq!(parse_iso("2026-11-30T03:27:37+01:00"), Some(1_796_005_657));
        assert_eq!(parse_iso("not a date"), None);
    }

    #[test]
    fn folders_and_containment() {
        assert_eq!(claude_folder("/Users/me/my_repo"), "-Users-me-my-repo");
        assert_eq!(pi_folder("/Users/me/my_repo"), "--Users-me-my_repo--");
        let dirs = vec![PathBuf::from("/r/demo")];
        assert!(within(Path::new("/r/demo"), &dirs));
        assert!(within(Path::new("/r/demo/sub"), &dirs));
        assert!(!within(Path::new("/r/demo-other"), &dirs), "a sibling with a longer name is not inside");
    }

    #[test]
    fn noise_and_details() {
        assert!(noise("<command-name>/clear</command-name>"));
        assert!(noise("   "));
        assert!(!noise("Fix the login bug"));
        assert_eq!(tool_detail(&serde_json::json!({"command": "cargo   test\n-q"})), "cargo test -q");
        assert_eq!(tool_detail(&Value::Null), "");
    }
}
