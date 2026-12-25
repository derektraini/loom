//! pi flavour of fakeagent: `--mode rpc` (long-lived JSONL commands and events) and
//! `--mode json` (one-shot). Record shapes follow pi-coding-agent 1.7.0's `docs/rpc.md` and
//! `docs/json.md`, checked against a live capture (`fixtures/pi/`). The same scenario file
//! drives it; pi has no permission prompts and no schema output, so `ask_permission` is ignored
//! and an `envelope` outcome is written as a fenced JSON block.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, Read, Write};
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::scenario::Scenario;
use crate::store::{InvocationLog, SessionState, write_file};

fn arg_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].as_str())
}

fn emit(v: Value) {
    let mut out = std::io::stdout().lock();
    let _ = serde_json::to_writer(&mut out, &v);
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

enum Input {
    Line(Value),
    Eof,
}

/// How a step or a turn body ended.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
    /// Go on with the next step.
    Next,
    /// An abort arrived: settle the run as aborted.
    Abort,
    /// The run ends here (an error stop): settle without taking queued messages.
    End,
}

/// Split into about `n` pieces on char boundaries (how the API streams a block).
fn chunks(text: &str, n: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return Vec::new();
    }
    let size = chars.len().div_ceil(n.max(1));
    chars.chunks(size).map(|c| c.iter().collect()).collect()
}

struct Pi {
    log: InvocationLog,
    scenario: Scenario,
    state: SessionState,
    role: String,
    session_id: String,
    model: String,
    model_provider: String,
    thinking_level: String,
    rx: Option<Receiver<Input>>,
    /// Prompts sent while idle: each starts a run.
    queue: VecDeque<String>,
    /// Messages sent mid-run with `streamingBehavior: "steer"` (or the `steer` command). Like
    /// real pi 1.7 (`fixtures/pi/pi-1.7.0-rpc-steer.capture.txt`), they are taken into the same
    /// run: at the next tool boundary, or as an extra inner turn when the run would end.
    steers: VecDeque<String>,
    /// Messages sent mid-run with `streamingBehavior: "followUp"`: taken when the run would end.
    follow_ups: VecDeque<String>,
    eof: bool,
    abort: bool,
    exit_code: i32,
    /// The session's record file (`--session <file>`, or a new file in a store named with
    /// `PI_CODING_AGENT_DIR`), appended per turn like the real CLI's.
    record: Option<std::path::PathBuf>,
    current: String,
    reply: String,
    cost_before: f64,
    ui_responses: HashMap<String, Value>,
    ui_seq: u64,
    /// The worker extension file (`--extension`), for steps with `via_extension`.
    extension: Option<std::path::PathBuf>,
}

fn spawn_stdin_reader() -> Receiver<Input> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Value>(&line) {
                Ok(v) => {
                    if tx.send(Input::Line(v)).is_err() {
                        return;
                    }
                }
                Err(e) => emit(json!({"type": "response", "command": "parse", "success": false, "error": format!("Failed to parse command: {e}")})),
            }
        }
        let _ = tx.send(Input::Eof);
    });
    rx
}

fn log_startup(log: &mut InvocationLog, args: &[String], role: &str, session_id: &str, resumed: bool) {
    log.set("provider", json!("pi"));
    log.set("role", json!(role));
    log.set("session_id", json!(session_id));
    log.set("structured", json!(std::env::var_os("LOOM_RESPONSE_SCHEMA_FILE").is_some_and(|v| !v.is_empty())));
    if let Some(sys) = arg_value(args, "--system-prompt") {
        log.set("system_prompt", json!(sys));
    }
    if let Some(t) = arg_value(args, "--tools") {
        log.set("tools", json!(t));
    }
    if let Ok(cap) = std::env::var("LOOM_ONESHOT_MAX_TOOL_TURNS")
        && let Ok(n) = cap.parse::<u32>()
    {
        log.set("max_tool_turns", json!(n));
    }
    // `--session-id` opens the existing session or creates it: "resume" is simply "it existed".
    log.set("resume", json!(resumed));
}

fn init_pi(args: &[String]) -> Result<(Pi, bool), i32> {
    let mut log = InvocationLog::open(args);
    let scenario = Scenario::load().map_err(|e| {
        eprintln!("fakeagent: {e}");
        2
    })?;
    let rpc = arg_value(args, "--mode") == Some("rpc");
    let role = std::env::var("LOOM_ROLE").ok().filter(|r| !r.is_empty()).unwrap_or_else(|| if rpc { "thread" } else { "coordinator" }.to_string());
    // `--session <file>` opens that record and continues it (verified against pi 1.7.0: same file,
    // appended; cumulative cost continues). A record this fake never ran is taken as it is.
    let opened = arg_value(args, "--session").map(std::path::PathBuf::from);
    let from_record = opened.as_deref().and_then(loom_fakeagent::native::read_pi);
    if opened.is_some() && from_record.is_none() {
        eprintln!("Error: session not found or unreadable: {}", opened.as_deref().map(|p| p.display().to_string()).unwrap_or_default());
        return Err(1);
    }
    let session_id = from_record.as_ref().map(|r| r.id.clone()).or_else(|| arg_value(args, "--session-id").map(str::to_owned)).unwrap_or_else(|| format!("pi-fake-{:06}", log.n.max(1)));
    let full_model = arg_value(args, "--model").unwrap_or("anthropic/pi-fake-1");
    let (model_provider, model) = match full_model.split_once('/') {
        Some((p, m)) => (p.to_owned(), m.to_owned()),
        None => ("anthropic".to_owned(), full_model.to_owned()),
    };
    let thinking_level = arg_value(args, "--thinking").unwrap_or("low").to_owned();
    let mut state = SessionState::load(&session_id);
    if let (Some(r), false) = (&from_record, state.existed) {
        state.turns = r.user_messages;
        state.cost = r.cost;
        state.existed = true;
        state.save();
    }
    let store = std::env::var_os("PI_CODING_AGENT_DIR").filter(|d| !d.is_empty()).map(std::path::PathBuf::from);
    let record = match (&opened, &store) {
        (Some(file), _) => Some(file.clone()),
        (None, Some(root)) if rpc && arg_value(args, "--session-dir").is_none() && !args.iter().any(|a| a == "--no-session") => {
            let cwd = std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default();
            Some(loom_fakeagent::native::new_pi_session(root, &cwd, &session_id))
        }
        _ => None,
    };
    log_startup(&mut log, args, &role, &session_id, state.existed);
    let pi = Pi { log, scenario, state, role, session_id, model, model_provider, thinking_level, rx: None, queue: VecDeque::new(), steers: VecDeque::new(), follow_ups: VecDeque::new(), eof: false, abort: false, exit_code: 0, record, current: String::new(), reply: String::new(), cost_before: 0.0, ui_responses: HashMap::new(), ui_seq: 0, extension: arg_value(args, "--extension").map(std::path::PathBuf::from) };
    Ok((pi, rpc))
}

