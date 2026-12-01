//! `claude` (Claude Code CLI) adapter.
//!
//! Wire format verified against 2.1.326 (captures in `fixtures/claude/`, notes in `SPIKES.md`):
//!
//! * threads: `claude -p --input-format stream-json --output-format stream-json ...`, one user
//!   message per turn on stdin, permission prompts over the `--permission-prompt-tool stdio`
//!   control channel;
//! * coordinator: a one-shot `claude -p` with the prompt on stdin and `--json-schema`.
//!
//! Parsing ([`ClaudeParser`]) is pure and separate from process I/O so it can be tested against
//! captured streams.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ChildStdin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::event::{AgentEvent, Block, Decision, Delivery, EndReason, TurnUsage};
use crate::proc::{self, LineHandler, Proc, SpawnSpec, Spawned};
use crate::resolve::{self, Resolved};
use crate::{Cancel, Caps, EventSink, Oneshot, Probe, Provider, Session, SessionSpec, TurnEnd};

pub const BIN_ENV: &str = "LOOM_CLAUDE_BIN";
/// Oldest CLI whose stream-json protocol this adapter was written against.
pub const MIN_VERSION: (u32, u32, u32) = (2, 1, 280);
/// Used when `Oneshot::timeout_secs` is 0.
pub const DEFAULT_ONESHOT_TIMEOUT_SECS: u64 = 120;
/// The tool the CLI injects for `--json-schema`; never surfaced as a tool call.
const STRUCTURED_TOOL: &str = "StructuredOutput";
const EXCERPT_CHARS: usize = 1200;

// ---------------------------------------------------------------------------------------------
// Parser
// ---------------------------------------------------------------------------------------------

/// Pure stream-json → [`AgentEvent`] translation for one process.
#[derive(Debug, Default)]
pub struct ClaudeParser {
    in_turn: bool,
    /// The turn in flight has produced output (so a message taken now is a steer, not its start).
    progressed: bool,
    native_id: Option<String>,
    model: Option<String>,
    /// Stream block indexes of the current API message that are `StructuredOutput` tool calls.
    structured_blocks: HashSet<u64>,
    structured_tool_ids: HashSet<String>,
    /// Text of the turn's latest assistant message (fallback for `result.result`).
    last_text: String,
    last_message_id: Option<String>,
    last_rate_limit: Option<(String, Option<i64>)>,
    turns_ended: u64,
}

