//! `pi` adapter (pi-coding-agent 1.7.0, verified live on 2026-11-29; see SPIKES.md S12).
//!
//! Threads are long-lived `pi --mode rpc` processes speaking JSONL commands and events. The
//! coordinator is a `pi --mode json --no-session` one-shot. pi has no per-tool permission prompts
//! and no JSON-schema output, so [`Caps`] says so: the UI marks pi threads "unattended" and the
//! coordinator falls back to a fenced-JSON envelope.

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

pub const BIN_ENV: &str = "LOOM_PI_BIN";
const STATE_ID: &str = "loom-state";
const STATS_ID: &str = "loom-stats";

#[derive(Clone, Debug)]
pub struct Pi {
    bin: Option<Resolved>,
    /// The agent dir whose `sessions/` holds the store, when not the CLI's default (tests).
    store: Option<PathBuf>,
}

impl Pi {
    /// `LOOM_PI_BIN` → config → PATH → login-shell PATH → common prefixes.
    pub fn resolve() -> Self {
        Self::resolve_with_config(None)
    }

    pub fn resolve_with_config(config_bin: Option<&Path>) -> Self {
        Pi { bin: resolve::resolve_bin("pi", BIN_ENV, config_bin), store: None }
    }

    pub fn at(path: impl Into<PathBuf>) -> Self {
        Pi { bin: Some(Resolved { path: path.into(), source: "config".into() }), store: None }
    }

    /// Read sessions from this agent dir instead of `PI_CODING_AGENT_DIR` / `~/.pi/agent` (tests).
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
            None => anyhow::bail!("pi CLI not found (set {BIN_ENV} or install @earendil-works/pi-coding-agent)"),
        }
    }
}

/// Loom's model names are claude aliases; pi wants `provider/id`. Anything with a `/` passes
/// through, an empty name lets pi use its own default.
pub fn model_arg(model: &str) -> Option<String> {
    let m = model.trim();
    Some(match m {
        "" => return None,
        "opus" => "anthropic/claude-opus-5-5".to_owned(),
        "sonnet" => "anthropic/claude-sonnet-5-5".to_owned(),
        "haiku" => "anthropic/claude-haiku-5-5".to_owned(),
        "fable" => "anthropic/claude-fable-5-2".to_owned(),
        other => other.to_owned(),
    })
}

/// Loom effort → pi thinking level.
pub fn thinking_arg(effort: &str) -> Option<&'static str> {
    Some(match effort.trim() {
        "off" => "off",
        "minimal" => "minimal",
        "low" => "low",
        "medium" => "medium",
        "high" => "high",
        "xhigh" => "xhigh",
        "max" => "max",
        _ => return None,
    })
}

/// Where a thread's pi sessions live: beside its brief (the thread folder), else in the cwd.
fn session_dir(spec: &SessionSpec) -> PathBuf {
    spec.brief_file.as_ref().and_then(|b| b.parent()).map(|d| d.join("pi-sessions")).unwrap_or_else(|| spec.cwd.join(".pi-sessions"))
}

pub fn thread_argv(spec: &SessionSpec) -> Vec<String> {
    let mut a: Vec<String> = ["--mode", "rpc"].iter().map(|s| (*s).to_owned()).collect();
    match &spec.session_file {
        // An imported session: continue that record in place (pi 1.7.0 appends to the same file).
        Some(file) => a.extend(["--session".to_owned(), file.to_string_lossy().into_owned()]),
        None => {
            a.extend(["--session-dir".to_owned(), session_dir(spec).to_string_lossy().into_owned()]);
            // `--session-id` opens the session with this id for the cwd, or creates it: one flag
            // for both the first spawn and every resume.
            a.extend(["--session-id".to_owned(), spec.native_id.clone()]);
        }
    }
    if let Some(m) = model_arg(&spec.model) {
        a.extend(["--model".to_owned(), m]);
    }
    if let Some(t) = thinking_arg(&spec.effort) {
        a.extend(["--thinking".to_owned(), t.to_owned()]);
    }
    if let Some(b) = &spec.brief_file {
        a.extend(["--append-system-prompt".to_owned(), b.to_string_lossy().into_owned()]);
    }
    if !spec.name.is_empty() {
        a.extend(["--name".to_owned(), spec.name.clone()]);
    }
    // No terminal to ask on: never load untrusted project-local pi files.
    a.push("--no-approve".to_owned());
    a
}