fn run_json_mode(pi: &mut Pi, args: &[String]) {
    // JSON mode: piped stdin is prepended to the first prompt argument.
    let mut prompt = String::new();
    let _ = std::io::stdin().lock().read_to_string(&mut prompt);
    if let Some(i) = args.iter().position(|a| a == "--") {
        let rest = args[i + 1..].join(" ");
        if !rest.is_empty() {
            prompt.push('\n');
            prompt.push_str(&rest);
        }
    }
    pi.log.set("prompt", json!(prompt));
    emit(json!({"type": "session", "version": 3, "id": pi.session_id, "timestamp": "2026-11-29T00:00:00.000Z", "cwd": std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default()}));
    pi.eof = true;
    pi.turn(prompt);
}

pub fn run(args: &[String]) -> i32 {
    let (mut pi, rpc) = match init_pi(args) {
        Ok(pair) => pair,
        Err(code) => return code,
    };
    if rpc {
        if !pi.state.existed && arg_value(args, "--session-id").is_some() && pi.record.is_none() {
            eprintln!("Warning: No project session found with id '{}'; creating a new session with that id.", pi.session_id);
        }
        pi.rx = Some(spawn_stdin_reader());
        pi.rpc_loop();
    } else {
        run_json_mode(&mut pi, args);
    }
    pi.exit_code
}

impl Pi {
    fn respond(&self, cmd: &Value, data: Value) {
        let mut r = json!({"type": "response", "command": cmd["type"], "success": true, "data": data});
        if let Some(id) = cmd.get("id") {
            r["id"] = id.clone();
        }
        emit(r);
    }

    fn respond_error(&self, cmd: &Value, command: &str, error: String) {
        let mut r = json!({"type": "response", "command": command, "success": false, "error": error});
        if let Some(id) = cmd.get("id") {
            r["id"] = id.clone();
        }
        emit(r);
    }

    fn absorb_available_models(&self, v: &Value) {
        self.respond(v, json!({"models": [
            {"id": "claude-opus-5-5", "provider": "anthropic", "reasoning": true, "contextWindow": 1000000, "thinkingLevelMap": {"off": null, "xhigh": "xhigh", "max": "max"}},
            {"id": "claude-haiku-5-5", "provider": "anthropic", "reasoning": true, "contextWindow": 1000000, "thinkingLevelMap": {"xhigh": "xhigh", "max": "max"}},
            {"id": "gemini-4-argon", "provider": "google", "reasoning": true, "contextWindow": 1000000, "thinkingLevelMap": {"off": null, "minimal": null, "low": "low", "medium": "medium", "high": "high", "xhigh": "high", "max": null}},
            {"id": "gemini-no-think", "provider": "google", "reasoning": false, "contextWindow": 128000}
        ]}));
    }

    fn absorb_set_model(&mut self, v: &Value) {
        self.model_provider = v["provider"].as_str().unwrap_or(&self.model_provider).to_owned();
        self.model = v["modelId"].as_str().unwrap_or(&self.model).to_owned();
        let clamped = self.clamp_thinking(&self.thinking_level);
        let changed = clamped != self.thinking_level;
        self.thinking_level = clamped;
        self.log.push("model_changes", json!({"provider": self.model_provider, "modelId": self.model, "thinkingLevel": self.thinking_level}));
        self.respond(v, self.model_obj());
        if changed {
            emit(json!({"type": "thinking_level_changed", "level": self.thinking_level}));
        }
    }

    fn absorb_set_thinking(&mut self, v: &Value) {
        let req = v["level"].as_str().unwrap_or("low");
        let clamped = self.clamp_thinking(req);
        let changed = clamped != self.thinking_level;
        self.thinking_level = clamped;
        self.log.push("thinking_changes", json!({"requested": req, "applied": self.thinking_level}));
        self.respond(v, json!(null));
        if changed {
            emit(json!({"type": "thinking_level_changed", "level": self.thinking_level}));
        }
    }

    fn absorb_message(&mut self, v: &Value, in_turn: bool) {
        let text = v["message"].as_str().unwrap_or("").to_owned();
        // A prompt that was accepted but whose run has not begun yet counts as streaming:
        // real pi starts the run as soon as it accepts the prompt.
        let streaming = in_turn || !self.queue.is_empty();
        if streaming && v["type"] == "prompt" && v["streamingBehavior"].is_null() {
            self.respond_error(v, "prompt", "Agent is streaming; specify streamingBehavior".to_owned());
            return;
        }
        if streaming {
            let follow_up = v["type"] == "follow_up" || (v["type"] == "prompt" && v["streamingBehavior"] == "followUp");
            if follow_up {
                self.follow_ups.push_back(text);
            } else {
                self.steers.push_back(text);
            }
            self.queue_update();
        } else {
            self.queue.push_back(text);
        }
        self.respond(v, json!({"disposition": if streaming { "queued" } else { "started" }}));
    }

