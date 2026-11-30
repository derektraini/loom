//! pi flavour of fakeagent: `--mode rpc` (long-lived JSONL commands and events) and
//! `--mode json` (one-shot). Record shapes follow pi-coding-agent 1.7.0's `docs/rpc.md` and
//! `docs/json.md`, checked against a live capture (`fixtures/pi/`). The same scenario file
//! drives it; pi has no permission prompts and no schema output, so `ask_permission` is ignored
//! and an `envelope` outcome is written as a fenced JSON block.

use std::collections::VecDeque;
use std::io::{BufRead, Read, Write};
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::scenario::{Ctx, Scenario, last_event_type};
use crate::store::{InvocationLog, SessionState, bump_attempt};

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

struct Pi {
    log: InvocationLog,
    scenario: Scenario,
    state: SessionState,
    role: String,
    session_id: String,
    model: String,
    rx: Option<Receiver<Input>>,
    queue: VecDeque<String>,
    eof: bool,
    abort: bool,
    exit_code: i32,
    /// The session's record file (`--session <file>`, or a new file in a store named with
    /// `PI_CODING_AGENT_DIR`), appended per turn like the real CLI's.
    record: Option<std::path::PathBuf>,
    current: String,
    reply: String,
    cost_before: f64,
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
    let rpc = arg_value(args, "--mode") == Some("rpc");
    let role = std::env::var("LOOM_ROLE").ok().filter(|r| !r.is_empty()).unwrap_or_else(|| if rpc { "thread" } else { "coordinator" }.to_string());
    // `--session <file>` opens that record and continues it (verified against pi 1.7.0: same file,
    // appended; cumulative cost continues). A record this fake never ran is taken as it is.
    let opened = arg_value(args, "--session").map(std::path::PathBuf::from);
    let from_record = opened.as_deref().and_then(loom_fakeagent::native::read_pi);
    if opened.is_some() && from_record.is_none() {
        eprintln!("Error: session not found or unreadable: {}", opened.as_deref().map(|p| p.display().to_string()).unwrap_or_default());
        return 1;
    }
    let session_id = from_record.as_ref().map(|r| r.id.clone()).or_else(|| arg_value(args, "--session-id").map(str::to_owned)).unwrap_or_else(|| format!("pi-fake-{:06}", log.n.max(1)));
    let model = arg_value(args, "--model").map(|m| m.rsplit('/').next().unwrap_or(m).to_owned()).unwrap_or_else(|| "pi-fake-1".into());
    let mut state = SessionState::load(&session_id);
    if let (Some(r), false) = (&from_record, state.existed) {
        state.turns = r.user_messages;
        state.cost = r.cost;
        state.existed = true;
        state.save();
        log.set("resumed_from_record", json!(opened.as_deref().map(|p| p.display().to_string())));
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
    log.set("provider", json!("pi"));
    log.set("role", json!(role));
    log.set("session_id", json!(session_id));
    // `--session-id` opens the existing session or creates it: "resume" is simply "it existed".
    log.set("resume", json!(state.existed));
    let mut pi = Pi { log, scenario, state, role, session_id, model, rx: None, queue: VecDeque::new(), eof: false, abort: false, exit_code: 0, record, current: String::new(), reply: String::new(), cost_before: 0.0 };

    if rpc {
        if !pi.state.existed && arg_value(args, "--session-id").is_some() && pi.record.is_none() {
            eprintln!("Warning: No project session found with id '{}'; creating a new session with that id.", pi.session_id);
        }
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
        pi.rx = Some(rx);
        pi.rpc_loop();
    } else {
        // JSON mode: piped stdin is prepended to the first prompt argument.
        let mut prompt = String::new();
        let _ = std::io::stdin().lock().read_to_string(&mut prompt);
        if let Some(i) = args.iter().position(|a| a == "--") {
            let rest = args[i + 1..].join(" ");
            if !rest.is_empty() {
                prompt.push_str("\n");
                prompt.push_str(&rest);
            }
        }
        pi.log.set("prompt", json!(prompt));
        emit(json!({"type": "session", "version": 3, "id": pi.session_id, "timestamp": "2026-11-29T00:00:00.000Z", "cwd": std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default()}));
        pi.eof = true;
        pi.turn(prompt);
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

    /// Handle one stdin record. Returns true when it was an abort.
    fn absorb(&mut self, v: Value, in_turn: bool) {
        self.log.push("stdin", v.clone());
        match v["type"].as_str().unwrap_or("") {
            "get_state" => self.respond(&v, json!({"model": {"id": self.model, "provider": "anthropic", "contextWindow": 200000}, "thinkingLevel": "low", "isStreaming": in_turn, "sessionId": self.session_id, "sessionFile": self.record.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| format!("/fake/{}.jsonl", self.session_id)), "messageCount": self.state.turns * 2})),
            "get_session_stats" => self.respond(&v, json!({"sessionId": self.session_id, "tokens": {"input": 100 * self.state.turns, "output": 20 * self.state.turns, "cacheRead": 1000 * self.state.turns, "cacheWrite": 50 * self.state.turns}, "cost": self.state.cost})),
            "prompt" | "steer" | "follow_up" => {
                let text = v["message"].as_str().unwrap_or("").to_owned();
                if in_turn && v["type"] == "prompt" && v["streamingBehavior"].is_null() {
                    let mut r = json!({"type": "response", "command": "prompt", "success": false, "error": "Agent is streaming; specify streamingBehavior"});
                    if let Some(id) = v.get("id") {
                        r["id"] = id.clone();
                    }
                    emit(r);
                    return;
                }
                self.queue.push_back(text);
                self.respond(&v, json!({"disposition": if in_turn { "queued" } else { "started" }}));
            }
            "abort" => {
                self.abort = in_turn;
                self.respond(&v, json!(null));
            }
            other => {
                let mut r = json!({"type": "response", "command": other, "success": false, "error": format!("fakeagent does not implement `{other}`")});
                if let Some(id) = v.get("id") {
                    r["id"] = id.clone();
                }
                emit(r);
            }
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
            if Instant::now() >= deadline || (self.eof && !in_turn) {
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

    fn usage(&self) -> Value {
        json!({"input": 100, "output": 20, "cacheRead": 1000, "cacheWrite": 50, "totalTokens": 1170, "cost": {"input": 0.0001, "output": 0.0002, "cacheRead": 0.0001, "cacheWrite": 0.0006, "total": 0.001}})
    }

    /// One assistant text message: deltas, then the authoritative `message_end`.
    fn say(&mut self, text: &str, stop: &str, error: Option<&str>) {
        emit(json!({"type": "message_start", "message": {"role": "assistant", "content": [], "stopReason": "pending"}}));
        if !text.is_empty() {
            let cut = text.char_indices().nth(text.chars().count() / 2).map(|(i, _)| i).unwrap_or(0);
            for part in [&text[..cut], &text[cut..]] {
                if !part.is_empty() {
                    emit(json!({"type": "message_update", "usage": self.usage(), "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": part}}));
                }
            }
        }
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

    fn settle(&mut self, aborted: bool) {
        if let Some(path) = &self.record {
            loom_fakeagent::native::pi_turn(path, loom_fakeagent::native::now(), &self.current, &std::mem::take(&mut self.reply), self.state.cost - self.cost_before);
        }
        emit(json!({"type": "turn_end", "message": {"role": "assistant"}, "toolResults": []}));
        emit(json!({"type": "agent_end", "messages": [], "willRetry": false}));
        self.state.save();
        emit(json!({"type": "agent_settled", "aborted": aborted}));
        self.abort = false;
    }

    fn turn(&mut self, text: String) {
        self.current = text.clone();
        self.reply.clear();
        self.cost_before = self.state.cost;
        self.state.turns += 1;
        self.state.save();
        let attempt = bump_attempt(&self.role, &text);
        let ctx = Ctx { role: &self.role, event: last_event_type(&text), text: &text, turn: self.state.turns, thread: std::env::var("LOOM_THREAD_ID").ok(), attempt };
        let found = self.scenario.find(&ctx).map(|(i, r)| (i, r.clone()));
        self.log.push("turns", json!({"turn": self.state.turns, "rule": found.as_ref().map(|(i, _)| *i), "text": text}));
        let rule = found.map(|(_, r)| r).unwrap_or_else(|| {
            if self.role == "coordinator" {
                json!({"envelope": {"say": "(fakeagent: no rule matched)", "actions": []}})
            } else {
                let head: String = text.chars().take(80).collect();
                json!({"script": [{"text": format!("ack: {head}")}, {"report": {"status": "done", "summary": format!("ack: {head}")}}]})
            }
        });

        emit(json!({"type": "agent_start"}));
        emit(json!({"type": "turn_start"}));
        emit(json!({"type": "message_end", "message": {"role": "user", "content": [{"type": "text", "text": text}]}}));
        if let Some(ms) = rule["delay_ms"].as_u64() {
            if !self.pump(Duration::from_millis(ms), true) {
                return self.settle(true);
            }
        }
        if rule["hang"].as_bool().unwrap_or(false) {
            while self.pump(Duration::from_millis(200), true) {
                if self.eof && self.rx.is_none() {
                    std::thread::sleep(Duration::from_secs(3600));
                }
            }
            return self.settle(true);
        }
        if let Some(code) = rule["exit_code"].as_i64() {
            std::process::exit(code as i32);
        }
        if let Some(msg) = rule["fail"].as_str() {
            self.say("", "error", Some(msg));
            self.exit_code = 1;
            return self.settle(false);
        }
        if let Some(env) = rule.get("envelope") {
            // No schema output on pi: the envelope is a fenced JSON block, `say` first.
            let say = serde_json::to_string(&env["say"]).unwrap_or_else(|_| "\"\"".into());
            let actions = serde_json::to_string(&env["actions"]).unwrap_or_else(|_| "[]".into());
            self.say(&format!("```json\n{{\"say\": {say}, \"actions\": {actions}}}\n```"), "stop", None);
            return self.settle(false);
        }
        if let Some(t) = rule["text"].as_str() {
            self.say(t, "stop", None);
            return self.settle(false);
        }
        for step in rule["script"].as_array().cloned().unwrap_or_default() {
            if !self.step(&step) {
                return self.settle(true);
            }
            if self.exit_code != 0 {
                return self.settle(false);
            }
        }
        self.settle(false);
    }

    /// Returns false when the turn was aborted.
    fn step(&mut self, step: &Value) -> bool {
        let cwd = std::env::current_dir().unwrap_or_default();
        if let Some(text) = step["text"].as_str() {
            let (repeat, delay) = (step["repeat"].as_u64().unwrap_or(1), step["delay_ms"].as_u64().unwrap_or(0));
            if repeat <= 1 {
                if delay > 0 && !self.pump(Duration::from_millis(delay), true) {
                    return false;
                }
                self.say(text, "stop", None);
                return true;
            }
            // A long, interruptible turn: one delta per tick.
            emit(json!({"type": "message_start", "message": {"role": "assistant", "content": [], "stopReason": "pending"}}));
            let mut all = String::new();
            for _ in 0..repeat {
                emit(json!({"type": "message_update", "usage": self.usage(), "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": text}}));
                all.push_str(text);
                if !self.pump(Duration::from_millis(delay.max(1)), true) {
                    emit(json!({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": all}], "model": self.model, "usage": self.usage(), "stopReason": "aborted"}}));
                    return false;
                }
            }
            self.state.cost += 0.001;
            emit(json!({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": all}], "model": self.model, "usage": self.usage(), "stopReason": "stop"}}));
        } else if let Some(tool) = step["tool"].as_str() {
            let id = format!("call_fake_{:06}", self.state.turns * 100 + 1);
            let name = tool.to_lowercase();
            let args = step.get("input").cloned().unwrap_or(json!({}));
            emit(json!({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "toolCall", "id": id, "name": name, "arguments": args}], "model": self.model, "usage": self.usage(), "stopReason": "toolUse"}}));
            self.state.cost += 0.001;
            emit(json!({"type": "tool_execution_start", "toolCallId": id, "toolName": name, "args": args}));
            let is_error = step["is_error"].as_bool().unwrap_or(false);
            emit(json!({"type": "tool_execution_end", "toolCallId": id, "toolName": name, "result": {"content": [{"type": "text", "text": step["result"].as_str().unwrap_or("ok")}], "details": {}}, "isError": is_error, "durationMs": 1}));
        } else if let Some(fs) = step.get("fs") {
            if let (Some(path), Some(content)) = (fs["write"].as_str(), fs["content"].as_str()) {
                write_file(&cwd.join(path), content);
            }
        } else if let Some(msg) = step["git_commit"].as_str() {
            for args in [vec!["add", "-A"], vec!["-c", "user.name=fake", "-c", "user.email=fake@example.invalid", "commit", "-q", "-m", msg]] {
                let _ = std::process::Command::new("git").args(&args).current_dir(&cwd).output();
            }
        } else if let Some(o) = step.get("outbox") {
            if let (Some(dir), Some(name), Some(content)) = (std::env::var_os("LOOM_OUTBOX"), o["name"].as_str(), o["content"].as_str()) {
                write_file(&Path::new(&dir).join(name), content);
            }
        } else if let Some(report) = step.get("report") {
            self.say(&format!("```loom-report\n{}\n```", serde_json::to_string(report).unwrap_or_default()), "stop", None);
        } else if let Some(ms) = step["sleep_ms"].as_u64() {
            return self.pump(Duration::from_millis(ms), true);
        } else if let Some(msg) = step["result_error"].as_str() {
            self.say("", "error", Some(msg));
            self.exit_code = 0;
        } else if step.get("rate_limit").is_some() {
            self.say("", "error", Some("You've hit your usage limit reached for this plan"));
        } else if let Some(code) = step["exit"].as_i64() {
            std::process::exit(code as i32);
        }
        true
    }
}

fn write_file(path: &Path, content: &str) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, content);
}