pub fn oneshot_argv(spec: &Oneshot, system_prompt: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = ["--mode", "json", "--no-session", "--no-extensions", "--no-mcp", "--no-skills", "--no-context-files", "--no-prompt-templates", "--no-approve"].iter().map(|s| (*s).to_owned()).collect();
    if spec.tools.is_empty() {
        a.push("--no-tools".to_owned());
    } else {
        // The coordinator's read-only set: pi's `read` is the only built-in that cannot write.
        a.extend(["--tools".to_owned(), "read".to_owned()]);
    }
    if let Some(s) = system_prompt {
        a.extend(["--system-prompt".to_owned(), s.to_owned()]);
    }
    if let Some(m) = model_arg(&spec.model) {
        a.extend(["--model".to_owned(), m]);
    }
    if let Some(t) = thinking_arg(&spec.effort) {
        a.extend(["--thinking".to_owned(), t.to_owned()]);
    }
    // The prompt arrives on stdin (pi prepends piped stdin to the first prompt); this argument is
    // the short, fixed remainder of that prompt.
    a.extend(["--".to_owned(), "Reply now, following the instructions above exactly.".to_owned()]);
    a
}

// ---------------------------------------------------------------------------------------------
// Parser
// ---------------------------------------------------------------------------------------------

/// Pure translation of pi's JSONL records into [`AgentEvent`]s.
#[derive(Default)]
pub struct PiParser {
    in_turn: bool,
    turns_ended: u64,
    /// Cumulative cost for the native session: seeded from `get_session_stats` at startup, then
    /// advanced by each assistant message, so it keeps growing across respawns (amendment A2).
    cum_cost: f64,
    cost_seen: bool,
    turn: TurnUsage,
    final_text: String,
    error: Option<String>,
    model: String,
    session_id: String,
    announced: bool,
}

fn text_of_result(v: &Value) -> String {
    v["content"].as_array().map(|a| a.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n")).unwrap_or_default()
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_owned() } else { s.chars().take(max).collect::<String>() + "…" }
}

/// A plan limit, as opposed to a transient 429: only wording that says so counts.
fn is_usage_limit(text: &str) -> bool {
    let t = text.to_lowercase();
    t.contains("usage limit") || t.contains("limit reached") || t.contains("out of extra usage")
}