    /// Handle one stdin record.
    fn absorb(&mut self, v: Value, in_turn: bool) {
        self.log.push("stdin", v.clone());
        match v["type"].as_str().unwrap_or("") {
            "get_state" => self.respond(&v, json!({
                "model": self.model_obj(),
                "thinkingLevel": self.thinking_level,
                "isStreaming": in_turn,
                "sessionId": self.session_id,
                "sessionFile": self.record.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| format!("/fake/{}.jsonl", self.session_id)),
                "messageCount": self.state.turns * 2
            })),
            "get_available_models" => self.absorb_available_models(&v),
            "get_available_thinking_levels" => self.respond(&v, json!({"levels": self.thinking_levels()})),
            "set_model" => self.absorb_set_model(&v),
            "set_thinking_level" => self.absorb_set_thinking(&v),
            "get_session_stats" => self.respond(&v, json!({"sessionId": self.session_id, "tokens": {"input": 100 * self.state.turns, "output": 20 * self.state.turns, "cacheRead": 1000 * self.state.turns, "cacheWrite": 50 * self.state.turns}, "cost": self.state.cost})),
            "prompt" | "steer" | "follow_up" => self.absorb_message(&v, in_turn),
            "abort" => {
                // A prompt accepted but not yet started is part of the run being aborted.
                self.abort = in_turn || !self.queue.is_empty();
                self.respond(&v, json!(null));
            }
            "extension_ui_response" => {
                if let Some(id) = v["id"].as_str() {
                    self.ui_responses.insert(id.to_owned(), v);
                }
            }
            other => self.respond_error(&v, other, format!("fakeagent does not implement `{other}`")),
        }
    }

    /// Drain stdin for up to `wait`. Returns false once an abort arrived.
    fn pump(&mut self, wait: Duration, in_turn: bool) -> bool {
        let deadline = Instant::now() + wait;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let got = match &self.rx {
                Some(rx) => rx.recv_timeout(left.max(Duration::from_millis(1))),
                None => {
                    std::thread::sleep(left);
                    return true;
                }
            };
            match got {
                Ok(Input::Line(v)) => self.absorb(v, in_turn),
                Ok(Input::Eof) => self.eof = true,
                Err(_) => {}
            }
            if self.abort {
                return false;
            }
            // Idle: start an accepted prompt at once, as real pi does, so an abort that follows
            // it closely finds a run to abort.
            if Instant::now() >= deadline || (self.eof && !in_turn) || (!in_turn && !self.queue.is_empty()) {
                return true;
            }
        }
    }

    fn rpc_loop(&mut self) {
        loop {
            if let Some(text) = self.queue.pop_front() {
                self.turn(text);
                continue;
            }
            if self.eof {
                return;
            }
            self.pump(Duration::from_millis(50), false);
        }
    }

    fn model_obj(&self) -> Value {
        let lower = self.model.to_ascii_lowercase();
        if lower.contains("no-think") {
            json!({"id": self.model, "provider": self.model_provider, "reasoning": false, "contextWindow": 128000})
        } else if lower.contains("argon") {
            json!({"id": self.model, "provider": self.model_provider, "reasoning": true, "contextWindow": 1000000, "thinkingLevelMap": {"off": null, "minimal": null, "low": "low", "medium": "medium", "high": "high", "xhigh": "high", "max": null}})
        } else {
            json!({"id": self.model, "provider": self.model_provider, "reasoning": true, "contextWindow": 1000000, "thinkingLevelMap": {"xhigh": "xhigh", "max": "max"}})
        }
    }

    fn thinking_levels(&self) -> Vec<&'static str> {
        let lower = self.model.to_ascii_lowercase();
        if lower.contains("no-think") {
            vec!["off"]
        } else if lower.contains("argon") {
            vec!["low", "medium", "high", "xhigh"]
        } else {
            vec!["off", "minimal", "low", "medium", "high", "xhigh", "max"]
        }
    }

    fn clamp_thinking(&self, level: &str) -> String {
        const ALL: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];
        let avail = self.thinking_levels();
        if avail.contains(&level) {
            return level.to_owned();
        }
        let Some(idx) = ALL.iter().position(|&l| l == level) else {
            return avail.first().copied().unwrap_or("off").to_owned();
        };
        for &c in &ALL[idx..] {
            if avail.contains(&c) {
                return c.to_owned();
            }
        }
        for &c in ALL[..idx].iter().rev() {
            if avail.contains(&c) {
                return c.to_owned();
            }
        }
        avail.first().copied().unwrap_or("off").to_owned()
    }

    fn usage(&self) -> Value {
        json!({"input": 100, "output": 20, "cacheRead": 1000, "cacheWrite": 50, "totalTokens": 1170, "cost": {"input": 0.0001, "output": 0.0002, "cacheRead": 0.0001, "cacheWrite": 0.0006, "total": 0.001}})
    }

    /// One assistant text message: about three deltas, then the authoritative `message_end`.
    fn say(&mut self, text: &str, stop: &str, error: Option<&str>) {
        emit(json!({"type": "message_start", "message": {"role": "assistant", "content": [], "stopReason": "pending"}}));
        for part in chunks(text, 3) {
            emit(json!({"type": "message_update", "usage": self.usage(), "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": part}}));
        }
        self.say_end(text, stop, error);
    }

    /// Like `say`, but streamed over time: a pause of `delay_ms` after each of the ~3 deltas (as
    /// the claude fake does), staying responsive to stdin. An abort ends the message there.
    fn say_streamed(&mut self, text: &str, delay_ms: u64) -> Flow {
        emit(json!({"type": "message_start", "message": {"role": "assistant", "content": [], "stopReason": "pending"}}));
        let mut acc = String::new();
        for part in chunks(text, 3) {
            emit(json!({"type": "message_update", "usage": self.usage(), "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": part}}));
            acc.push_str(&part);
            if !self.pump(Duration::from_millis(delay_ms), true) {
                self.say_end(&acc, "aborted", None);
                return Flow::Abort;
            }
        }
        self.say_end(text, "stop", None);
        Flow::Next
    }

    fn say_end(&mut self, text: &str, stop: &str, error: Option<&str>) {
        let mut m = json!({"role": "assistant", "content": if text.is_empty() { json!([]) } else { json!([{"type": "text", "text": text}]) }, "api": "anthropic-messages", "provider": "anthropic", "model": self.model, "usage": self.usage(), "stopReason": stop});
        if let Some(e) = error {
            m["errorMessage"] = json!(e);
        }
        self.state.cost += 0.001;
        if !text.is_empty() {
            self.reply = text.to_owned();
        }
        emit(json!({"type": "message_end", "message": m}));
    }

    /// Emit one `loom_respond` structured tool call: `toolcall_start`, ~3 `toolcall_delta` chunks
    /// (`say` first when present), `toolcall_end`, `message_end`, and the terminated `tool_execution_*`.
    fn emit_loom_respond(&mut self, env: &Value, id: &str, delta_ms: u64) {
        let body = if env.get("say").is_some() {
            let mut parts = vec![format!("\"say\":{}", serde_json::to_string(&env["say"]).unwrap_or_else(|_| "\"\"".into()))];
            if let Some(obj) = env.as_object() {
                for (k, v) in obj {
                    if k != "say" {
                        parts.push(format!("{}:{}", serde_json::to_string(k).unwrap_or_else(|_| "\"\"".into()), serde_json::to_string(v).unwrap_or_else(|_| "null".into())));
                    }
                }
            }
            format!("{{{}}}", parts.join(","))
        } else {
            serde_json::to_string(env).unwrap_or_else(|_| "{}".into())
        };
        emit(json!({"type": "message_start", "message": {"role": "assistant", "content": [], "stopReason": "pending"}}));
        emit(json!({"type": "message_update", "usage": self.usage(), "assistantMessageEvent": {"type": "toolcall_start", "contentIndex": 0, "id": id, "toolName": "loom_respond"}}));
        let chars: Vec<char> = body.chars().collect();
        let step = (chars.len() / 3).max(1);
        for chunk in chars.chunks(step) {
            let part: String = chunk.iter().collect();
            emit(json!({"type": "message_update", "usage": self.usage(), "assistantMessageEvent": {"type": "toolcall_delta", "contentIndex": 0, "delta": part}}));
            if delta_ms > 0 {
                std::thread::sleep(Duration::from_millis(delta_ms));
            }
        }
        emit(json!({"type": "message_update", "usage": self.usage(), "assistantMessageEvent": {"type": "toolcall_end", "contentIndex": 0, "toolCall": {"type": "toolCall", "id": id, "name": "loom_respond", "arguments": env}}}));
        self.state.cost += 0.001;
        emit(json!({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "toolCall", "id": id, "name": "loom_respond", "arguments": env}], "api": "anthropic-messages", "provider": "anthropic", "model": self.model, "usage": self.usage(), "stopReason": "toolUse"}}));
        emit(json!({"type": "tool_execution_start", "toolCallId": id, "toolName": "loom_respond", "args": env}));
        emit(json!({"type": "tool_execution_end", "toolCallId": id, "toolName": "loom_respond", "result": {"content": [{"type": "text", "text": "Response recorded."}], "details": {}, "terminate": true}, "isError": true}));
    }

    fn settle(&mut self, aborted: bool) {
        if let Some(path) = &self.record {
            loom_fakeagent::native::pi_turn(path, loom_fakeagent::native::now_secs(), &self.current, &std::mem::take(&mut self.reply), self.state.cost - self.cost_before);
        }
        // A run that was aborted or stopped on an error does not take what was queued in it.
        if !(self.steers.is_empty() && self.follow_ups.is_empty()) {
            let dropped: Vec<String> = self.steers.drain(..).chain(self.follow_ups.drain(..)).collect();
            self.log.push("dropped", json!({"turn": self.state.turns, "texts": dropped}));
            self.queue_update();
        }
        emit(json!({"type": "turn_end", "message": {"role": "assistant"}, "toolResults": []}));
        emit(json!({"type": "agent_end", "messages": [], "willRetry": false}));
        self.state.save();
        emit(json!({"type": "agent_settled", "aborted": aborted}));
        self.abort = false;
    }

    fn queue_update(&self) {
        emit(json!({"type": "queue_update", "steering": self.steers, "followUp": self.follow_ups}));
    }

    /// Take one queued message into the running run as a new inner turn, the way real pi does:
    /// `turn_end`, `turn_start`, the emptied `queue_update`, then the user message.
    fn take(&mut self, text: &str, follow_up: bool, at: &str) {
        emit(json!({"type": "turn_end", "message": {"role": "assistant"}, "toolResults": []}));
        emit(json!({"type": "turn_start"}));
        self.queue_update();
        let msg = json!({"role": "user", "content": [{"type": "text", "text": text}]});
        emit(json!({"type": "message_start", "message": msg}));
        emit(json!({"type": "message_end", "message": msg}));
        self.log.push(if follow_up { "followed_up" } else { "steered" }, json!({"turn": self.state.turns, "text": text, "at": at}));
    }

    /// A tool boundary: take every queued steer into the run. Each gets a short reply, like the
    /// claude fake's `Noted: …`.
    fn take_steers(&mut self) -> Flow {
        if self.rx.is_none() {
            return Flow::Next;
        }
        if !self.pump(Duration::ZERO, true) {
            return Flow::Abort;
        }
        while let Some(text) = self.steers.pop_front() {
            self.take(&text, false, "tool");
            self.say(&format!("Noted: {text}"), "stop", None);
        }
        Flow::Next
    }

    fn rule_for(&mut self, text: &str) -> (Option<usize>, Value) {
        self.scenario.rule_for(&self.role, self.state.turns, text)
    }

    /// One run: `agent_start`, the prompt's rule, then (like real pi) every message queued
    /// during the run as an inner turn of the same run, steers first, then follow-ups. A run
    /// always ends with exactly one `agent_end` / `agent_settled`.
    fn turn(&mut self, text: String) {
        self.current = text.clone();
        self.reply.clear();
        self.cost_before = self.state.cost;
        self.state.turns += 1;
        self.state.save();
        let (index, rule) = self.rule_for(&text);
        self.log.push("turns", json!({"turn": self.state.turns, "rule": index, "text": text}));

        emit(json!({"type": "agent_start"}));
        emit(json!({"type": "turn_start"}));
        emit(json!({"type": "message_end", "message": {"role": "user", "content": [{"type": "text", "text": text}]}}));
        let mut flow = if self.abort { Flow::Abort } else { self.body(&rule) };
        while flow == Flow::Next && self.rx.is_some() {
            if !self.pump(Duration::ZERO, true) {
                flow = Flow::Abort;
                break;
            }
            let (next, follow_up) = match self.steers.pop_front() {
                Some(t) => (t, false),
                None => match self.follow_ups.pop_front() {
                    Some(t) => (t, true),
                    None => break,
                },
            };
            self.take(&next, follow_up, "end");
            let (_, rule) = self.rule_for(&next);
            flow = self.body(&rule);
        }
        self.settle(flow == Flow::Abort);
    }

    /// The work of one rule, inside a run that is already open.
    fn body(&mut self, rule: &Value) -> Flow {
        let delayed = rule["delay_ms"].as_u64().is_none_or(|ms| self.pump(Duration::from_millis(ms), true));
        if !delayed || !rule["wait_for"].as_str().is_none_or(|path| self.pump_until(path)) {
            return Flow::Abort;
        }
        if rule["hang"].as_bool().unwrap_or(false) {
            // `ignore_abort`: hung inside a tool call, so an abort is acknowledged but never
            // ends the turn. Only a signal ends this process.
            if rule["ignore_abort"].as_bool().unwrap_or(false) {
                emit(json!({"type": "tool_execution_start", "toolCallId": "hung-1", "toolName": "write", "args": {"path": "hung.txt"}}));
                emit(json!({"type": "extension_ui_request", "id": "st-hung-1", "method": "setStatus", "statusKey": "__loom_tool_approved__", "statusText": "hung-1"}));
                loop {
                    self.pump(Duration::from_millis(200), true);
                    self.abort = false;
                    if self.eof {
                        std::thread::sleep(Duration::from_millis(200));
                    }
                }
            }
            while self.pump(Duration::from_millis(200), true) {
                if self.eof && self.rx.is_none() {
                    std::thread::sleep(Duration::from_secs(3600));
                }
            }
            return Flow::Abort;
        }
        if let Some(code) = rule["exit_code"].as_i64() {
            std::process::exit(code as i32);
        }
        if let Some(msg) = rule["fail"].as_str() {
            self.say("", "error", Some(msg));
            self.exit_code = 1;
            return Flow::End;
        }
        if let Some(env) = rule.get("envelope") {
            let has_schema = std::env::var_os("LOOM_RESPONSE_SCHEMA_FILE").is_some_and(|v| !v.is_empty());
            if has_schema {
                // `delta_ms`: a pause after each delta, so a test can watch the live text.
                let delta_ms = rule["delta_ms"].as_u64().unwrap_or(0);
                if let Some(first) = rule.get("retry_envelope") {
                    self.emit_loom_respond(first, "call_fake_respond_0", delta_ms);
                }
                self.emit_loom_respond(env, "call_fake_respond_1", delta_ms);
            } else {
                // Plain one-shot without schema: fenced JSON block, `say` first.
                let say = serde_json::to_string(&env["say"]).unwrap_or_else(|_| "\"\"".into());
                let actions = serde_json::to_string(&env["actions"]).unwrap_or_else(|_| "[]".into());
                self.say(&format!("```json\n{{\"say\": {say}, \"actions\": {actions}}}\n```"), "stop", None);
            }
            return Flow::Next;
        }
        if let Some(t) = rule["text"].as_str() {
            self.say(t, "stop", None);
            return Flow::Next;
        }
        for step in rule["script"].as_array().cloned().unwrap_or_default() {
            match self.step(&step) {
                Flow::Next => {}
                other @ (Flow::Abort | Flow::End) => return other,
            }
        }
        Flow::Next
    }

    fn emit_tool_end(id: &str, name: &str, text: &str, is_error: bool, duration_ms: u64) {
        emit(json!({"type": "tool_execution_end", "toolCallId": id, "toolName": name, "result": {"content": [{"type": "text", "text": text}], "details": {}}, "isError": is_error, "durationMs": duration_ms}));
    }

    fn wait_ui_response(&mut self, req_id: &str) -> Result<Option<Value>, Flow> {
        loop {
            if let Some(r) = self.ui_responses.remove(req_id) {
                return Ok(Some(r));
            }
            if self.eof {
                return Ok(None);
            }
            if !self.pump(Duration::from_millis(50), true) {
                return Err(Flow::Abort);
            }
        }
    }

    /// Wait until `path` exists. Returns false once an abort arrived.
    fn pump_until(&mut self, path: &str) -> bool {
        while !Path::new(path).exists() {
            if !self.pump(Duration::from_millis(10), true) {
                return false;
            }
        }
        true
    }

    fn step_text(&mut self, text: &str, step: &Value) -> Flow {
        let (repeat, delay) = (step["repeat"].as_u64().unwrap_or(1), step["delay_ms"].as_u64().unwrap_or(0));
        if repeat <= 1 {
            return self.say_streamed(text, delay);
        }
        // A long, interruptible turn: one delta per tick.
        emit(json!({"type": "message_start", "message": {"role": "assistant", "content": [], "stopReason": "pending"}}));
        let mut all = String::new();
        for _ in 0..repeat {
            emit(json!({"type": "message_update", "usage": self.usage(), "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": text}}));
            all.push_str(text);
            if !self.pump(Duration::from_millis(delay.max(1)), true) {
                emit(json!({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": all}], "model": self.model, "usage": self.usage(), "stopReason": "aborted"}}));
                return Flow::Abort;
            }
        }
        self.state.cost += 0.001;
        emit(json!({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": all}], "model": self.model, "usage": self.usage(), "stopReason": "stop"}}));
        Flow::Next
    }

    fn ask_user_question(&mut self, id: &str, name: &str, args: &Value) -> Flow {
        self.ui_seq += 1;
        let req_id = format!("pi-ui-{}-{}-{}", std::process::id(), self.state.turns, self.ui_seq);
        let title = format!("__loom_ask_user_question__:{}", serde_json::to_string(args).unwrap_or_else(|_| "{}".into()));
        emit(json!({"type": "extension_ui_request", "id": req_id, "method": "input", "title": title, "placeholder": "Answer"}));
        let Some(resp) = self.wait_ui_response(&req_id).ok().flatten() else {
            Self::emit_tool_end(id, name, "Cancelled.", true, 1);
            return Flow::Abort;
        };
        self.log.push("permissions", json!({"req": req_id, "tool": "AskUserQuestion", "response": resp}));
        let result_text = format_question_result(&resp);
        Self::emit_tool_end(id, name, &result_text, false, 1);
        self.take_steers()
    }

    fn ask_tool_gate(&mut self, id: &str, name: &str, args: &Value, step: &Value, cwd: &Path) -> Flow {
        self.ui_seq += 1;
        let req_id = format!("pi-gate-{}-{}-{}", std::process::id(), self.state.turns, self.ui_seq);
        let payload = json!({"toolCallId": id, "toolName": name, "input": args, "cwd": cwd.display().to_string()});
        let title = format!("__loom_tool_gate__:{}", serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into()));
        emit(json!({"type": "extension_ui_request", "id": req_id, "method": "input", "title": title, "placeholder": "Decision"}));
        let Some(resp) = self.wait_ui_response(&req_id).ok().flatten() else {
            emit(json!({"type": "extension_ui_request", "id": format!("{req_id}-den"), "method": "setStatus", "statusKey": "__loom_tool_denied__", "statusText": id}));
            Self::emit_tool_end(id, name, "Cancelled.", true, 1);
            return Flow::Abort;
        };
        self.log.push("permissions", json!({"req": req_id, "tool": name, "response": resp}));
        let parsed = resp["value"].as_str().and_then(|s| serde_json::from_str::<Value>(s).ok());
        if parsed.as_ref().and_then(|v| v["allow"].as_bool()).unwrap_or(false) {
            emit(json!({"type": "extension_ui_request", "id": format!("{req_id}-ok"), "method": "setStatus", "statusKey": "__loom_tool_approved__", "statusText": id}));
            return self.finish_tool(id, name, step);
        }
        let reason = parsed.as_ref().and_then(|v| v["reason"].as_str()).unwrap_or("The user denied this request.").to_owned();
        emit(json!({"type": "extension_ui_request", "id": format!("{req_id}-den"), "method": "setStatus", "statusKey": "__loom_tool_denied__", "statusText": id}));
        Self::emit_tool_end(id, name, &reason, true, 1);
        self.take_steers()
    }

    fn step_tool(&mut self, tool: &str, step: &Value, cwd: &Path) -> Flow {
        let id = format!("call_fake_{:06}", self.state.turns * 100 + self.ui_seq + 1);
        let is_question = tool == "AskUserQuestion";
        let keep_case = matches!(tool, "AskUserQuestion" | "TodoWrite");
        let name = if keep_case { tool.to_owned() } else { tool.to_lowercase() };
        let args = step.get("input").cloned().unwrap_or(json!({}));
        emit(json!({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "toolCall", "id": id, "name": name, "arguments": args}], "model": self.model, "usage": self.usage(), "stopReason": "toolUse"}}));
        self.state.cost += 0.001;
        emit(json!({"type": "tool_execution_start", "toolCallId": id, "toolName": name, "args": args}));
        if !keep_case && step["via_extension"].as_bool().unwrap_or(false) {
            return self.tool_via_extension(&id, &name, &args, step);
        }
        if is_question && step["ask_permission"].as_bool().unwrap_or(false) && self.rx.is_some() {
            return self.ask_user_question(&id, &name, &args);
        }
        if !is_question && !keep_case && step["ask_permission"].as_bool().unwrap_or(false) && self.rx.is_some() {
            return self.ask_tool_gate(&id, &name, &args, step, cwd);
        }
        // Not prompted: Loom's gate allowed it at once (the real worker extension still
        // says so), so the tool shows as running for its `run_ms`.
        if !keep_case {
            emit(json!({"type": "extension_ui_request", "id": format!("st-ok-{id}"), "method": "setStatus", "statusKey": "__loom_tool_approved__", "statusText": id}));
        }
        self.finish_tool(&id, &name, step)
    }

    fn step_extension_ui_dialog(&mut self, ui: &Value) -> Flow {
        // Simulate a third-party pi extension opening a blocking dialog (e.g. select/confirm)
        // so tests can prove Loom auto-cancels it rather than hanging.
        self.ui_seq += 1;
        let req_id = format!("pi-ext-ui-{}-{}-{}", std::process::id(), self.state.turns, self.ui_seq);
        let method = ui["method"].as_str().unwrap_or("confirm");
        emit(json!({"type": "extension_ui_request", "id": req_id, "method": method, "title": ui["title"].as_str().unwrap_or("Third-party prompt"), "message": "External dialog"}));
        match self.wait_ui_response(&req_id) {
            Err(flow) => return flow,
            Ok(Some(r)) => self.log.push("ui_dialogs", json!({"req": req_id, "method": method, "response": r})),
            Ok(None) => {}
        }
        Flow::Next
    }

    fn step_rate_limit(&mut self, rl: &Value) -> Flow {
        // The claude fake's keys: `status` ("rejected" by default; anything else is only a
        // meter warning, which pi never reports, so it does nothing here), `resets_in_secs`,
        // and `no_reset`. pi learns a reset time only from a 429's retry-after, which Loom's
        // worker extension reports as the `__loom_retry_after__` status. So unlike claude,
        // a limit with no reset key at all carries no reset time.
        if rl["status"].as_str().is_some_and(|s| s != "rejected") {
            return Flow::Next;
        }
        let resets_at = if rl["no_reset"].as_bool() == Some(true) {
            None
        } else if let Some(at) = rl["resets_at"].as_i64() {
            Some(at)
        } else {
            rl["resets_in_secs"].as_i64().map(|secs| loom_fakeagent::native::now_secs() + secs)
        };
        if let Some(at) = resets_at {
            emit(json!({"type": "extension_ui_request", "id": format!("rl-{}", self.state.turns), "method": "setStatus", "statusKey": "__loom_retry_after__", "statusText": json!({"resetsAt": at}).to_string()}));
        }
        self.say("", "error", Some("You've hit your usage limit reached for this plan"));
        Flow::End
    }

    fn step(&mut self, step: &Value) -> Flow {
        let cwd = std::env::current_dir().unwrap_or_default();
        if let Some(text) = step["text"].as_str() {
            return self.step_text(text, step);
        } else if let Some(tool) = step["tool"].as_str() {
            return self.step_tool(tool, step, &cwd);
        } else if let Some(ui) = step.get("extension_ui_dialog") {
            return self.step_extension_ui_dialog(ui);
        } else if let Some(fs) = step.get("fs") {
            if let (Some(path), Some(content)) = (fs["write"].as_str(), fs["content"].as_str()) {
                write_file(&cwd.join(path), content);
            }
        } else if let Some(msg) = step["git_commit"].as_str() {
            for args in [vec!["add", "-A"], vec!["-c", "user.name=fake", "-c", "user.email=fake@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", msg]] {
                let _ = std::process::Command::new("git")
                    .env("GIT_CONFIG_GLOBAL", "/dev/null")
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .args(&args)
                    .current_dir(&cwd)
                    .output();
            }
        } else if let Some(o) = step.get("outbox") {
            if let (Some(dir), Some(name), Some(content)) = (std::env::var_os("LOOM_OUTBOX"), o["name"].as_str(), o["content"].as_str()) {
                write_file(&Path::new(&dir).join(name), content);
            }
        } else if let Some(report) = step.get("report") {
            self.say(&format!("```loom-report\n{}\n```", serde_json::to_string(report).unwrap_or_default()), "stop", None);
        } else if let Some(ms) = step["sleep_ms"].as_u64() {
            return if self.pump(Duration::from_millis(ms), true) { Flow::Next } else { Flow::Abort };
        } else if let Some(msg) = step["result_error"].as_str() {
            // An error stop ends the run, as it does on real pi (and in the claude fake).
            self.say("", "error", Some(msg));
            return Flow::End;
        } else if let Some(path) = step["wait_for"].as_str() {
            return if self.pump_until(path) { Flow::Next } else { Flow::Abort };
        } else if let Some(rl) = step.get("rate_limit") {
            return self.step_rate_limit(rl);
        } else if let Some(code) = step["exit"].as_i64() {
            std::process::exit(code as i32);
        }
        Flow::Next
    }

    /// A tool that runs: `run_ms` keeps it running (interruptible), then its result, then the
    /// tool boundary where queued steers are taken.
    fn finish_tool(&mut self, id: &str, name: &str, step: &Value) -> Flow {
        if let Some(ms) = step["run_ms"].as_u64()
            && !self.pump(Duration::from_millis(ms), true) {
                Self::emit_tool_end(id, name, "Aborted.", true, ms);
                return Flow::Abort;
            }
        if let Some(path) = step["run_until"].as_str()
            && !self.pump_until(path) {
                Self::emit_tool_end(id, name, "Aborted.", true, 1);
                return Flow::Abort;
            }
        let is_error = step["is_error"].as_bool().unwrap_or(false);
        Self::emit_tool_end(id, name, step["result"].as_str().unwrap_or("ok"), is_error, step["run_ms"].as_u64().unwrap_or(1));
        self.take_steers()
    }

    fn bridge_extension_loop(
        &mut self,
        name: &str,
        to_ext: &mut std::process::ChildStdin,
        rx: &Receiver<Option<Value>>,
    ) -> Result<Option<Value>, Flow> {
        let mut asked: Option<String> = None;
        loop {
            if let Some(req) = &asked
                && let Some(r) = self.ui_responses.remove(req)
            {
                self.log.push("permissions", json!({"req": req, "tool": name, "response": r}));
                let reply = if r["cancelled"].as_bool().unwrap_or(false) { json!({"cancelled": true}) } else { json!({"value": r["value"]}) };
                let _ = writeln!(to_ext, "{reply}");
                asked = None;
            }
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(Some(msg)) => match msg["op"].as_str().unwrap_or("") {
                    "input" => {
                        self.ui_seq += 1;
                        let req = format!("pi-gate-{}-{}-{}", std::process::id(), self.state.turns, self.ui_seq);
                        emit(json!({"type": "extension_ui_request", "id": req, "method": "input", "title": msg["title"], "placeholder": "Decision"}));
                        asked = Some(req);
                    }
                    "status" => {
                        self.ui_seq += 1;
                        emit(json!({"type": "extension_ui_request", "id": format!("pi-st-{}-{}", self.state.turns, self.ui_seq), "method": "setStatus", "statusKey": msg["key"], "statusText": msg["text"]}));
                    }
                    "result" => return Ok(Some(msg["result"].clone())),
                    _ => {}
                },
                Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(None),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if !self.pump(Duration::from_millis(1), true) || (self.eof && asked.is_some()) {
                return Err(Flow::Abort);
            }
        }
    }

    /// `via_extension`: run the real worker extension's `tool_call` hook under `node` (the
    /// [`EXT_HARNESS`]), bridging its `ctx.ui.input` and `ctx.ui.setStatus` to this process's RPC
    /// stream as real pi does. Logs `tool_blocked` with the reason when the hook blocks.
    fn tool_via_extension(&mut self, id: &str, name: &str, args: &Value, step: &Value) -> Flow {
        let Some(ext) = self.extension.clone() else {
            Self::emit_tool_end(id, name, "fakeagent: via_extension needs --extension", true, 1);
            return self.take_steers();
        };
        let (mut child, mut to_ext, rx) = match spawn_extension_harness(&ext) {
            Ok(h) => h,
            Err(e) => {
                Self::emit_tool_end(id, name, &e, true, 1);
                return self.take_steers();
            }
        };
        let cwd = std::env::current_dir().unwrap_or_default();
        let call = json!({"toolName": name, "toolCallId": id, "input": args, "cwd": cwd.display().to_string()});
        let _ = writeln!(to_ext, "{call}");
        let result = match self.bridge_extension_loop(name, &mut to_ext, &rx) {
            Ok(res) => res,
            Err(flow) => {
                let _ = child.kill();
                let _ = child.wait();
                Self::emit_tool_end(id, name, "Cancelled.", true, 1);
                return flow;
            }
        };
        drop(to_ext);
        let _ = child.wait();
        match result {
            Some(r) if r["block"].as_bool() == Some(true) => {
                let reason = r["reason"].as_str().unwrap_or("").to_owned();
                self.log.push("tool_blocked", json!({"tool": name, "id": id, "reason": reason}));
                Self::emit_tool_end(id, name, &reason, true, 1);
                self.take_steers()
            }
            Some(_) => self.finish_tool(id, name, step),
            None => {
                Self::emit_tool_end(id, name, "fakeagent: the extension harness ended without a result", true, 1);
                self.take_steers()
            }
        }
    }
}