impl ClaudeParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// A turn is open: `system/init` was seen and no `result` yet.
    pub fn in_turn(&self) -> bool {
        self.in_turn
    }

    /// Number of `TurnEnded` events produced so far.
    pub fn turns_ended(&self) -> u64 {
        self.turns_ended
    }

    /// Translate one stdout record. Never fails: anything unrecognized becomes `Raw`.
    pub fn feed_line(&mut self, line: &str) -> Vec<AgentEvent> {
        let raw = || vec![AgentEvent::Raw { line: line.to_string() }];
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return raw();
        };
        match v.get("type").and_then(Value::as_str) {
            Some("system") => self.on_system(&v).unwrap_or_else(raw),
            Some("stream_event") => self.on_stream_event(&v),
            Some("assistant") => self.on_assistant(&v),
            Some("user") => self.on_user(&v),
            Some("control_request") => self.on_control_request(&v).unwrap_or_else(raw),
            // Acknowledgements of our own control requests (interrupt). Errors are worth a log line.
            Some("control_response") => {
                if v.pointer("/response/subtype").and_then(Value::as_str) == Some("error") { raw() } else { Vec::new() }
            }
            Some("rate_limit_event") => self.on_rate_limit(&v),
            Some("result") => self.on_result(&v),
            _ => raw(),
        }
    }

    /// The process is gone. If it died with a turn open (or `expecting_turn`: a message was sent
    /// and never answered), synthesize the missing `TurnEnded`.
    pub fn finish(&mut self, code: Option<i32>, stderr_tail: &[String], expecting_turn: bool) -> Vec<AgentEvent> {
        if !(self.in_turn || expecting_turn) {
            return Vec::new();
        }
        self.in_turn = false;
        self.turns_ended += 1;
        let how = match code {
            Some(c) => format!("code {c}"),
            None => "killed by a signal".to_string(),
        };
        let mut msg = format!("process exited ({how}) before the turn finished");
        if let Some(last) = stderr_tail.iter().rev().find(|l| !l.trim().is_empty()) {
            msg.push_str(": ");
            msg.push_str(last.trim());
        }
        vec![AgentEvent::TurnEnded { reason: EndReason::Error(msg), final_text: std::mem::take(&mut self.last_text), structured: None }]
    }

    fn on_system(&mut self, v: &Value) -> Option<Vec<AgentEvent>> {
        match v.get("subtype").and_then(Value::as_str)? {
            "init" => {
                let id = str_at(v, "session_id");
                let model = str_at(v, "model");
                let mut out = Vec::new();
                if self.native_id.as_deref() != Some(&id) || self.model.as_deref() != Some(&model) {
                    self.native_id = Some(id.clone());
                    self.model = Some(model.clone());
                    out.push(AgentEvent::SessionStarted { native_id: id, model });
                }
                self.in_turn = true;
                self.progressed = false;
                self.last_text.clear();
                self.last_message_id = None;
                self.structured_blocks.clear();
                out.push(AgentEvent::TurnStarted);
                Some(out)
            }
            "permission_denied" => Some(vec![AgentEvent::PermissionDenied { tool: str_at(v, "tool_name"), detail: str_at(v, "message") }]),
            // Progress and bookkeeping with nothing to show. `commands_changed` repeats the user's
            // whole skill list several times per session: far too big and too personal for a log.
            // `task_started` / `task_notification` bracket a long-running Bash call (seen with a
            // foreground `sleep`); the tool's own start and result events already say the same.
            "status" | "thinking_tokens" | "commands_changed" | "session_title_changed" | "task_started" | "task_notification" => Some(Vec::new()),
            _ => None,
        }
    }

    fn on_stream_event(&mut self, v: &Value) -> Vec<AgentEvent> {
        self.progressed = true;
        // Deltas of a subagent's stream do not belong to this session's transcript.
        if !v.get("parent_tool_use_id").is_none_or(Value::is_null) {
            return Vec::new();
        }
        let Some(ev) = v.get("event") else { return Vec::new() };
        let index = ev.get("index").and_then(Value::as_u64).unwrap_or(0);
        match ev.get("type").and_then(Value::as_str) {
            Some("message_start") => self.structured_blocks.clear(),
            Some("content_block_start") => {
                let block = &ev["content_block"];
                if block["type"] == "tool_use" && block["name"] == STRUCTURED_TOOL {
                    self.structured_blocks.insert(index);
                    if let Some(id) = block["id"].as_str() {
                        self.structured_tool_ids.insert(id.to_string());
                    }
                }
            }
            Some("content_block_delta") => {
                let delta = &ev["delta"];
                match delta["type"].as_str() {
                    Some("text_delta") => {
                        if let Some(text) = delta["text"].as_str().filter(|t| !t.is_empty()) {
                            return vec![AgentEvent::TextDelta { block: index as u32, text: text.to_string() }];
                        }
                    }
                    Some("thinking_delta") => {
                        if let Some(text) = delta["thinking"].as_str().filter(|t| !t.is_empty()) {
                            return vec![AgentEvent::ThinkingDelta { block: index as u32, text: text.to_string() }];
                        }
                    }
                    Some("input_json_delta") if self.structured_blocks.contains(&index) => {
                        if let Some(part) = delta["partial_json"].as_str().filter(|t| !t.is_empty()) {
                            return vec![AgentEvent::StructuredDelta { partial_json: part.to_string() }];
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        Vec::new()
    }

    fn on_assistant(&mut self, v: &Value) -> Vec<AgentEvent> {
        self.progressed = true;
        if !v.get("parent_tool_use_id").is_none_or(Value::is_null) {
            return Vec::new();
        }
        let msg = &v["message"];
        let mut blocks = Vec::new();
        let mut tools = Vec::new();
        let mut text = String::new();
        for item in msg["content"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
            match item["type"].as_str() {
                Some("text") => {
                    let t = item["text"].as_str().unwrap_or("");
                    if !t.is_empty() {
                        text.push_str(t);
                        blocks.push(Block::Text { text: t.to_string() });
                    }
                }
                Some("thinking") => {
                    let t = item["thinking"].as_str().unwrap_or("");
                    if !t.is_empty() {
                        blocks.push(Block::Thinking { text: t.to_string() });
                    }
                }
                Some("tool_use") => {
                    let id = item["id"].as_str().unwrap_or("").to_string();
                    let name = item["name"].as_str().unwrap_or("").to_string();
                    let input = item["input"].clone();
                    if name == STRUCTURED_TOOL {
                        self.structured_tool_ids.insert(id.clone());
                    } else {
                        tools.push(AgentEvent::ToolStarted { id: id.clone(), name: name.clone(), input: input.clone() });
                    }
                    blocks.push(Block::ToolUse { id, name, input });
                }
                _ => {}
            }
        }
        if !text.is_empty() {
            // The CLI emits one `assistant` line per content block; lines of one API message share an id.
            let id = msg["id"].as_str().map(str::to_string);
            if id.is_some() && id == self.last_message_id {
                self.last_text.push_str(&text);
            } else {
                self.last_text = text;
            }
            self.last_message_id = id;
        }
        let mut out = Vec::new();
        if !blocks.is_empty() {
            out.push(AgentEvent::Message { blocks });
        }
        out.extend(tools);
        out
    }

    fn on_user(&mut self, v: &Value) -> Vec<AgentEvent> {
        if !v.get("parent_tool_use_id").is_none_or(Value::is_null) {
            return Vec::new();
        }
        // `--replay-user-messages`: the CLI echoes each message we wrote at the moment it takes
        // it off its queue. Mid-turn that is a steer (spike: it is folded in at the next tool
        // boundary and no separate `result` follows); otherwise it is the start of a turn.
        if v["isReplay"].as_bool() == Some(true) {
            return vec![AgentEvent::MessageTaken { mid_turn: self.in_turn && self.progressed }];
        }
        let mut out = Vec::new();
        for item in v["message"]["content"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
            if item["type"] != "tool_result" {
                continue;
            }
            let id = item["tool_use_id"].as_str().unwrap_or("").to_string();
            if self.structured_tool_ids.contains(&id) {
                continue;
            }
            out.push(AgentEvent::ToolFinished {
                id,
                is_error: item["is_error"].as_bool().unwrap_or(false),
                excerpt: excerpt(&content_text(&item["content"]), EXCERPT_CHARS),
            });
        }
        out
    }

    fn on_control_request(&mut self, v: &Value) -> Option<Vec<AgentEvent>> {
        let req = &v["request"];
        if req["subtype"] != "can_use_tool" {
            return None;
        }
        let description = ["description", "decision_reason", "display_name"]
            .iter()
            .find_map(|k| req[*k].as_str().filter(|s| !s.is_empty()))
            .unwrap_or("")
            .to_string();
        Some(vec![AgentEvent::PermissionRequested {
            req: str_at(v, "request_id"),
            tool: str_at(req, "tool_name"),
            input: req.get("input").cloned().unwrap_or(Value::Null),
            description,
            session_rule: session_rule(req.get("permission_suggestions")),
        }])
    }

    fn on_rate_limit(&mut self, v: &Value) -> Vec<AgentEvent> {
        let info = &v["rate_limit_info"];
        let status = info["status"].as_str().unwrap_or("").to_string();
        let resets_at = info["resetsAt"].as_i64();
        self.last_rate_limit = Some((status.clone(), resets_at));
        let util = |window: &str| info["unifiedWindows"][window]["utilization"].as_f64().map(|f| f as f32);
        let reset = |window: &str| info["unifiedWindows"][window]["resetsAt"].as_i64();
        vec![AgentEvent::RateLimit { status, resets_at, five_hour: util("five_hour"), seven_day: util("seven_day"), five_hour_resets_at: reset("five_hour"), seven_day_resets_at: reset("seven_day") }]
    }

    fn on_result(&mut self, v: &Value) -> Vec<AgentEvent> {
        self.in_turn = false;
        self.turns_ended += 1;
        let mut out = Vec::new();
        if let Some(usage) = self.usage_of(v) {
            out.push(AgentEvent::Usage(usage));
        }
        let result_text = v["result"].as_str().unwrap_or("");
        let final_text = if result_text.is_empty() { std::mem::take(&mut self.last_text) } else { result_text.to_string() };
        self.last_text.clear();
        self.last_message_id = None;
        let structured = v.get("structured_output").filter(|s| !s.is_null()).cloned();
        out.push(AgentEvent::TurnEnded { reason: self.end_reason(v), final_text, structured });
        out
    }

    /// `None` when the CLI did no API work at all (e.g. a failed `--resume`): reporting a zero
    /// cumulative cost there would look like the session's counter had been reset.
    fn usage_of(&self, v: &Value) -> Option<TurnUsage> {
        let u = &v["usage"];
        let n = |k: &str| u[k].as_u64().unwrap_or(0);
        let cost = v["total_cost_usd"].as_f64();
        let models = v["modelUsage"].as_object();
        let (input, output, cache_read, cache_write) =
            (n("input_tokens"), n("output_tokens"), n("cache_read_input_tokens"), n("cache_creation_input_tokens"));
        let idle = input + output + cache_read + cache_write == 0;
        if idle && cost.unwrap_or(0.0) == 0.0 && models.is_none_or(|m| m.is_empty()) {
            return None;
        }
        // The session's own model when the CLI lists it, else whichever model cost the most.
        let serving = models.and_then(|m| {
            self.model.as_ref().filter(|name| m.contains_key(*name)).cloned().or_else(|| {
                m.iter()
                    .max_by(|a, b| {
                        let cost = |x: &Value| x["costUSD"].as_f64().unwrap_or(0.0);
                        cost(a.1).partial_cmp(&cost(b.1)).unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .map(|(k, _)| k.clone())
            })
        });
        let context_window = models.and_then(|m| {
            serving.as_ref().and_then(|k| m[k]["contextWindow"].as_u64()).or_else(|| m.values().filter_map(|x| x["contextWindow"].as_u64()).max())
        });
        Some(TurnUsage { input, output, cache_read, cache_write, cost_total_usd: cost, context_window, model: serving.or_else(|| self.model.clone()) })
    }

    fn end_reason(&self, v: &Value) -> EndReason {
        let subtype = v["subtype"].as_str().unwrap_or("");
        let terminal = v["terminal_reason"].as_str().unwrap_or("");
        let is_error = v["is_error"].as_bool().unwrap_or(false);
        // An interrupt is reported as `error_during_execution` + `is_error`; it is not a failure.
        if terminal.starts_with("aborted") {
            return EndReason::Interrupted;
        }
        if subtype.contains("max_turns") || terminal.contains("max_turns") {
            return EndReason::MaxTurns;
        }
        // `is_error` wins over `subtype == "success"` (amendment A2).
        if is_error || (!subtype.is_empty() && subtype != "success") {
            let mut text = v["result"].as_str().unwrap_or("").trim().to_string();
            if text.is_empty() {
                let errors: Vec<&str> = v["errors"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
                text = errors.join("; ");
            }
            if text.is_empty() {
                text = if subtype.is_empty() { "unknown error".into() } else { subtype.to_string() };
            }
            if let Some(resets_at) = self.usage_limit(&text) {
                return EndReason::UsageLimit { resets_at };
            }
            return EndReason::Error(text);
        }
        EndReason::Completed
    }

    /// Heuristic (spike S8: a real limit stop was not observable): the last `rate_limit_event`
    /// said `rejected`, or the error text says a plan limit was hit. A bare HTTP 429 / "rate
    /// limit" is not enough: that is transient API throttling, not a wait-until-reset stop.
    fn usage_limit(&self, text: &str) -> Option<Option<i64>> {
        let lower = text.to_lowercase();
        let rejected = self.last_rate_limit.as_ref().is_some_and(|(status, _)| status == "rejected");
        let says_limit = ["usage limit", "limit reached", "hit your limit", "out of extra usage"].iter().any(|p| lower.contains(p));
        if !(rejected || says_limit) {
            return None;
        }
        // Older CLIs appended the reset time as `...|<unix seconds>`.
        let from_text = text.rsplit('|').next().filter(|_| text.contains('|')).and_then(|t| t.trim().parse::<i64>().ok());
        Some(self.last_rate_limit.as_ref().and_then(|(_, resets)| *resets).or(from_text))
    }
}

fn str_at(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or("").to_string()
}

/// A `tool_result.content` is a string or a list of content parts.
fn content_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .map(|p| match p["type"].as_str() {
                Some("text") => p["text"].as_str().unwrap_or("").to_string(),
                Some(other) => format!("[{other}]"),
                None => String::new(),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn excerpt(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push('…');
    out
}

/// Pick the "allow for the rest of this session" rule from `permission_suggestions` (spike S10).
///
/// 2.1.326 offers e.g. `{type:addRules, rules:[{toolName,ruleContent}], behavior:allow,
/// destination:localSettings}` plus `{type:addDirectories, ..., destination:session}`. A rule is
/// only ever installed with `destination:"session"`: Loom must not write into the user's settings
/// files. Preference: a session-scoped rule/mode suggestion, else the first allow rule re-targeted
/// at the session, else any other session-scoped suggestion.
pub fn session_rule(suggestions: Option<&Value>) -> Option<Value> {
    let list = suggestions?.as_array()?;
    let is_session = |s: &Value| s["destination"] == "session";
    let is_rule = |s: &Value| s["type"] == "addRules" && s["behavior"] == "allow";
    if let Some(s) = list.iter().find(|s| is_session(s) && (is_rule(s) || s["type"] == "setMode")) {
        return Some(s.clone());
    }
    if let Some(s) = list.iter().find(|s| is_rule(s)) {
        let mut s = s.clone();
        s["destination"] = json!("session");
        return Some(s);
    }
    list.iter().find(|s| is_session(s)).cloned()
}

/// A session-scoped rule that allows every use of `tool` for the rest of the process: the broad
/// "allow Bash for this thread" choice. The CLI's own suggestions are much narrower (an exact
/// command or a prefix), so pass this as `Decision::AllowSession { rule }` when the user asks for
/// the whole tool.
pub fn allow_tool_rule(tool: &str) -> Value {
    json!({"type": "addRules", "rules": [{"toolName": tool}], "behavior": "allow", "destination": "session"})
}

// ---------------------------------------------------------------------------------------------
// argv
// ---------------------------------------------------------------------------------------------

fn push_opt(args: &mut Vec<String>, flag: &str, value: &str) {
    if !value.is_empty() {
        args.push(flag.to_string());
        args.push(value.to_string());
    }
}

fn path_arg(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// argv (without the binary) for a long-lived thread session.
pub fn thread_argv(spec: &SessionSpec) -> Vec<String> {
    // `--replay-user-messages` makes the CLI acknowledge each message when it is taken, which is
    // how a mid-turn steer is told apart from a message that will run as its own turn.
    let mut a: Vec<String> = ["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--include-partial-messages", "--replay-user-messages"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    a.push(if spec.resume { "--resume" } else { "--session-id" }.to_string());
    a.push(spec.native_id.clone());
    push_opt(&mut a, "--model", &spec.model);
    push_opt(&mut a, "--effort", &spec.effort);
    push_opt(&mut a, "--permission-mode", &spec.permission_mode);
    // Without this the CLI auto-denies anything that would prompt (`system/permission_denied`).
    a.extend(["--permission-prompt-tool".to_string(), "stdio".to_string()]);
    if let Some(brief) = &spec.brief_file {
        a.extend(["--append-system-prompt-file".to_string(), path_arg(brief)]);
    }
    for dir in &spec.add_dirs {
        a.extend(["--add-dir".to_string(), path_arg(dir)]);
    }
    if let Some(budget) = spec.max_budget_usd {
        a.extend(["--max-budget-usd".to_string(), budget.to_string()]);
    }
    // Last: `--add-dir` is variadic, so it must be followed by another flag. `--name=` keeps a
    // title that starts with `-` from being read as an option.
    let name = spec.name.trim();
    if !name.is_empty() {
        a.push(format!("--name={name}"));
    }
    a
}

/// argv (without the binary) for a stateless one-shot; the prompt goes to stdin.
pub fn oneshot_argv(spec: &Oneshot) -> Vec<String> {
    let mut a: Vec<String> = ["-p", "--output-format", "stream-json", "--verbose", "--include-partial-messages"].iter().map(|s| s.to_string()).collect();
    if let Some(f) = &spec.system_prompt_file {
        a.extend(["--system-prompt-file".to_string(), path_arg(f)]);
    }
    if let Some(schema) = spec.json_schema.as_deref().filter(|s| !s.trim().is_empty()) {
        a.extend(["--json-schema".to_string(), schema.to_string()]);
    }
    push_opt(&mut a, "--model", &spec.model);
    push_opt(&mut a, "--effort", &spec.effort);
    // `--tools` is variadic; an explicit empty string means "no tools".
    a.extend(["--tools".to_string(), spec.tools.join(",")]);
    a.extend(["--permission-mode", "dontAsk", "--setting-sources", "", "--strict-mcp-config", "--disable-slash-commands"].iter().map(|s| s.to_string()));
    if let Some(budget) = spec.max_budget_usd {
        a.extend(["--max-budget-usd".to_string(), budget.to_string()]);
    }
    a
}

fn with_role(env: &[(String, String)], role: &str) -> Vec<(String, String)> {
    let mut env = env.to_vec();
    if !env.iter().any(|(k, _)| k == "LOOM_ROLE") {
        env.push(("LOOM_ROLE".to_string(), role.to_string()));
    }
    env
}

/// Without this beta the API holds back tool-input JSON, so the coordinator's structured `say`
/// streams in two or three large jumps per turn instead of every few hundred milliseconds.
const FINE_GRAINED_TOOL_STREAMING: &str = "fine-grained-tool-streaming-2025-05-14";

/// Adds the fine-grained tool streaming beta to `ANTHROPIC_BETAS`, keeping any betas already set
/// in `env` or, failing that, in the inherited environment (`inherited`).
fn with_tool_streaming(env: Vec<(String, String)>, inherited: Option<String>) -> Vec<(String, String)> {
    let mut env = env;
    let i = match env.iter().position(|(k, _)| k == "ANTHROPIC_BETAS") {
        Some(i) => i,
        None => {
            env.push(("ANTHROPIC_BETAS".to_string(), inherited.unwrap_or_default()));
            env.len() - 1
        }
    };
    let v = &mut env[i].1;
    if !v.split(',').any(|b| b.trim() == FINE_GRAINED_TOOL_STREAMING) {
        *v = if v.trim().is_empty() { FINE_GRAINED_TOOL_STREAMING.to_string() } else { format!("{v},{FINE_GRAINED_TOOL_STREAMING}") };
    }
    env
}

// ---------------------------------------------------------------------------------------------
// Provider
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Claude {
    bin: Option<Resolved>,
    /// The session store's config dir, when not the CLI's default (tests).
    store: Option<PathBuf>,
}

impl Claude {
    /// `LOOM_CLAUDE_BIN` → PATH → login-shell PATH → common prefixes.
    pub fn resolve() -> Self {
        Self::resolve_with_config(None)
    }

    /// Same, with an explicit path from the app's config ranked just below the env override.
    pub fn resolve_with_config(config_bin: Option<&Path>) -> Self {
        Claude { bin: resolve::resolve_bin("claude", BIN_ENV, config_bin), store: None }
    }

    /// Use exactly this binary (tests).
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Claude { bin: Some(Resolved { path: path.into(), source: "config".into() }), store: None }
    }

    /// Read sessions from this config dir instead of `CLAUDE_CONFIG_DIR` / `~/.claude` (tests;
    /// the CLI itself must be pointed at the same dir with `CLAUDE_CONFIG_DIR`).
    pub fn with_store(mut self, root: impl Into<PathBuf>) -> Self {
        self.store = Some(root.into());
        self
    }

    pub fn bin(&self) -> Option<&Resolved> {
        self.bin.as_ref()
    }

    fn bin_path(&self) -> anyhow::Result<PathBuf> {
        match &self.bin {
            Some(r) => Ok(r.path.clone()),
            None => anyhow::bail!("claude CLI not found (set {BIN_ENV} or install Claude Code)"),
        }
    }
}

/// `"2.1.326 (Claude Code)"` → `(2, 1, 326)`.
pub fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let token = text.split_whitespace().find(|t| t.chars().next().is_some_and(|c| c.is_ascii_digit()))?;
    let mut parts = token.split('.').map(|p| p.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u32>());
    Some((parts.next()?.ok()?, parts.next()?.ok()?, parts.next().and_then(Result::ok).unwrap_or(0)))
}

impl Provider for Claude {
    fn id(&self) -> &'static str {
        "claude"
    }

    fn probe(&self) -> Probe {
        let mut p = Probe { provider: "claude".into(), ..Default::default() };
        let Some(bin) = &self.bin else {
            p.problems.push("not found".into());
            return p;
        };
        p.path = Some(bin.path.clone());
        p.source = bin.source.clone();
        if !resolve::is_executable(&bin.path) {
            p.problems.push(format!("not an executable file: {}", bin.path.display()));
            return p;
        }
        match proc::run_capture(&bin.path, &["--version"], Duration::from_secs(15)) {
            Ok((_, out)) => {
                let line = out.lines().next().unwrap_or("").trim().to_string();
                match parse_version(&line) {
                    Some(v) => {
                        p.version = Some(format!("{}.{}.{}", v.0, v.1, v.2));
                        if v < MIN_VERSION {
                            p.problems.push(format!("too old ({}.{}.{} < {}.{}.{})", v.0, v.1, v.2, MIN_VERSION.0, MIN_VERSION.1, MIN_VERSION.2));
                        }
                    }
                    None => p.problems.push("could not read --version".into()),
                }
            }
            Err(e) => {
                p.problems.push(format!("--version failed: {e}"));
                return p;
            }
        }
        // Only the logged-in flag is read; the identity fields in this output are never kept.
        match proc::run_capture(&bin.path, &["auth", "status", "--json"], Duration::from_secs(20)) {
            Ok((_, out)) => {
                let logged_in = serde_json::from_str::<Value>(out.trim()).ok().and_then(|v| v["loggedIn"].as_bool());
                p.signed_in = logged_in;
                match logged_in {
                    Some(true) => {}
                    Some(false) => p.problems.push("not signed in (run `claude` and sign in)".into()),
                    None => p.problems.push("could not determine sign-in state".into()),
                }
            }
            Err(e) => p.problems.push(format!("auth status failed: {e}")),
        }
        p
    }

    fn caps(&self) -> Caps {
        Caps { structured_output: true, permission_prompts: true, steer_mid_turn: true, efforts: &["low", "medium", "high", "xhigh", "max"], cost_reported: true }
    }

    fn oneshot(&self, spec: &Oneshot, sink: &mut dyn FnMut(AgentEvent), on_spawn: &mut dyn FnMut(Arc<dyn Cancel>)) -> anyhow::Result<TurnEnd> {
        let spawn = SpawnSpec {
            bin: self.bin_path()?,
            args: oneshot_argv(spec),
            cwd: Some(spec.cwd.clone()),
            env: with_tool_streaming(with_role(&spec.env, "coordinator"), std::env::var("ANTHROPIC_BETAS").ok()),
            path_env: None,
        };
        let Spawned { proc, mut stdin, stdout, stderr } = proc::spawn(&spawn)?;
        let cancel = Arc::new(OneshotCancel { proc: proc.clone(), cancelled: AtomicBool::new(false) });
        on_spawn(cancel.clone());

        // The prompt can exceed the pipe buffer while the child is still starting: write it off-thread.
        let prompt = spec.prompt.clone();
        std::thread::spawn(move || {
            let _ = stdin.write_all(prompt.as_bytes());
            drop(stdin);
        });

        let (tx, rx) = mpsc::channel::<AgentEvent>();
        let handler = Handler { parser: ClaudeParser::new(), shared: None, always_expect_turn: true };
        let reader = proc::pump(proc.clone(), stdout, stderr, Box::new(handler), Box::new(move |ev| {
            let _ = tx.send(ev);
        }));

        let timeout = Duration::from_secs(if spec.timeout_secs == 0 { DEFAULT_ONESHOT_TIMEOUT_SECS } else { spec.timeout_secs });
        let deadline = Instant::now() + timeout;
        let mut timed_out = false;
        let mut end: Option<(EndReason, String, Option<Value>)> = None;
        let mut usage = TurnUsage::default();
        let mut exit_code = None;
        loop {
            let wait = if timed_out { Duration::from_secs(10) } else { deadline.saturating_duration_since(Instant::now()) };
            let ev = match rx.recv_timeout(wait) {
                Ok(ev) => ev,
                Err(mpsc::RecvTimeoutError::Timeout) if !timed_out => {
                    timed_out = true;
                    proc.terminate();
                    continue;
                }
                Err(_) => break,
            };
            let ev = match ev {
                // A turn we killed ourselves reports why, not "process exited".
                AgentEvent::TurnEnded { reason: EndReason::Error(_), final_text, structured } if end.is_none() && (timed_out || cancel.was_cancelled()) => {
                    let reason = if timed_out { EndReason::Error("timeout".into()) } else { EndReason::Interrupted };
                    AgentEvent::TurnEnded { reason, final_text, structured }
                }
                other => other,
            };
            match &ev {
                AgentEvent::Usage(u) => usage = u.clone(),
                AgentEvent::TurnEnded { reason, final_text, structured } if end.is_none() => end = Some((reason.clone(), final_text.clone(), structured.clone())),
                AgentEvent::Exited { code } => exit_code = *code,
                _ => {}
            }
            let last = matches!(ev, AgentEvent::Exited { .. });
            sink(ev);
            if last {
                break;
            }
        }
        let _ = reader.join();
        let (reason, final_text, structured) = end.unwrap_or_else(|| {
            let reason = if timed_out { EndReason::Error("timeout".into()) } else { EndReason::Error("no result".into()) };
            (reason, String::new(), None)
        });
        Ok(TurnEnd { reason, final_text, structured, usage, exit_code })
    }

    fn open(&self, spec: &SessionSpec, sink: EventSink) -> anyhow::Result<Box<dyn Session>> {
        if spec.native_id.trim().is_empty() {
            anyhow::bail!("SessionSpec.native_id is empty (claude needs a UUID)");
        }
        let spawn = SpawnSpec { bin: self.bin_path()?, args: thread_argv(spec), cwd: Some(spec.cwd.clone()), env: with_role(&spec.env, "thread"), path_env: None };
        let Spawned { proc, stdin, stdout, stderr } = proc::spawn(&spawn)?;
        let shared = Arc::new(Shared { stdin: Mutex::new(Some(stdin)), pending: Mutex::new(HashMap::new()), sent: AtomicU64::new(0), seq: AtomicU64::new(0) });
        let handler = Handler { parser: ClaudeParser::new(), shared: Some(shared.clone()), always_expect_turn: false };
        let reader = proc::pump(proc.clone(), stdout, stderr, Box::new(handler), sink);
        Ok(Box::new(ClaudeSession { proc, shared, reader: Some(reader) }))
    }

    fn session_store(&self) -> Option<crate::sessions::SessionStore> {
        let root = self.store.clone().or_else(|| crate::sessions::default_root(crate::sessions::StoreKind::Claude))?;
        // `--resume <id>` continues a stored session in place (the record grows; no fork).
        Some(crate::sessions::SessionStore { kind: crate::sessions::StoreKind::Claude, root, resumes: true })
    }
}

struct OneshotCancel {
    proc: Arc<Proc>,
    cancelled: AtomicBool,
}

impl OneshotCancel {
    fn was_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

impl Cancel for OneshotCancel {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.proc.terminate_async();
    }
}

// ---------------------------------------------------------------------------------------------
// Session
// ---------------------------------------------------------------------------------------------

struct PendingPermission {
    input: Value,
    session_rule: Option<Value>,
}

/// State shared between the session handle and its stdout reader thread.
struct Shared {
    stdin: Mutex<Option<ChildStdin>>,
    pending: Mutex<HashMap<String, PendingPermission>>,
    /// User messages written so far; compared with the parser's ended-turn count at EOF.
    sent: AtomicU64,
    seq: AtomicU64,
}

impl Shared {
    fn write_line(&self, value: &Value) -> anyhow::Result<()> {
        let mut guard = self.stdin.lock().unwrap();
        let Some(stdin) = guard.as_mut() else { anyhow::bail!("session is closed") };
        let mut line = serde_json::to_vec(value)?;
        line.push(b'\n');
        stdin.write_all(&line).and_then(|_| stdin.flush()).map_err(|e| anyhow::anyhow!("claude is not accepting input: {e}"))
    }
}

struct Handler {
    parser: ClaudeParser,
    shared: Option<Arc<Shared>>,
    always_expect_turn: bool,
}

impl LineHandler for Handler {
    fn line(&mut self, line: &str) -> Vec<AgentEvent> {
        let events = self.parser.feed_line(line);
        let Some(shared) = &self.shared else { return events };
        for ev in &events {
            match ev {
                AgentEvent::PermissionRequested { req, input, session_rule, .. } => {
                    shared.pending.lock().unwrap().insert(req.clone(), PendingPermission { input: input.clone(), session_rule: session_rule.clone() });
                }
                AgentEvent::TurnEnded { .. } => shared.pending.lock().unwrap().clear(),
                // A steer folded into the running turn gets no `result` of its own: stop expecting one.
                AgentEvent::MessageTaken { mid_turn: true } => {
                    let _ = shared.sent.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| Some(n.saturating_sub(1)));
                }
                AgentEvent::Raw { line } if line.contains("\"control_") => on_unhandled_control(shared, line),
                _ => {}
            }
        }
        events
    }

    fn eof(&mut self, code: Option<i32>, stderr_tail: &[String]) -> Vec<AgentEvent> {
        let expecting = match &self.shared {
            Some(shared) => shared.sent.load(Ordering::SeqCst) > self.parser.turns_ended(),
            None => self.always_expect_turn && self.parser.turns_ended() == 0,
        };
        self.parser.finish(code, stderr_tail, expecting)
    }
}

/// Control traffic the parser left as `Raw`: a request we cannot serve must still be answered or
/// the CLI waits forever; a cancel withdraws a pending permission request.
fn on_unhandled_control(shared: &Shared, line: &str) {
    let Ok(v) = serde_json::from_str::<Value>(line) else { return };
    match v["type"].as_str() {
        Some("control_request") => {
            if let Some(id) = v["request_id"].as_str() {
                let subtype = v["request"]["subtype"].as_str().unwrap_or("unknown");
                let _ = shared.write_line(&json!({"type": "control_response", "response": {
                    "subtype": "error", "request_id": id, "error": format!("loom does not handle control request `{subtype}`")}}));
            }
        }
        Some("control_cancel_request") => {
            if let Some(id) = v["request_id"].as_str() {
                shared.pending.lock().unwrap().remove(id);
            }
        }
        _ => {}
    }
}

pub struct ClaudeSession {
    proc: Arc<Proc>,
    shared: Arc<Shared>,
    reader: Option<JoinHandle<()>>,
}

/// The stdin record for one user message.
pub fn user_message(text: &str) -> Value {
    json!({"type": "user", "message": {"role": "user", "content": [{"type": "text", "text": text}]}})
}

/// The `control_response` for a permission request (shape verified live, spikes S7/S10).
pub fn permission_response(req: &str, input: &Value, stored_rule: Option<&Value>, decision: &Decision) -> Value {
    let response = match decision {
        Decision::AllowOnce => json!({"behavior": "allow", "updatedInput": input}),
        Decision::AllowSession { rule } => {
            let mut r = json!({"behavior": "allow", "updatedInput": input});
            if let Some(rule) = rule.as_ref().or(stored_rule).filter(|r| !r.is_null()) {
                r["updatedPermissions"] = json!([rule]);
            }
            r
        }
        Decision::Deny { message } => {
            let message = if message.trim().is_empty() { "Denied by the user." } else { message.as_str() };
            json!({"behavior": "deny", "message": message})
        }
        Decision::Answer { answers } => {
            let mut updated = if input.is_object() { input.clone() } else { json!({}) };
            updated["answers"] = answers.clone();
            json!({"behavior": "allow", "updatedInput": updated})
        }
    };
    json!({"type": "control_response", "response": {"subtype": "success", "request_id": req, "response": response}})
}

impl Session for ClaudeSession {
    /// Every delivery mode writes the message straight away: mid-turn the CLI queues it itself
    /// and runs it as the next turn.
    fn send(&mut self, text: &str, _mode: Delivery) -> anyhow::Result<()> {
        if !self.proc.is_alive() {
            anyhow::bail!("claude process has exited");
        }
        self.shared.write_line(&user_message(text))?;
        self.shared.sent.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn answer_permission(&mut self, req: &str, decision: Decision) -> anyhow::Result<()> {
        let Some(pending) = self.shared.pending.lock().unwrap().remove(req) else {
            anyhow::bail!("no pending permission request `{req}`");
        };
        self.shared.write_line(&permission_response(req, &pending.input, pending.session_rule.as_ref(), &decision))
    }

    fn interrupt(&mut self) -> anyhow::Result<()> {
        let n = self.shared.seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.shared.write_line(&json!({"type": "control_request", "request_id": format!("loom-int-{n}"), "request": {"subtype": "interrupt"}}))
    }

    fn close(&mut self) {
        // Closing stdin asks the CLI to finish and exit on its own.
        self.shared.stdin.lock().unwrap().take();
        if self.proc.wait_timeout(Duration::from_secs(5)).is_none() {
            self.proc.terminate();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }

    fn pgid(&self) -> i32 {
        self.proc.pgid()
    }

    fn is_alive(&mut self) -> bool {
        self.proc.is_alive()
    }
}

impl Drop for ClaudeSession {
    /// Nothing outlives the engine: a session dropped without `close()` is terminated at once.
    fn drop(&mut self) {
        self.shared.stdin.lock().unwrap().take();
        self.proc.terminate();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_parsing() {
        assert_eq!(parse_version("2.1.326 (Claude Code)"), Some((2, 1, 326)));
        assert_eq!(parse_version("claude 3.0"), Some((3, 0, 0)));
        assert_eq!(parse_version("2.1.280-beta.1"), Some((2, 1, 280)));
        assert_eq!(parse_version("nope"), None);
        assert!((2, 1, 279) < MIN_VERSION && (2, 1, 280) >= MIN_VERSION && (2, 2, 0) > MIN_VERSION);
    }

    #[test]
    fn thread_argv_first_spawn_and_resume() {
        let mut spec = SessionSpec {
            native_id: "11111111-2222-4333-8444-555555555555".into(),
            cwd: "/tmp/w".into(),
            model: "haiku".into(),
            effort: "low".into(),
            permission_mode: "auto".into(),
            brief_file: Some("/tmp/brief.md".into()),
            add_dirs: vec!["/p/library".into(), "/p/memory".into()],
            name: "-demo/t-0001 Fix login".into(),
            max_budget_usd: Some(0.25),
            ..Default::default()
        };
        let a = thread_argv(&spec);
        assert_eq!(
            a,
            vec![
                "-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--include-partial-messages", "--replay-user-messages",
                "--session-id", "11111111-2222-4333-8444-555555555555", "--model", "haiku", "--effort", "low",
                "--permission-mode", "auto", "--permission-prompt-tool", "stdio",
                "--append-system-prompt-file", "/tmp/brief.md", "--add-dir", "/p/library", "--add-dir", "/p/memory",
                "--max-budget-usd", "0.25", "--name=-demo/t-0001 Fix login",
            ]
        );
        spec.resume = true;
        let a = thread_argv(&spec);
        assert!(a.windows(2).any(|w| w[0] == "--resume" && w[1] == spec.native_id));
        assert!(!a.contains(&"--session-id".to_string()));
        // Minimal spec: optional flags disappear, the prompt channel stays.
        let a = thread_argv(&SessionSpec { native_id: "x".into(), ..Default::default() });
        assert_eq!(a[8..], ["--session-id", "x", "--permission-prompt-tool", "stdio"]);
    }

    #[test]
    fn oneshot_argv_is_isolated_and_keeps_an_empty_tools_value() {
        let spec = Oneshot {
            system_prompt_file: Some("/app/coordinator.md".into()),
            json_schema: Some("{\"type\":\"object\"}".into()),
            model: "haiku".into(),
            effort: "low".into(),
            tools: vec!["Read".into(), "Glob".into(), "Grep".into()],
            max_budget_usd: Some(0.25),
            ..Default::default()
        };
        assert_eq!(
            oneshot_argv(&spec),
            vec![
                "-p", "--output-format", "stream-json", "--verbose", "--include-partial-messages",
                "--system-prompt-file", "/app/coordinator.md", "--json-schema", "{\"type\":\"object\"}",
                "--model", "haiku", "--effort", "low", "--tools", "Read,Glob,Grep", "--permission-mode", "dontAsk",
                "--setting-sources", "", "--strict-mcp-config", "--disable-slash-commands", "--max-budget-usd", "0.25",
            ]
        );
        let bare = oneshot_argv(&Oneshot::default());
        let i = bare.iter().position(|x| x == "--tools").unwrap();
        assert_eq!((bare[i + 1].as_str(), bare[i + 2].as_str()), ("", "--permission-mode"));
        assert!(!bare.contains(&"--bare".to_string()) && !bare.iter().any(|x| x.contains("bypass")));
    }

    #[test]
    fn role_env_is_defaulted_but_not_overridden() {
        assert_eq!(with_role(&[], "thread"), vec![("LOOM_ROLE".to_string(), "thread".to_string())]);
        let given = vec![("LOOM_ROLE".to_string(), "coordinator".to_string())];
        assert_eq!(with_role(&given, "thread"), given);
    }

    #[test]
    fn tool_streaming_beta_is_added_once_and_keeps_other_betas() {
        let betas = |env: Vec<(String, String)>| env.into_iter().filter(|(k, _)| k == "ANTHROPIC_BETAS").map(|(_, v)| v).collect::<Vec<_>>();
        let fg = FINE_GRAINED_TOOL_STREAMING.to_string();
        assert_eq!(betas(with_tool_streaming(vec![], None)), vec![fg.clone()]);
        assert_eq!(betas(with_tool_streaming(vec![], Some("a-1".into()))), vec![format!("a-1,{fg}")]);
        let given = vec![("ANTHROPIC_BETAS".to_string(), "b-2".to_string())];
        assert_eq!(betas(with_tool_streaming(given, Some("a-1".into()))), vec![format!("b-2,{fg}")]);
        assert_eq!(betas(with_tool_streaming(vec![], Some(format!("a-1, {fg}")))), vec![format!("a-1, {fg}")]);
    }

    #[test]
    fn permission_responses() {
        let input = json!({"command": "ls"});
        let stored = json!({"type": "addRules", "rules": [{"toolName": "Bash"}], "behavior": "allow", "destination": "session"});
        let once = permission_response("r1", &input, Some(&stored), &Decision::AllowOnce);
        assert_eq!(once, json!({"type":"control_response","response":{"subtype":"success","request_id":"r1","response":{"behavior":"allow","updatedInput":{"command":"ls"}}}}));
        let sess = permission_response("r1", &input, Some(&stored), &Decision::AllowSession { rule: None });
        assert_eq!(sess["response"]["response"]["updatedPermissions"], json!([stored]));
        let explicit = json!({"type": "setMode", "mode": "acceptEdits", "destination": "session"});
        let sess = permission_response("r1", &input, Some(&stored), &Decision::AllowSession { rule: Some(explicit.clone()) });
        assert_eq!(sess["response"]["response"]["updatedPermissions"], json!([explicit]));
        let none = permission_response("r1", &input, None, &Decision::AllowSession { rule: None });
        assert!(none["response"]["response"].get("updatedPermissions").is_none());
        let deny = permission_response("r1", &input, None, &Decision::Deny { message: " ".into() });
        assert_eq!(deny["response"]["response"], json!({"behavior": "deny", "message": "Denied by the user."}));
    }

    #[test]
    fn an_answer_matches_the_captured_shape() {
        // The control_response the real CLI accepted in spike S7.
        let stdin = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/claude/claude-2.1.326-s7-askuserquestion.stdin.jsonl")).unwrap();
        let captured: Value = stdin.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|v| v["type"] == "control_response").unwrap();
        let mut input = captured["response"]["response"]["updatedInput"].clone();
        let answers = input.as_object_mut().unwrap().remove("answers").unwrap();
        let req = captured["response"]["request_id"].as_str().unwrap();
        assert_eq!(permission_response(req, &input, None, &Decision::Answer { answers }), captured);
    }

    #[test]
    fn session_rule_never_targets_a_settings_file() {
        // Shape captured from 2.1.326 for a Bash redirect.
        let real = json!([
            {"type": "addRules", "rules": [{"toolName": "Bash", "ruleContent": "echo hello-probe *"}], "behavior": "allow", "destination": "localSettings"},
            {"type": "addDirectories", "directories": ["/w"], "destination": "session"}
        ]);
        let rule = session_rule(Some(&real)).unwrap();
        assert_eq!(rule, json!({"type": "addRules", "rules": [{"toolName": "Bash", "ruleContent": "echo hello-probe *"}], "behavior": "allow", "destination": "session"}));
        let native = json!([{"type": "setMode", "mode": "acceptEdits", "destination": "session"}, {"type": "addRules", "rules": [], "behavior": "allow", "destination": "userSettings"}]);
        assert_eq!(session_rule(Some(&native)).unwrap()["type"], "setMode");
        let only_dirs = json!([{"type": "addDirectories", "directories": ["/w"], "destination": "session"}]);
        assert_eq!(session_rule(Some(&only_dirs)).unwrap()["type"], "addDirectories");
        assert_eq!(session_rule(Some(&json!([]))), None);
        assert_eq!(session_rule(None), None);
        let deny_only = json!([{"type": "addRules", "rules": [], "behavior": "deny", "destination": "localSettings"}]);
        assert_eq!(session_rule(Some(&deny_only)), None);
    }
}