impl PiParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn in_turn(&self) -> bool {
        self.in_turn
    }

    pub fn turns_ended(&self) -> u64 {
        self.turns_ended
    }

    fn begin(&mut self, out: &mut Vec<AgentEvent>) {
        if !self.in_turn {
            self.in_turn = true;
            self.turn = TurnUsage::default();
            self.final_text.clear();
            self.error = None;
            out.push(AgentEvent::TurnStarted);
        }
    }

    fn end(&mut self, reason: EndReason, out: &mut Vec<AgentEvent>) {
        self.in_turn = false;
        self.turns_ended += 1;
        let mut usage = std::mem::take(&mut self.turn);
        usage.cost_total_usd = self.cost_seen.then_some(self.cum_cost);
        if !self.model.is_empty() {
            usage.model = Some(self.model.clone());
        }
        // No usage row for a turn that did no model work (a rejected prompt, an immediate abort).
        if usage.input + usage.output + usage.cache_read + usage.cache_write > 0 {
            out.push(AgentEvent::Usage(usage));
        }
        out.push(AgentEvent::TurnEnded { reason, final_text: std::mem::take(&mut self.final_text), structured: None });
    }

    pub fn feed_line(&mut self, line: &str) -> Vec<AgentEvent> {
        let line = line.trim();
        if line.is_empty() {
            return Vec::new();
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { return vec![AgentEvent::Raw { line: clip(line, 2000) }] };
        let mut out = Vec::new();
        match v["type"].as_str().unwrap_or("") {
            // JSON mode's first record.
            "session" => {
                self.session_id = v["id"].as_str().unwrap_or("").to_owned();
            }
            "response" => {
                let ok = v["success"].as_bool().unwrap_or(false);
                match (v["command"].as_str().unwrap_or(""), v["id"].as_str().unwrap_or("")) {
                    ("get_state", STATE_ID) if ok => {
                        self.session_id = v["data"]["sessionId"].as_str().unwrap_or("").to_owned();
                        if let Some(m) = v["data"]["model"]["id"].as_str() {
                            self.model = m.to_owned();
                        }
                        if let Some(w) = v["data"]["model"]["contextWindow"].as_u64() {
                            self.turn.context_window = Some(w);
                        }
                        if !self.announced {
                            self.announced = true;
                            out.push(AgentEvent::SessionStarted { native_id: self.session_id.clone(), model: self.model.clone() });
                        }
                    }
                    ("get_session_stats", STATS_ID) if ok => {
                        if let Some(c) = v["data"]["cost"].as_f64() {
                            self.cum_cost = c;
                            self.cost_seen = true;
                        }
                    }
                    ("prompt" | "steer" | "follow_up", _) if !ok => {
                        // Rejected before acceptance: there will be no run for it.
                        let err = v["error"].as_str().unwrap_or("the prompt was rejected").to_owned();
                        if !self.in_turn {
                            self.begin(&mut out);
                            self.end(EndReason::Error(err), &mut out);
                        } else {
                            out.push(AgentEvent::Stderr { line: format!("pi rejected a queued message: {err}") });
                        }
                    }
                    (_, _) if !ok => out.push(AgentEvent::Raw { line: clip(line, 2000) }),
                    _ => {}
                }
            }
            "agent_start" => self.begin(&mut out),
            "message_update" => {
                let ev = &v["assistantMessageEvent"];
                let block = ev["contentIndex"].as_u64().unwrap_or(0) as u32;
                match ev["type"].as_str().unwrap_or("") {
                    "text_delta" => {
                        self.begin(&mut out);
                        out.push(AgentEvent::TextDelta { block, text: ev["delta"].as_str().unwrap_or("").to_owned() });
                    }
                    "thinking_delta" => out.push(AgentEvent::ThinkingDelta { block, text: ev["delta"].as_str().unwrap_or("").to_owned() }),
                    _ => {}
                }
            }
            "message_end" if v["message"]["role"] == "assistant" => {
                let m = &v["message"];
                self.begin(&mut out);
                let mut blocks = Vec::new();
                let mut text = String::new();
                for b in m["content"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
                    match b["type"].as_str().unwrap_or("") {
                        "text" => {
                            let t = b["text"].as_str().unwrap_or("").to_owned();
                            text.push_str(&t);
                            blocks.push(Block::Text { text: t });
                        }
                        "thinking" => blocks.push(Block::Thinking { text: b["thinking"].as_str().or(b["text"].as_str()).unwrap_or("").to_owned() }),
                        "toolCall" => blocks.push(Block::ToolUse { id: b["id"].as_str().unwrap_or("").to_owned(), name: b["name"].as_str().unwrap_or("").to_owned(), input: b["arguments"].clone() }),
                        _ => {}
                    }
                }
                if !text.trim().is_empty() {
                    self.final_text = text;
                }
                // Usage is per assistant message here: sum it over the turn.
                let u = &m["usage"];
                self.turn.input += u["input"].as_u64().unwrap_or(0);
                self.turn.output += u["output"].as_u64().unwrap_or(0);
                self.turn.cache_read += u["cacheRead"].as_u64().unwrap_or(0);
                self.turn.cache_write += u["cacheWrite"].as_u64().unwrap_or(0);
                if let Some(c) = u["cost"]["total"].as_f64() {
                    self.cum_cost += c;
                    self.cost_seen = true;
                }
                if let Some(model) = m["model"].as_str() {
                    self.model = model.to_owned();
                }
                match m["stopReason"].as_str().unwrap_or("") {
                    "error" => self.error = Some(m["errorMessage"].as_str().unwrap_or("the provider returned an error").to_owned()),
                    "aborted" => {}
                    _ => self.error = None,
                }
                if !blocks.is_empty() {
                    out.push(AgentEvent::Message { blocks });
                }
            }
            "tool_execution_start" => out.push(AgentEvent::ToolStarted { id: v["toolCallId"].as_str().unwrap_or("").to_owned(), name: v["toolName"].as_str().unwrap_or("").to_owned(), input: v["args"].clone() }),
            "tool_execution_end" => out.push(AgentEvent::ToolFinished { id: v["toolCallId"].as_str().unwrap_or("").to_owned(), is_error: v["isError"].as_bool().unwrap_or(false), excerpt: clip(&text_of_result(&v["result"]), 2000) }),
            "auto_retry_start" => out.push(AgentEvent::Stderr { line: format!("pi is retrying (attempt {}): {}", v["attempt"], v["errorMessage"].as_str().unwrap_or("")) }),
            "auto_retry_end" if v["success"] == false => self.error = Some(v["finalError"].as_str().unwrap_or("retries exhausted").to_owned()),
            "extension_error" => out.push(AgentEvent::Stderr { line: clip(line, 500) }),
            // `agent_end` closes one low-level run; retries, steering and follow-ups may still
            // follow. Only `agent_settled` means pi will not continue by itself.
            "agent_settled" => {
                self.begin(&mut out);
                let reason = if v["aborted"].as_bool().unwrap_or(false) {
                    EndReason::Interrupted
                } else {
                    match self.error.take() {
                        Some(e) if is_usage_limit(&e) => EndReason::UsageLimit { resets_at: None },
                        Some(e) => EndReason::Error(e),
                        None => EndReason::Completed,
                    }
                };
                self.end(reason, &mut out);
            }
            "agent_end" | "turn_start" | "turn_end" | "message_start" | "message_end" | "tool_execution_update" | "queue_update" | "session_info_changed" | "thinking_level_changed" | "compaction_start" | "compaction_end" | "entry_appended" => {}
            _ => out.push(AgentEvent::Raw { line: clip(line, 2000) }),
        }
        out
    }

    /// The process is gone. If a turn was still open (or one was expected), say so.
    pub fn finish(&mut self, code: Option<i32>, stderr_tail: &[String], expecting_turn: bool) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        if self.in_turn || expecting_turn {
            self.begin(&mut out);
            let last = stderr_tail.iter().rev().find(|l| !l.trim().is_empty()).cloned().unwrap_or_default();
            let code = code.map(|c| c.to_string()).unwrap_or_else(|| "signal".into());
            let msg = if last.is_empty() { format!("process exited (code {code}) before the turn finished") } else { format!("process exited (code {code}) before the turn finished: {last}") };
            self.end(EndReason::Error(msg), &mut out);
        }
        out
    }
}