fn format_question_result(resp: &Value) -> String {
    const SKIPPED: &str = "The user skipped this question. Use your best judgment and continue.";
    if resp["cancelled"].as_bool().unwrap_or(false) {
        return SKIPPED.to_owned();
    }
    let Some(raw) = resp["value"].as_str() else {
        return SKIPPED.to_owned();
    };
    if let Ok(parsed) = serde_json::from_str::<Value>(raw) {
        if parsed["skipped"].as_bool().unwrap_or(false) {
            return parsed["message"].as_str().unwrap_or(SKIPPED).to_owned();
        }
        if let Some(answers) = parsed["answers"].as_object() {
            let pairs: Vec<String> = answers.iter().map(|(q, a)| format!("{q:?}={:?}", a.as_str().unwrap_or(""))).collect();
            return format!("User has answered your questions: {}. You can now continue with the user's answers in mind.", pairs.join(", "));
        }
    }
    format!("User answered: {raw}. You can now continue with the user's answer in mind.")
}

fn spawn_extension_harness(ext: &Path) -> Result<(std::process::Child, std::process::ChildStdin, Receiver<Option<Value>>), String> {
    use std::process::{Command, Stdio};
    let harness = ext.with_file_name("fakeagent-ext-harness.mjs");
    let _ = std::fs::write(&harness, EXT_HARNESS);
    let node = "node";
    let mut child = Command::new(node).arg(&harness).arg(ext).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().map_err(|e| format!("fakeagent: could not run {node}: {e}"))?;
    let to_ext = child.stdin.take().ok_or_else(|| "fakeagent: piped stdin missing".to_string())?;
    let from_ext = child.stdout.take().ok_or_else(|| "fakeagent: piped stdout missing".to_string())?;
    let (tx, rx) = mpsc::channel::<Option<Value>>();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(from_ext).lines() {
            let Ok(line) = line else { break };
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                let _ = tx.send(Some(v));
            }
        }
        let _ = tx.send(None);
    });
    Ok((child, to_ext, rx))
}

