//! `loomctl session ...`: a long-lived session driven from stdin.
//!
//! A plain line is a user message. Commands:
//!
//! | line | effect |
//! |---|---|
//! | `/allow [req]` | allow the pending (or named) permission request once |
//! | `/allow-session [req]` | allow it and install the provider's suggested session rule (narrow) |
//! | `/allow-tool [req]` | allow it and allow that whole tool for the rest of the session |
//! | `/deny [req] [message]` | deny it |
//! | `/interrupt` | interrupt the running turn |
//! | `/auto-allow` | from now on answer permission requests automatically (same as `--auto-allow`) |
//! | `/wait [turn\|text\|permission]` | block further input until the turn ends / text streams / a permission is asked |
//! | `/sleep <ms>` | pause input |
//! | `/quit` | close the session now |
//! | `//text` | send a message that starts with `/` |
//!
//! Normalized events are printed as JSON lines, then one `summary` line. At end of input the
//! session is closed once the running turn (and any queued message) has finished.

use std::collections::{HashMap, VecDeque};
use std::io::BufRead;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use loom_engine::{AgentEvent, Decision, Delivery, EndReason, Session, SessionSpec};
use serde_json::{Value, json};

use super::{emit, provider};
use crate::args::Args;

enum In {
    Line(String),
    Eof,
    Event(AgentEvent),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Wait {
    Turn,
    Text,
    Permission,
    Until(Instant),
}

/// A parsed input line.
#[derive(Debug, PartialEq)]
enum Cmd {
    Send(String),
    Allow { req: Option<String>, scope: Scope },
    Deny { req: Option<String>, message: String },
    Interrupt,
    AutoAllow,
    Wait(WaitKind),
    Sleep(u64),
    Quit,
    Nothing,
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Scope {
    Once,
    /// The provider's suggested rule.
    Session,
    /// Every use of the tool, for the rest of the session.
    Tool,
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum WaitKind {
    Turn,
    Text,
    Permission,
}

fn parse_line(line: &str) -> Result<Cmd, String> {
    let line = line.trim_end_matches(['\r', '\n']);
    if line.trim().is_empty() {
        return Ok(Cmd::Nothing);
    }
    if let Some(rest) = line.strip_prefix("//") {
        return Ok(Cmd::Send(format!("/{rest}")));
    }
    let Some(command) = line.strip_prefix('/') else {
        return Ok(Cmd::Send(line.to_string()));
    };
    let mut words = command.split_whitespace();
    let name = words.next().unwrap_or("");
    let arg = words.next().map(str::to_string);
    match name {
        "allow" => Ok(Cmd::Allow { req: arg, scope: Scope::Once }),
        "allow-session" => Ok(Cmd::Allow { req: arg, scope: Scope::Session }),
        "allow-tool" => Ok(Cmd::Allow { req: arg, scope: Scope::Tool }),
        "deny" => Ok(Cmd::Deny { req: arg, message: words.collect::<Vec<_>>().join(" ") }),
        "interrupt" => Ok(Cmd::Interrupt),
        "auto-allow" => Ok(Cmd::AutoAllow),
        "quit" | "exit" => Ok(Cmd::Quit),
        "sleep" => arg.as_deref().and_then(|a| a.parse().ok()).map(Cmd::Sleep).ok_or_else(|| "/sleep needs milliseconds".to_string()),
        "wait" => match arg.as_deref() {
            None | Some("turn") => Ok(Cmd::Wait(WaitKind::Turn)),
            Some("text") => Ok(Cmd::Wait(WaitKind::Text)),
            Some("permission") => Ok(Cmd::Wait(WaitKind::Permission)),
            Some(other) => Err(format!("/wait {other}: expected turn, text or permission")),
        },
        other => Err(format!("unknown command /{other} (use //text to send a message starting with a slash)")),
    }
}

struct Driver {
    session: Box<dyn Session>,
    auto_allow: bool,
    lines: VecDeque<String>,
    waiting: Option<Wait>,
    /// Messages sent whose turn has not ended yet.
    open_turns: u32,
    /// Unanswered permission requests, oldest first, with the provider's session rule.
    pending: Vec<(String, Option<Value>)>,
    rules: HashMap<String, Option<Value>>,
    tools: HashMap<String, String>,
    text_seen: bool,
    interrupted_at: Option<Instant>,
    quit: bool,
    turns: u32,
    reasons: Vec<EndReason>,
    cost_total_usd: Option<f64>,
    exit_code: Option<Option<i32>>,
}

impl Driver {
    fn note(&self, level: &str, message: String) {
        emit(&json!({"type": "loomctl", "level": level, "message": message}));
    }

    fn take_request(&mut self, req: Option<String>) -> Option<(String, Option<Value>)> {
        let index = match &req {
            Some(id) => self.pending.iter().position(|(r, _)| r == id),
            None => if self.pending.is_empty() { None } else { Some(0) },
        };
        match index {
            Some(i) => Some(self.pending.remove(i)),
            // Not seen by us (yet): pass the id through and let the engine decide.
            None => req.map(|id| (id.clone(), self.rules.get(&id).cloned().flatten())),
        }
    }

    fn handle_line(&mut self, line: &str) {
        let cmd = match parse_line(line) {
            Ok(cmd) => cmd,
            Err(e) => return self.note("error", e),
        };
        let result = match cmd {
            Cmd::Nothing => Ok(()),
            Cmd::Send(text) => {
                let mode = if self.open_turns == 0 { Delivery::Now } else { Delivery::Steer };
                self.session.send(&text, mode).map(|_| self.open_turns += 1)
            }
            Cmd::Allow { req, scope } => match self.take_request(req) {
                Some((id, rule)) => {
                    let decision = match scope {
                        Scope::Once => Decision::AllowOnce,
                        Scope::Session => Decision::AllowSession { rule },
                        Scope::Tool => Decision::AllowSession { rule: self.tools.get(&id).map(|tool| loom_engine::claude::allow_tool_rule(tool)) },
                    };
                    self.session.answer_permission(&id, decision)
                }
                None => Err(anyhow::anyhow!("no pending permission request")),
            },
            Cmd::Deny { req, message } => {
                // `/deny not in this repo`: a first word that is not a request id belongs to the message.
                let (req, message) = match req {
                    Some(word) if !self.rules.contains_key(&word) => (None, format!("{word} {message}").trim().to_string()),
                    other => (other, message),
                };
                match self.take_request(req) {
                    Some((id, _)) => self.session.answer_permission(&id, Decision::Deny { message }),
                    None => Err(anyhow::anyhow!("no pending permission request")),
                }
            }
            Cmd::Interrupt => {
                self.interrupted_at = Some(Instant::now());
                self.session.interrupt()
            }
            Cmd::AutoAllow => {
                self.auto_allow = true;
                Ok(())
            }
            Cmd::Quit => {
                self.quit = true;
                Ok(())
            }
            Cmd::Sleep(ms) => {
                self.waiting = Some(Wait::Until(Instant::now() + Duration::from_millis(ms)));
                Ok(())
            }
            Cmd::Wait(kind) => {
                self.waiting = Some(match kind {
                    WaitKind::Turn => Wait::Turn,
                    WaitKind::Permission => Wait::Permission,
                    WaitKind::Text => {
                        self.text_seen = false;
                        Wait::Text
                    }
                });
                Ok(())
            }
        };
        if let Err(e) = result {
            self.note("error", format!("{}: {e:#}", line.trim()));
        }
    }

    fn handle_event(&mut self, ev: AgentEvent) {
        emit(&ev);
        match ev {
            AgentEvent::TextDelta { .. } => self.text_seen = true,
            AgentEvent::PermissionRequested { req, session_rule, tool, .. } => {
                self.rules.insert(req.clone(), session_rule.clone());
                self.tools.insert(req.clone(), tool.clone());
                if self.auto_allow {
                    match self.session.answer_permission(&req, Decision::AllowOnce) {
                        Ok(()) => self.note("info", format!("auto-allowed {tool} ({req})")),
                        Err(e) => self.note("error", format!("auto-allow {req}: {e:#}")),
                    }
                } else {
                    self.pending.push((req, session_rule));
                }
            }
            AgentEvent::Usage(u) => {
                if u.cost_total_usd.is_some() {
                    self.cost_total_usd = u.cost_total_usd;
                }
            }
            AgentEvent::TurnEnded { reason, .. } => {
                self.turns += 1;
                self.open_turns = self.open_turns.saturating_sub(1);
                self.pending.clear();
                if let Some(at) = self.interrupted_at.take() {
                    emit(&json!({"type": "loomctl", "level": "info", "message": "turn ended after interrupt", "after_interrupt_ms": at.elapsed().as_millis() as u64}));
                }
                self.reasons.push(reason);
            }
            // A message folded into the running turn (a steer) will not end a turn of its own.
            AgentEvent::MessageTaken { mid_turn: true } => self.open_turns = self.open_turns.saturating_sub(1).max(1),
            AgentEvent::Exited { code } => self.exit_code = Some(code),
            _ => {}
        }
    }

    fn wait_satisfied(&self) -> bool {
        match self.waiting {
            None => true,
            Some(Wait::Turn) => self.open_turns == 0,
            Some(Wait::Text) => self.text_seen,
            Some(Wait::Permission) => !self.pending.is_empty(),
            Some(Wait::Until(t)) => Instant::now() >= t,
        }
    }
}

pub fn run(args: &mut Args) -> anyhow::Result<i32> {
    let provider = provider(args)?;
    let auto_allow = args.flag("--auto-allow");
    let resume = args.flag("--resume");
    let native_id = match args.opt("--session-id")? {
        Some(id) => id,
        None if resume => anyhow::bail!("--resume needs --session-id <id>"),
        None => uuid::Uuid::new_v4().to_string(),
    };
    let wait_timeout = Duration::from_secs(args.parsed("--wait-timeout")?.unwrap_or(180));
    let spec = SessionSpec {
        native_id: native_id.clone(),
        resume,
        cwd: args.opt("--cwd")?.map(Into::into).unwrap_or_else(|| std::env::current_dir().unwrap_or_default()),
        model: args.opt("--model")?.unwrap_or_default(),
        effort: args.opt("--effort")?.unwrap_or_default(),
        permission_mode: args.opt("--permission-mode")?.unwrap_or_default(),
        brief_file: args.opt("--brief")?.map(Into::into),
        add_dirs: args.opts("--add-dir")?.into_iter().map(Into::into).collect(),
        name: args.opt("--name")?.unwrap_or_default(),
        max_budget_usd: args.parsed("--max-budget-usd")?,
        env: Vec::new(),
        session_file: None,
    };
    let rest = std::mem::replace(args, Args::new(Vec::new())).positionals()?;
    if !rest.is_empty() {
        anyhow::bail!("unexpected argument `{}` (messages are read from stdin)", rest[0]);
    }

    let (tx, rx) = mpsc::channel::<In>();
    let sink_tx = tx.clone();
    let session = provider.open(&spec, Box::new(move |ev| {
        let _ = sink_tx.send(In::Event(ev));
    }))?;
    let native_id = session.native_id().unwrap_or(&native_id).to_owned();
    emit(&json!({"type": "loomctl", "level": "info", "message": "session open", "native_id": native_id, "resume": resume, "pgid": session.pgid()}));

    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if tx.send(In::Line(line)).is_err() {
                return;
            }
        }
        let _ = tx.send(In::Eof);
    });