// ---------------------------------------------------------------------------------------------
// Provider
// ---------------------------------------------------------------------------------------------

fn with_role(env: &[(String, String)], role: &str) -> Vec<(String, String)> {
    let mut env = env.to_vec();
    if !env.iter().any(|(k, _)| k == "LOOM_ROLE") {
        env.push(("LOOM_ROLE".to_string(), role.to_string()));
    }
    env
}

impl Provider for Pi {
    fn id(&self) -> &'static str {
        "pi"
    }

    fn probe(&self) -> Probe {
        let mut p = Probe { provider: "pi".into(), ..Default::default() };
        let Some(bin) = &self.bin else {
            p.problems.push("not installed".into());
            return p;
        };
        p.path = Some(bin.path.clone());
        p.source = bin.source.clone();
        if !resolve::is_executable(&bin.path) {
            p.problems.push(format!("not an executable file: {}", bin.path.display()));
            return p;
        }
        match proc::run_capture(&bin.path, &["--version"], Duration::from_secs(20)) {
            Ok((_, out)) => p.version = out.lines().map(str::trim).find(|l| !l.is_empty()).map(str::to_string),
            Err(e) => {
                p.problems.push(format!("--version failed: {e}"));
                return p;
            }
        }
        // Readiness of the provider Loom's model aliases map to. Only the status word is read;
        // `--credentials` is never passed, so no token is printed or kept.
        match proc::run_capture(&bin.path, &["auth", "check", "--provider", "anthropic", "--json", "--no-refresh"], Duration::from_secs(20)) {
            Ok((_, out)) => {
                let status = out.lines().find_map(|l| serde_json::from_str::<Value>(l.trim()).ok()).and_then(|v| v["status"].as_str().map(str::to_owned));
                match status.as_deref() {
                    Some("ready") => p.signed_in = Some(true),
                    Some(other) => {
                        p.signed_in = Some(false);
                        p.problems.push(format!("the anthropic provider is {other} (run `pi auth login anthropic`)"));
                    }
                    None => p.problems.push("could not determine sign-in state".into()),
                }
            }
            Err(e) => p.problems.push(format!("auth check failed: {e}")),
        }
        p
    }

    fn caps(&self) -> Caps {
        Caps { structured_output: false, permission_prompts: false, steer_mid_turn: true, efforts: &["off", "minimal", "low", "medium", "high", "xhigh", "max"], cost_reported: true }
    }

    fn oneshot(&self, spec: &Oneshot, sink: &mut dyn FnMut(AgentEvent), on_spawn: &mut dyn FnMut(Arc<dyn Cancel>)) -> anyhow::Result<TurnEnd> {
        let system = match &spec.system_prompt_file {
            Some(f) => Some(std::fs::read_to_string(f).map_err(|e| anyhow::anyhow!("read {}: {e}", f.display()))?),
            None => None,
        };
        let spawn = SpawnSpec { bin: self.bin_path()?, args: oneshot_argv(spec, system.as_deref()), cwd: Some(spec.cwd.clone()), env: with_role(&spec.env, "coordinator"), path_env: None };
        let Spawned { proc, mut stdin, stdout, stderr } = proc::spawn(&spawn)?;
        let cancel = Arc::new(OneshotCancel { proc: proc.clone(), cancelled: AtomicBool::new(false) });
        on_spawn(cancel.clone());
        let prompt = spec.prompt.clone();
        std::thread::spawn(move || {
            let _ = stdin.write_all(prompt.as_bytes());
            drop(stdin);
        });

        let (tx, rx) = mpsc::channel::<AgentEvent>();
        let handler = Handler { parser: PiParser::new(), shared: None };
        let reader = proc::pump(proc.clone(), stdout, stderr, Box::new(handler), Box::new(move |ev| drop(tx.send(ev))));
        let deadline = Instant::now() + Duration::from_secs(if spec.timeout_secs == 0 { 120 } else { spec.timeout_secs });
        let mut timed_out = false;
        let mut end: Option<(EndReason, String)> = None;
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
                AgentEvent::TurnEnded { reason: EndReason::Error(_), final_text, structured } if end.is_none() && (timed_out || cancel.cancelled.load(Ordering::SeqCst)) => {
                    AgentEvent::TurnEnded { reason: if timed_out { EndReason::Error("timeout".into()) } else { EndReason::Interrupted }, final_text, structured }
                }
                other => other,
            };
            match &ev {
                AgentEvent::Usage(u) => usage = u.clone(),
                AgentEvent::TurnEnded { reason, final_text, .. } if end.is_none() => end = Some((reason.clone(), final_text.clone())),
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
        let (reason, final_text) = end.unwrap_or_else(|| (EndReason::Error(if timed_out { "timeout".into() } else { "no result".into() }), String::new()));
        Ok(TurnEnd { reason, final_text, structured: None, usage, exit_code })
    }

    fn open(&self, spec: &SessionSpec, sink: EventSink) -> anyhow::Result<Box<dyn Session>> {
        if spec.native_id.trim().is_empty() {
            anyhow::bail!("SessionSpec.native_id is empty");
        }
        if spec.session_file.is_none() {
            let _ = std::fs::create_dir_all(session_dir(spec));
        }
        let spawn = SpawnSpec { bin: self.bin_path()?, args: thread_argv(spec), cwd: Some(spec.cwd.clone()), env: with_role(&spec.env, "thread"), path_env: None };
        let Spawned { proc, stdin, stdout, stderr } = proc::spawn(&spawn)?;
        let shared = Arc::new(Shared { stdin: Mutex::new(Some(stdin)), in_turn: AtomicBool::new(false), sent: AtomicU64::new(0), seq: AtomicU64::new(0) });
        // Learn the session id and model, and seed the cumulative cost, before the first prompt.
        shared.write_line(&json!({"id": STATE_ID, "type": "get_state"}))?;
        shared.write_line(&json!({"id": STATS_ID, "type": "get_session_stats"}))?;
        let handler = Handler { parser: PiParser::new(), shared: Some(shared.clone()) };
        let reader = proc::pump(proc.clone(), stdout, stderr, Box::new(handler), sink);
        Ok(Box::new(PiSession { proc, shared, reader: Some(reader) }))
    }

    fn session_store(&self) -> Option<crate::sessions::SessionStore> {
        let root = self.store.clone().or_else(|| crate::sessions::default_root(crate::sessions::StoreKind::Pi))?;
        // `--session <file>` continues a stored session in that same file (verified with pi 1.7.0).
        Some(crate::sessions::SessionStore { kind: crate::sessions::StoreKind::Pi, root, resumes: true })
    }
}