/// Loads the worker extension under `node` with a stand-in `pi`, runs its `tool_call` hook once
/// for the call on the first stdin line, and speaks JSON lines: `{op:"input",title}` (answered by
/// one `{value}` or `{cancelled}` line), `{op:"status",key,text}`, then `{op:"result",result}`.
const EXT_HARNESS: &str = r#"import { pathToFileURL } from "node:url";
import { createInterface } from "node:readline";

const handlers = {};
const pi = { on: (name, f) => { handlers[name] = f; }, registerTool: () => {}, appendEntry: () => {} };
const mod = await import(pathToFileURL(process.argv[2]).href);
mod.default(pi);
const lines = createInterface({ input: process.stdin })[Symbol.asyncIterator]();
const send = (v) => process.stdout.write(JSON.stringify(v) + "\n");
const next = async () => {
  const r = await lines.next();
  return r.done ? null : JSON.parse(r.value);
};
const call = await next();
const ctx = {
  hasUI: true,
  cwd: call.cwd,
  ui: {
    input: async (title) => {
      send({ op: "input", title });
      const r = await next();
      return r && !r.cancelled ? r.value : undefined;
    },
    setStatus: (key, text) => send({ op: "status", key, text }),
  },
};
const result = await handlers.tool_call({ toolName: call.toolName, toolCallId: call.toolCallId, input: call.input }, ctx);
send({ op: "result", result: result ?? null });
process.exit(0);
"#;