    let mut d = Driver {
        session,
        auto_allow,
        lines: VecDeque::new(),
        waiting: None,
        open_turns: 0,
        pending: Vec::new(),
        rules: HashMap::new(),
        tools: HashMap::new(),
        text_seen: false,
        interrupted_at: None,
        quit: false,
        turns: 0,
        reasons: Vec::new(),
        cost_total_usd: None,
        exit_code: None,
    };
    let mut eof = false;
    let mut wait_started = Instant::now();
    let mut timed_out = false;

    while d.exit_code.is_none() && !d.quit {
        if d.wait_satisfied() {
            d.waiting = None;
            if let Some(line) = d.lines.pop_front() {
                d.handle_line(&line);
                wait_started = Instant::now();
                continue;
            }
            if eof && d.open_turns == 0 {
                break;
            }
        } else if wait_started.elapsed() > wait_timeout {
            d.note("error", format!("gave up after {wait_timeout:?} waiting for {:?}", d.waiting.unwrap()));
            timed_out = true;
            break;
        }
        let tick = match d.waiting {
            Some(Wait::Until(t)) => t.saturating_duration_since(Instant::now()).max(Duration::from_millis(1)),
            _ => Duration::from_millis(250),
        };
        match rx.recv_timeout(tick) {
            Ok(In::Line(line)) => d.lines.push_back(line),
            Ok(In::Eof) => eof = true,
            Ok(In::Event(ev)) => d.handle_event(ev),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    d.session.close();
    // Print what the close produced, up to and including `Exited`.
    let deadline = Instant::now() + Duration::from_secs(3);
    while d.exit_code.is_none() && Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(In::Event(ev)) => d.handle_event(ev),
            Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    let failed = timed_out || d.reasons.iter().any(|r| matches!(r, EndReason::Error(_) | EndReason::UsageLimit { .. } | EndReason::MaxTurns));
    emit(&json!({
        "type": "summary", "ok": !failed, "native_id": native_id, "turns": d.turns, "reasons": d.reasons,
        "cost_total_usd": d.cost_total_usd, "exit_code": d.exit_code.flatten(),
    }));
    Ok(if failed { 1 } else { 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_parse_into_commands() {
        assert_eq!(parse_line("hello /there\n"), Ok(Cmd::Send("hello /there".into())));
        assert_eq!(parse_line("//etc/hosts please"), Ok(Cmd::Send("/etc/hosts please".into())));
        assert_eq!(parse_line("   "), Ok(Cmd::Nothing));
        assert_eq!(parse_line("/allow"), Ok(Cmd::Allow { req: None, scope: Scope::Once }));
        assert_eq!(parse_line("/allow-session r-1"), Ok(Cmd::Allow { req: Some("r-1".into()), scope: Scope::Session }));
        assert_eq!(parse_line("/allow-tool"), Ok(Cmd::Allow { req: None, scope: Scope::Tool }));
        assert_eq!(parse_line("/deny r-2 not in this repo"), Ok(Cmd::Deny { req: Some("r-2".into()), message: "not in this repo".into() }));
        assert_eq!(parse_line("/interrupt"), Ok(Cmd::Interrupt));
        assert_eq!(parse_line("/auto-allow"), Ok(Cmd::AutoAllow));
        assert_eq!(parse_line("/quit"), Ok(Cmd::Quit));
        assert_eq!(parse_line("/wait"), Ok(Cmd::Wait(WaitKind::Turn)));
        assert_eq!(parse_line("/wait text"), Ok(Cmd::Wait(WaitKind::Text)));
        assert_eq!(parse_line("/wait permission"), Ok(Cmd::Wait(WaitKind::Permission)));
        assert_eq!(parse_line("/sleep 250"), Ok(Cmd::Sleep(250)));
        assert!(parse_line("/sleep soon").is_err());
        assert!(parse_line("/wait forever").is_err());
        assert!(parse_line("/frobnicate").is_err());
    }
}
