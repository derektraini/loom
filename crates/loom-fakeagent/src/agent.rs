//! claude stream-json mode: one process, one or many turns, driven by scenario rules.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, Read};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::scenario::{Ctx, Scenario, last_event_type};
use crate::store::{InvocationLog, SessionState, bump_attempt};
use crate::wire::{Out, ResultLine, chunks, zero_usage};

const TURN_COST_USD: f64 = 0.001;
const ONESHOT_COST_USD: f64 = 0.0005;
const CONTEXT_WINDOW: u64 = 200_000;

fn arg_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let eq = format!("{flag}=");
    args.iter().enumerate().find_map(|(i, a)| {
        if a == flag { args.get(i + 1).map(String::as_str) } else { a.strip_prefix(&eq) }
    })
}

fn model_name(alias: Option<&str>) -> String {
    match alias {
        None | Some("") => "claude-fake-1".to_string(),
        Some(a @ ("haiku" | "sonnet" | "opus" | "fable")) => format!("claude-{a}-5-5"),
        Some(other) => other.to_string(),
    }
}

enum Input {
    Line(Value),
    Eof,
}

/// How a turn ended.
enum Outcome {
    Completed,
    Interrupted,
    /// `result` with `is_error: true` and this text.
    Error(String),
    RateLimited(String),
}

enum Flow {
    Continue,
    Stop(Outcome),
}

struct Agent {
    out: Out,
    log: InvocationLog,
    scenario: Scenario,
    state: SessionState,
    role: String,
    bidirectional: bool,
    /// `--replay-user-messages`: echo each user message when it is taken, and fold a message
    /// that arrives mid-turn into the running turn at the next tool boundary (as the real CLI does).
    replay: bool,
    wants_schema: bool,
    rx: Receiver<Input>,
    queue: VecDeque<String>,
    eof: bool,
    in_turn: bool,
    interrupt: bool,
    interrupted_any: bool,
    /// `control_response`s from the host, by request id.
    responses: HashMap<String, Value>,
    /// Tools allowed for the rest of this process by an "allow for session" answer.
    allowed: HashSet<String>,
    /// Text of the turn's last text message; becomes `result.result`.
    last_text: String,
    /// Set when the turn answered through `StructuredOutput`; becomes `result.structured_output`.
    structured_output: Option<Value>,
    usage_override: Option<Value>,
    exit_code: i32,
    /// The session's record in a claude-format store (`CLAUDE_CONFIG_DIR` set), appended per turn.
    record: Option<(std::path::PathBuf, String, String)>,
    /// The user message of the turn in flight (for the record).
    current: String,
}