struct OneshotCancel {
    proc: Arc<Proc>,
    cancelled: AtomicBool,
}

impl Cancel for OneshotCancel {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.proc.terminate_async();
    }
}

struct Shared {
    stdin: Mutex<Option<ChildStdin>>,
    in_turn: AtomicBool,
    sent: AtomicU64,
    seq: AtomicU64,
}

impl Shared {
    fn write_line(&self, value: &Value) -> anyhow::Result<()> {
        let mut guard = self.stdin.lock().unwrap();
        let Some(stdin) = guard.as_mut() else { anyhow::bail!("session is closed") };
        let mut line = serde_json::to_vec(value)?;
        line.push(b'\n');
        stdin.write_all(&line).and_then(|_| stdin.flush()).map_err(|e| anyhow::anyhow!("pi is not accepting input: {e}"))
    }
}

struct Handler {
    parser: PiParser,
    shared: Option<Arc<Shared>>,
}

impl LineHandler for Handler {
    fn line(&mut self, line: &str) -> Vec<AgentEvent> {
        let events = self.parser.feed_line(line);
        if let Some(shared) = &self.shared {
            // `send` raises the flag the moment a prompt is written. Only a turn that actually
            // ended lowers it: pi answers the prompt command before its run starts, and a line
            // in that gap must not make the next message look like the start of a new run (pi
            // rejects a prompt without `streamingBehavior` while it is streaming).
            if self.parser.in_turn() {
                shared.in_turn.store(true, Ordering::SeqCst);
            } else if events.iter().any(|e| matches!(e, AgentEvent::TurnEnded { .. })) {
                shared.in_turn.store(false, Ordering::SeqCst);
            }
        }
        events
    }