pub fn run(args: &[String]) -> i32 {
    let mut log = InvocationLog::open(args);
    let scenario = match Scenario::load() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("fakeagent: {e}");
            return 2;
        }
    };
    let bidirectional = arg_value(args, "--input-format") == Some("stream-json");
    let role = std::env::var("LOOM_ROLE").ok().filter(|r| !r.is_empty()).unwrap_or_else(|| if bidirectional { "thread" } else { "coordinator" }.to_string());
    let resume = arg_value(args, "--resume");
    let session_id = resume.or(arg_value(args, "--session-id")).map(str::to_string).unwrap_or_else(|| format!("00000000-0000-4000-8000-{:012}", log.n.max(1)));
    let wants_schema = arg_value(args, "--json-schema").is_some();
    let mut tools: Vec<String> = arg_value(args, "--tools").unwrap_or("Bash,Read,Write,Edit").split(',').filter(|t| !t.is_empty()).map(str::to_string).collect();
    if wants_schema {
        tools.push("StructuredOutput".to_string());
    }
    let permission_mode = match arg_value(args, "--permission-mode") {
        None | Some("manual") => "default",
        Some(other) => other,
    }
    .to_string();
    log.set("role", json!(role));
    log.set("session_id", json!(session_id));
    log.set("resume", json!(resume.is_some()));

    let out = Out::new(session_id.clone(), model_name(arg_value(args, "--model")), permission_mode, tools);
    let mut state = SessionState::load(&session_id);
    // A session store named with CLAUDE_CONFIG_DIR (never the real ~/.claude): the record is
    // appended per turn, and a `--resume` of a session this fake never ran continues the record
    // it finds there (its message count and cumulative cost), as the real CLI does.
    let cwd = std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default();
    let record = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty() && bidirectional).map(|root| (loom_fakeagent::native::claude_path(std::path::Path::new(&root), &cwd, &session_id), session_id.clone(), cwd.clone()));
    if let (Some((path, _, _)), Some(_), false) = (&record, resume, state.existed) {
        if let Some(r) = loom_fakeagent::native::read_claude(path) {
            state.turns = r.user_messages;
            state.cost = r.cost;
            state.existed = true;
            state.save();
            log.set("resumed_from_record", json!(path.display().to_string()));
        }
    }

    // Same failures as the real CLI (captured from 2.1.326).
    if resume.is_some() && !state.existed {
        let msg = format!("No conversation found with session ID: {session_id}");
        eprintln!("{msg}");
        out.line(json!({"type": "result", "subtype": "error_during_execution", "duration_ms": 0, "duration_api_ms": 0, "is_error": true,
                        "num_turns": 0, "stop_reason": null, "session_id": session_id, "total_cost_usd": 0, "usage": zero_usage(),
                        "modelUsage": {}, "permission_denials": [], "errors": [msg]}));
        return 1;
    }
    if resume.is_none() && arg_value(args, "--session-id").is_some() && state.existed {
        eprintln!("Error: Session ID {session_id} is already in use.");
        return 1;
    }

    let (tx, rx) = mpsc::channel();
    let mut queue = VecDeque::new();
    let mut eof = false;
    if bidirectional {
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                let v = serde_json::from_str::<Value>(&line).unwrap_or_else(|_| json!({"type": "invalid", "raw": line}));
                if tx.send(Input::Line(v)).is_err() {
                    return;
                }
            }
            let _ = tx.send(Input::Eof);
        });
    } else {
        // One-shot: the whole of stdin is the prompt.
        let mut prompt = String::new();
        let _ = std::io::stdin().lock().read_to_string(&mut prompt);
        log.set("prompt", json!(prompt));
        queue.push_back(prompt);
        eof = true;
        drop(tx);
    }

    let mut agent = Agent {
        out,
        log,
        scenario,
        state,
        role,
        bidirectional,
        replay: args.iter().any(|a| a == "--replay-user-messages"),
        wants_schema,
        rx,
        queue,
        eof,
        in_turn: false,
        interrupt: false,
        interrupted_any: false,
        responses: HashMap::new(),
        allowed: HashSet::new(),
        last_text: String::new(),
        structured_output: None,
        usage_override: None,
        exit_code: 0,
        record,
        current: String::new(),
    };
    agent.main_loop();
    // The real CLI exits 1 after a turn was interrupted.
    if agent.exit_code == 0 && agent.interrupted_any { 1 } else { agent.exit_code }
}