    fn eof(&mut self, code: Option<i32>, stderr_tail: &[String]) -> Vec<AgentEvent> {
        let expecting = match &self.shared {
            Some(shared) => shared.sent.load(Ordering::SeqCst) > self.parser.turns_ended(),
            None => self.parser.turns_ended() == 0,
        };
        self.parser.finish(code, stderr_tail, expecting)
    }
}

pub struct PiSession {
    proc: Arc<Proc>,
    shared: Arc<Shared>,
    reader: Option<JoinHandle<()>>,
}

impl Session for PiSession {
    fn send(&mut self, text: &str, mode: Delivery) -> anyhow::Result<()> {
        if !self.proc.is_alive() {
            anyhow::bail!("pi process has exited");
        }
        let n = self.shared.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let mut cmd = json!({"id": format!("loom-p-{n}"), "type": "prompt", "message": text});
        // Mid-run pi requires the caller to say how to queue the message. It then becomes part of
        // the same settled run, so it does not count as another expected turn.
        if self.shared.in_turn.load(Ordering::SeqCst) {
            cmd["streamingBehavior"] = json!(if mode == Delivery::FollowUp { "followUp" } else { "steer" });
        } else {
            self.shared.sent.fetch_add(1, Ordering::SeqCst);
            self.shared.in_turn.store(true, Ordering::SeqCst);
        }
        self.shared.write_line(&cmd)
    }