/// Compact JSON with `say` first, the way the coordinator's schema orders it, so the visible
/// reply streams before the actions. (serde_json's default map sorts keys alphabetically.)
fn envelope_text(envelope: &Value) -> String {
    let Some(obj) = envelope.as_object().filter(|o| o.contains_key("say")) else {
        return envelope.to_string();
    };
    let mut out = format!("{{\"say\":{}", obj["say"]);
    for (k, v) in obj.iter().filter(|(k, _)| k.as_str() != "say") {
        out.push_str(&format!(",{}:{}", Value::String(k.clone()), v));
    }
    out.push('}');
    out
}

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn user_text(v: &Value) -> String {
    match &v["message"]["content"] {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

impl Agent {
    fn main_loop(&mut self) {
        loop {
            if let Some(text) = self.queue.pop_front() {
                self.turn(text);
                continue;
            }
            if self.eof {
                return;
            }
            match self.rx.recv() {
                Ok(Input::Line(v)) => self.absorb(v),
                Ok(Input::Eof) | Err(_) => return,
            }
        }
    }

    /// Take one stdin record: queue user messages, answer control requests, file control responses.
    fn absorb(&mut self, v: Value) {
        self.log.push("stdin", v.clone());
        match v["type"].as_str() {
            Some("user") => self.queue.push_back(user_text(&v)),
            Some("control_request") => {
                let id = v["request_id"].as_str().unwrap_or("").to_string();
                match v["request"]["subtype"].as_str() {
                    Some("interrupt") => {
                        self.out.control_response(&id, json!({"still_queued": []}));
                        if self.in_turn {
                            self.interrupt = true;
                        }
                    }
                    Some("initialize") => self.out.control_response(&id, json!({})),
                    other => self.out.control_error(&id, &format!("fakeagent: unsupported control request {other:?}")),
                }
            }
            Some("control_response") => {
                if let Some(id) = v["response"]["request_id"].as_str() {
                    self.responses.insert(id.to_string(), v["response"].clone());
                }
            }
            _ => {}
        }
    }

    /// Let `wait` pass while staying responsive to stdin. Returns true once an interrupt arrived.
    fn pump(&mut self, wait: Duration) -> bool {
        let deadline = Instant::now() + wait;
        loop {
            if self.interrupt {
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if self.eof {
                std::thread::sleep(left);
                return self.interrupt;
            }
            match self.rx.recv_timeout(left) {
                Ok(Input::Line(v)) => self.absorb(v),
                Ok(Input::Eof) | Err(RecvTimeoutError::Disconnected) => self.eof = true,
                Err(RecvTimeoutError::Timeout) => return self.interrupt,
            }
        }
    }

    fn turn(&mut self, text: String) {
        self.current = text.clone();
        self.state.turns += 1;
        self.state.save();
        self.in_turn = true;
        self.interrupt = false;
        self.last_text.clear();
        self.structured_output = None;
        self.usage_override = None;

        let ctx = Ctx {
            role: &self.role,
            event: last_event_type(&text),
            text: &text,
            turn: self.state.turns,
            thread: std::env::var("LOOM_THREAD_ID").ok(),
            attempt: bump_attempt(&self.role, &text),
        };
        let rule = self.scenario.find(&ctx).map(|(i, r)| (i, r.clone()));
        self.log.push("turns", json!({"turn": self.state.turns, "rule": rule.as_ref().map(|(i, _)| *i), "text": text}));
        let rule = rule.map(|(_, r)| r).unwrap_or_else(|| self.default_rule(&text));
        self.usage_override = rule.get("usage").filter(|u| u.is_object()).cloned();

        self.out.init();
        if self.replay {
            self.out.user_replay(&text);
        }
        let outcome = self.play(&rule);
        self.finish_turn(outcome);
        self.in_turn = false;
    }

    /// No rule matched: coordinators say so, threads acknowledge and report done.
    fn default_rule(&self, text: &str) -> Value {
        if self.role == "coordinator" {
            json!({"envelope": {"say": "(fakeagent: no rule matched)", "actions": []}})
        } else {
            let head: String = text.chars().take(80).collect();
            json!({"script": [{"text": format!("ack: {head}")}, {"report": {"status": "done", "summary": format!("ack: {head}")}}]})
        }
    }

    fn play(&mut self, rule: &Value) -> Outcome {
        if let Some(ms) = rule["delay_ms"].as_u64() {
            if self.pump(Duration::from_millis(ms)) {
                return Outcome::Interrupted;
            }
        }
        if rule["hang"].as_bool() == Some(true) {
            loop {
                if self.pump(Duration::from_millis(200)) {
                    return Outcome::Interrupted;
                }
            }
        }
        if let Some(code) = rule["exit_code"].as_i64() {
            std::process::exit(code as i32);
        }
        if let Some(message) = rule["fail"].as_str() {
            if !self.bidirectional {
                self.exit_code = 1;
            }
            return Outcome::Error(message.to_string());
        }
        if let Some(envelope) = rule.get("envelope") {
            return self.structured(envelope);
        }
        if let Some(text) = rule["text"].as_str() {
            return match self.say(text, 0, 1) {
                Flow::Continue => Outcome::Completed,
                Flow::Stop(o) => o,
            };
        }
        for step in rule["script"].as_array().cloned().unwrap_or_default() {
            if self.pump(Duration::ZERO) {
                return Outcome::Interrupted;
            }
            if let Flow::Stop(outcome) = self.step(&step) {
                return outcome;
            }
        }
        Outcome::Completed
    }

    /// A `--json-schema` answer: a `StructuredOutput` tool call whose input streams in pieces.
    /// Without `--json-schema` (the pi-style coordinator) the envelope is a fenced JSON block.
    fn structured(&mut self, envelope: &Value) -> Outcome {
        let compact = envelope_text(envelope);
        if !self.wants_schema {
            return match self.say(&format!("```json\n{compact}\n```"), 0, 1) {
                Flow::Continue => Outcome::Completed,
                Flow::Stop(o) => o,
            };
        }
        let id = self.out.next_id("toolu");
        self.out.message_start();
        self.out.block_start(0, json!({"type": "tool_use", "id": id, "name": "StructuredOutput", "input": {}}));
        self.out.delta(0, json!({"type": "input_json_delta", "partial_json": ""}));
        for part in chunks(&compact, 3) {
            self.out.delta(0, json!({"type": "input_json_delta", "partial_json": part}));
        }
        self.out.assistant(json!({"type": "tool_use", "id": id, "name": "StructuredOutput", "input": envelope}), false);
        self.out.message_end(0, Some("tool_use"));
        self.out.tool_result(&id, "Structured output provided successfully", false);
        self.last_text = compact;
        self.structured_output = Some(envelope.clone());
        Outcome::Completed
    }

    /// Stream one text message. `repeat > 1` makes a long turn: `text` once per tick, `delay_ms` apart.
    fn say(&mut self, text: &str, delay_ms: u64, repeat: u64) -> Flow {
        let parts: Vec<String> = if repeat > 1 { (0..repeat).map(|_| text.to_string()).collect() } else { chunks(text, 3) };
        self.out.message_start();
        self.out.block_start(0, json!({"type": "text", "text": ""}));
        let mut acc = String::new();
        for part in parts {
            self.out.delta(0, json!({"type": "text_delta", "text": part}));
            acc.push_str(&part);
            if self.pump(Duration::from_millis(delay_ms)) {
                self.out.assistant(json!({"type": "text", "text": acc}), true);
                self.out.message_end(0, None);
                self.last_text = acc;
                return Flow::Stop(Outcome::Interrupted);
            }
        }
        self.out.assistant(json!({"type": "text", "text": acc}), false);
        self.out.message_end(0, Some("end_turn"));
        self.last_text = acc;
        Flow::Continue
    }

    fn step(&mut self, step: &Value) -> Flow {
        if let Some(text) = step["text"].as_str() {
            return self.say(text, step["delay_ms"].as_u64().unwrap_or(0), step["repeat"].as_u64().unwrap_or(1));
        }
        if let Some(text) = step["thinking"].as_str() {
            self.out.message_start();
            self.out.block_start(0, json!({"type": "thinking", "thinking": "", "signature": ""}));
            for part in chunks(text, 2) {
                self.out.delta(0, json!({"type": "thinking_delta", "thinking": part}));
            }
            self.out.assistant(json!({"type": "thinking", "thinking": text, "signature": "fake"}), false);
            self.out.message_end(0, None);
            return Flow::Continue;
        }
        if let Some(tool) = step["tool"].as_str() {
            return self.tool(tool, step);
        }
        if let Some(fs) = step.get("fs") {
            if let Some(rel) = fs["write"].as_str() {
                self.write_file(Path::new(rel), fs["content"].as_str().unwrap_or(""));
            }
            return Flow::Continue;
        }
        if let Some(message) = step["git_commit"].as_str() {
            self.git(&["add", "-A"]);
            self.git(&["commit", "-m", message]);
            return Flow::Continue;
        }
        if let Some(outbox) = step.get("outbox") {
            match std::env::var_os("LOOM_OUTBOX").filter(|d| !d.is_empty()) {
                Some(dir) => self.write_file(&Path::new(&dir).join(outbox["name"].as_str().unwrap_or("out.txt")), outbox["content"].as_str().unwrap_or("")),
                None => eprintln!("fakeagent: outbox step but LOOM_OUTBOX is not set"),
            }
            return Flow::Continue;
        }
        if let Some(report) = step.get("report") {
            return self.say(&format!("```loom-report\n{report}\n```"), 0, 1);
        }
        if let Some(ms) = step["sleep_ms"].as_u64() {
            return if self.pump(Duration::from_millis(ms)) { Flow::Stop(Outcome::Interrupted) } else { Flow::Continue };
        }
        if let Some(limit) = step.get("rate_limit") {
            let status = limit["status"].as_str().unwrap_or("rejected");
            // `no_reset`: the limit stop carries no reset time anywhere (manual-resume path).
            let resets_at = (limit["no_reset"].as_bool() != Some(true)).then(|| now_secs() + limit["resets_in_secs"].as_i64().unwrap_or(60));
            self.out.rate_limit(status, resets_at);
            if status == "rejected" {
                return Flow::Stop(Outcome::RateLimited(match resets_at {
                    Some(t) => format!("You've hit your usage limit. It resets at {t} (unix seconds)."),
                    None => "You've hit your usage limit.".to_owned(),
                }));
            }
            return Flow::Continue;
        }
        if let Some(code) = step["exit"].as_i64() {
            // Die mid-turn, without a `result`.
            std::process::exit(code as i32);
        }
        if let Some(text) = step["result_error"].as_str() {
            return Flow::Stop(Outcome::Error(text.to_string()));
        }
        eprintln!("fakeagent: unknown script step {step}");
        Flow::Continue
    }

    fn tool(&mut self, tool: &str, step: &Value) -> Flow {
        let input = step.get("input").cloned().unwrap_or_else(|| json!({}));
        let id = self.out.next_id("toolu");
        self.out.message_start();
        self.out.block_start(0, json!({"type": "tool_use", "id": id, "name": tool, "input": {}}));
        self.out.delta(0, json!({"type": "input_json_delta", "partial_json": ""}));
        for part in chunks(&input.to_string(), 2) {
            self.out.delta(0, json!({"type": "input_json_delta", "partial_json": part}));
        }
        self.out.assistant(json!({"type": "tool_use", "id": id, "name": tool, "input": input}), false);
        self.out.message_end(0, Some("tool_use"));

        // An answered AskUserQuestion's result carries the answers, worded like the real CLI.
        let mut answered: Option<String> = None;
        if step["ask_permission"].as_bool() == Some(true) && !self.allowed.contains(tool) {
            let request_id = self.out.next_id("perm");
            self.out.permission_request(&request_id, tool, &input, &id);
            let answer = loop {
                if let Some(answer) = self.responses.remove(&request_id) {
                    break Some(answer);
                }
                if self.pump(Duration::from_millis(20)) {
                    return Flow::Stop(Outcome::Interrupted);
                }
                if self.eof && !self.responses.contains_key(&request_id) {
                    break None;
                }
            };
            let decision = answer.as_ref().map(|a| a["response"].clone()).unwrap_or(Value::Null);
            let allowed = decision["behavior"] == "allow";
            let rules = decision["updatedPermissions"].as_array().cloned().unwrap_or_default();
            if allowed && !rules.is_empty() {
                self.allowed.insert(tool.to_string());
                for rule in &rules {
                    for r in rule["rules"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
                        if let Some(name) = r["toolName"].as_str() {
                            self.allowed.insert(name.to_string());
                        }
                    }
                }
            }
            self.log.push("permissions", json!({"request_id": request_id, "tool": tool, "behavior": decision["behavior"], "session": allowed && !rules.is_empty(), "response": decision}));
            if !allowed {
                let message = decision["message"].as_str().unwrap_or("Permission to use this tool was denied.");
                self.out.tool_result(&id, message, true);
                return Flow::Continue;
            }
            if tool == "AskUserQuestion" {
                if let Some(a) = decision["updatedInput"]["answers"].as_object() {
                    let parts: Vec<String> = a.iter().map(|(q, v)| format!("\"{q}\"=\"{}\"", v.as_str().unwrap_or(""))).collect();
                    answered = Some(format!("Your questions have been answered: {}", parts.join(", ")));
                }
            }
        }
        // `run_ms`: the tool takes this long (interruptible), so a running tool can be observed.
        if let Some(ms) = step["run_ms"].as_u64() {
            if self.pump(Duration::from_millis(ms)) {
                return Flow::Stop(Outcome::Interrupted);
            }
        }
        let result = answered.unwrap_or_else(|| step["result"].as_str().unwrap_or("ok").to_owned());
        self.out.tool_result(&id, &result, step["is_error"].as_bool().unwrap_or(false));
        // A tool boundary: messages that arrived during the turn are taken into it now (a steer).
        // Without the replay flag they stay queued and run as the next turn (the old behaviour).
        if self.replay {
            self.pump(Duration::from_millis(0));
            while let Some(text) = self.queue.pop_front() {
                self.out.user_replay(&text);
                self.log.push("steered", json!({"turn": self.state.turns, "text": text}));
                if let Flow::Stop(o) = self.say(&format!("Noted: {text}"), 0, 1) {
                    return Flow::Stop(o);
                }
            }
        }
        Flow::Continue
    }

    fn write_file(&self, path: &Path, content: &str) {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(e) = std::fs::write(path, content) {
            eprintln!("fakeagent: cannot write {}: {e}", path.display());
        }
    }

    fn git(&self, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args(["-c", "user.name=fake", "-c", "user.email=fake@example.invalid", "-c", "commit.gpgsign=false"])
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .output();
        match status {
            Ok(out) if out.status.success() => {}
            Ok(out) => eprintln!("fakeagent: git {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()),
            Err(e) => eprintln!("fakeagent: cannot run git: {e}"),
        }
    }

    fn finish_turn(&mut self, outcome: Outcome) {
        // Cost is cumulative per session id, across respawns (amendment A2); one-shots are flat.
        self.state.cost = ((self.state.cost + TURN_COST_USD) * 1e6).round() / 1e6;
        self.state.save();
        let mut usage = json!({"input_tokens": 100, "output_tokens": 20, "cache_read_input_tokens": 1000, "cache_creation_input_tokens": 50});
        let mut cost = if self.bidirectional { self.state.cost } else { ONESHOT_COST_USD };
        let mut context_window = CONTEXT_WINDOW;
        if let Some(over) = self.usage_override.take().and_then(|o| o.as_object().cloned()) {
            for (k, v) in over {
                match k.as_str() {
                    "total_cost_usd" => cost = v.as_f64().unwrap_or(cost),
                    "context_window" => context_window = v.as_u64().unwrap_or(context_window),
                    _ => usage[k] = v,
                }
            }
        }
        let base = ResultLine {
            subtype: "success",
            is_error: false,
            result: Some(self.last_text.clone()),
            terminal_reason: "completed",
            stop_reason: Some("end_turn"),
            structured: None,
            usage,
            cost,
            context_window,
            errors: Vec::new(),
            api_error_status: None,
            num_turns: 1,
        };
        let line = match outcome {
            Outcome::Completed => ResultLine { structured: self.structured_output.take(), ..base },
            Outcome::Interrupted => {
                self.interrupted_any = true;
                self.out.user_text("[Request interrupted by user]");
                ResultLine {
                    subtype: "error_during_execution",
                    is_error: true,
                    result: None,
                    terminal_reason: "aborted_streaming",
                    stop_reason: None,
                    usage: zero_usage(),
                    errors: vec!["[ede_diagnostic] result_type=user last_content_type=n/a stop_reason=null".to_string()],
                    ..base
                }
            }
            // The real CLI reports API failures as `subtype: "success"` with `is_error: true`.
            Outcome::Error(text) => ResultLine { is_error: true, result: Some(text), terminal_reason: "model_error", stop_reason: None, ..base },
            Outcome::RateLimited(text) => {
                ResultLine { is_error: true, result: Some(text), terminal_reason: "blocking_limit", stop_reason: None, api_error_status: Some(429), ..base }
            }
        };
        if let Some((path, id, cwd)) = &self.record {
            let reply = line.result.clone().unwrap_or_default();
            loom_fakeagent::native::claude_turn(path, id, cwd, loom_fakeagent::native::now(), &self.current, &reply, self.state.cost);
        }
        self.out.result(line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_streams_say_first_and_stays_valid_json() {
        let v = json!({"actions": [{"type": "start_thread", "title": "x"}], "say": "héllo \"q\"", "zeta": 1});
        let text = envelope_text(&v);
        assert!(text.starts_with("{\"say\":\"héllo"), "{text}");
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), v);
        assert_eq!(envelope_text(&json!({"a": 1})), "{\"a\":1}");
        assert_eq!(envelope_text(&json!([1, 2])), "[1,2]");
    }

    #[test]
    fn arg_values_and_model_aliases() {
        let args: Vec<String> = ["-p", "--model", "haiku", "--tools", "", "--resume=abc"].iter().map(|s| s.to_string()).collect();
        assert_eq!(arg_value(&args, "--model"), Some("haiku"));
        assert_eq!(arg_value(&args, "--tools"), Some(""));
        assert_eq!(arg_value(&args, "--resume"), Some("abc"));
        assert_eq!(arg_value(&args, "--session-id"), None);
        assert_eq!(model_name(Some("haiku")), "claude-haiku-5-5");
        assert_eq!(model_name(Some("my-model")), "my-model");
        assert_eq!(model_name(None), "claude-fake-1");
    }
}