    fn answer_permission(&mut self, _req: &str, _decision: Decision) -> anyhow::Result<()> {
        anyhow::bail!("pi has no permission prompts")
    }

    fn interrupt(&mut self) -> anyhow::Result<()> {
        let n = self.shared.seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.shared.write_line(&json!({"id": format!("loom-abort-{n}"), "type": "abort"}))
    }

    fn close(&mut self) {
        // Closing stdin asks pi for an orderly shutdown.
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

impl Drop for PiSession {
    fn drop(&mut self) {
        self.shared.stdin.lock().unwrap().take();
        self.proc.terminate();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(p: &mut PiParser, lines: &[&str]) -> Vec<AgentEvent> {
        lines.iter().flat_map(|l| p.feed_line(l)).collect()
    }

    #[test]
    fn a_plain_turn_maps_to_started_deltas_message_usage_end() {
        let mut p = PiParser::new();
        let evs = feed(&mut p, &[
            r#"{"id":"loom-state","type":"response","command":"get_state","success":true,"data":{"model":{"id":"claude-haiku-5-5","contextWindow":1000000},"sessionId":"t-0001","sessionFile":"/x/s.jsonl"}}"#,
            r#"{"id":"loom-stats","type":"response","command":"get_session_stats","success":true,"data":{"cost":0.5}}"#,
            r#"{"id":"loom-p-1","type":"response","command":"prompt","success":true,"data":{"disposition":"started"}}"#,
            r#"{"type":"agent_start"}"#,
            r#"{"type":"turn_start"}"#,
            r#"{"type":"message_update","usage":{},"assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"PO"}}"#,
            r#"{"type":"message_update","usage":{},"assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"NG"}}"#,
            r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"PONG"}],"model":"claude-haiku-5-5","usage":{"input":4,"output":5,"cacheRead":0,"cacheWrite":1915,"cost":{"total":0.25}},"stopReason":"stop"}}"#,
            r#"{"type":"agent_end","messages":[],"willRetry":false}"#,
            r#"{"type":"agent_settled","aborted":false}"#,
        ]);
        assert_eq!(evs[0], AgentEvent::SessionStarted { native_id: "t-0001".into(), model: "claude-haiku-5-5".into() });
        assert_eq!(evs[1], AgentEvent::TurnStarted);
        assert_eq!(evs[2], AgentEvent::TextDelta { block: 0, text: "PO".into() });
        assert!(matches!(&evs[4], AgentEvent::Message { blocks } if blocks == &vec![Block::Text { text: "PONG".into() }]));
        let AgentEvent::Usage(u) = &evs[5] else { panic!("{:?}", evs[5]) };
        assert_eq!((u.input, u.output, u.cache_write), (4, 5, 1915));
        // Cumulative for the session: the 0.5 it had before this process plus this message.
        assert_eq!(u.cost_total_usd, Some(0.75));
        assert_eq!(evs[6], AgentEvent::TurnEnded { reason: EndReason::Completed, final_text: "PONG".into(), structured: None });
        assert_eq!(p.turns_ended(), 1);
        assert!(!p.in_turn());
    }

    #[test]
    fn tools_abort_errors_and_rejections() {
        let mut p = PiParser::new();
        let evs = feed(&mut p, &[
            r#"{"type":"agent_start"}"#,
            r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"toolCall","id":"c1","name":"bash","arguments":{"command":"ls"}}],"usage":{"input":1,"output":1},"stopReason":"toolUse"}}"#,
            r#"{"type":"tool_execution_start","toolCallId":"c1","toolName":"bash","args":{"command":"ls"}}"#,
            r#"{"type":"tool_execution_end","toolCallId":"c1","toolName":"bash","result":{"content":[{"type":"text","text":"a.txt"}]},"isError":false}"#,
            r#"{"type":"agent_settled","aborted":true}"#,
        ]);
        assert!(evs.iter().any(|e| matches!(e, AgentEvent::ToolStarted { name, .. } if name == "bash")));
        assert!(evs.iter().any(|e| matches!(e, AgentEvent::ToolFinished { excerpt, is_error: false, .. } if excerpt == "a.txt")));
        assert!(matches!(evs.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Interrupted, .. })));

        let evs = feed(&mut p, &[
            r#"{"type":"agent_start"}"#,
            r#"{"type":"message_end","message":{"role":"assistant","content":[],"usage":{},"stopReason":"error","errorMessage":"529 overloaded"}}"#,
            r#"{"type":"agent_settled","aborted":false}"#,
        ]);
        assert!(matches!(evs.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Error(e), .. }) if e == "529 overloaded"));

        let evs = feed(&mut p, &[r#"{"id":"loom-p-9","type":"response","command":"prompt","success":false,"error":"No model selected"}"#]);
        assert!(matches!(evs.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Error(e), .. }) if e == "No model selected"));
        assert!(matches!(p.feed_line("not json").as_slice(), [AgentEvent::Raw { .. }]));
        assert!(matches!(p.feed_line(r#"{"type":"brand_new_event"}"#).as_slice(), [AgentEvent::Raw { .. }]));
    }

    #[test]
    fn a_process_that_dies_mid_turn_ends_the_turn_with_an_error() {
        let mut p = PiParser::new();
        feed(&mut p, &[r#"{"type":"agent_start"}"#]);
        let evs = p.finish(Some(1), &["boom".to_owned()], false);
        assert!(matches!(evs.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Error(e), .. }) if e.contains("boom")));
        assert!(p.finish(Some(0), &[], false).is_empty(), "an idle exit is silent");
    }

    #[test]
    fn argv_for_threads_and_one_shots() {
        let spec = SessionSpec { native_id: "abc".into(), cwd: "/w".into(), model: "haiku".into(), effort: "low".into(), brief_file: Some("/t/t-0001/brief.md".into()), name: "Demo/t-0001".into(), ..SessionSpec::default() };
        let a = thread_argv(&spec);
        let has = |x: &str, y: &str| a.windows(2).any(|w| w[0] == x && w[1] == y);
        assert!(has("--mode", "rpc") && has("--session-id", "abc") && has("--session-dir", "/t/t-0001/pi-sessions"));
        assert!(has("--model", "anthropic/claude-haiku-5-5") && has("--thinking", "low") && has("--append-system-prompt", "/t/t-0001/brief.md"));
        let o = oneshot_argv(&Oneshot { model: "openai/gpt-x".into(), effort: "weird".into(), tools: vec![], ..Oneshot::default() }, Some("SYS"));
        assert!(o.contains(&"--no-tools".to_owned()) && o.contains(&"--no-session".to_owned()));
        assert!(o.windows(2).any(|w| w[0] == "--model" && w[1] == "openai/gpt-x") && !o.contains(&"--thinking".to_owned()));
        assert_eq!(model_arg(""), None);
    }

    #[test]
    fn a_missing_binary_reports_not_installed() {
        let pi = Pi { bin: None, store: None };
        assert_eq!(pi.probe().problems, vec!["not installed".to_string()]);
        assert!(!pi.caps().structured_output && !pi.caps().permission_prompts);
        assert!(pi.open(&SessionSpec { native_id: "x".into(), ..SessionSpec::default() }, Box::new(|_| {})).is_err());
    }
}
