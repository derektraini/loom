//! L1: the real `Claude` adapter (process spawn, pipes, control channel) against `fakeagent`.
//!
//! The binary comes from `loom_fakeagent::bin_path()`, which builds it on first use. Each test
//! gets its own temp dir, invocation log and state dir, passed through the spec's `env` so tests
//! can run in parallel without touching this process's environment.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use loom_engine::claude::Claude;
use loom_engine::{AgentEvent, Block, Cancel, Decision, Delivery, EndReason, Oneshot, Provider, Session, SessionSpec, TurnUsage};
use serde_json::{Value, json};

const WAIT: Duration = Duration::from_secs(20);

struct Fx {
    dir: PathBuf,
    log: PathBuf,
    scenario: PathBuf,
}

impl Fx {
    fn new(name: &str) -> Fx {
        let dir = std::env::temp_dir().join(format!("loom-engine-it-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let scenario = PathBuf::from(format!("{}/../../fixtures/scenarios/basic.json", env!("CARGO_MANIFEST_DIR")));
        Fx { log: dir.join("log"), dir, scenario }
    }

    fn with_scenario(name: &str, scenario: Value) -> Fx {
        let mut fx = Fx::new(name);
        fx.scenario = fx.dir.join("scenario.json");
        std::fs::write(&fx.scenario, scenario.to_string()).unwrap();
        fx
    }

    fn work(&self) -> PathBuf {
        self.dir.join("work")
    }

    fn env(&self) -> Vec<(String, String)> {
        vec![
            ("FAKEAGENT_LOG".into(), self.log.display().to_string()),
            ("FAKEAGENT_SCENARIO".into(), self.scenario.display().to_string()),
            ("LOOM_THREAD_ID".into(), "t-0001".into()),
            ("LOOM_OUTBOX".into(), self.dir.join("outbox").display().to_string()),
        ]
    }

    fn claude(&self) -> Claude {
        Claude::at(loom_fakeagent::bin_path())
    }

    fn session(&self, id: &str, resume: bool) -> SessionSpec {
        SessionSpec {
            native_id: id.into(),
            resume,
            cwd: self.work(),
            model: "haiku".into(),
            effort: "low".into(),
            permission_mode: "manual".into(),
            env: self.env(),
            name: "demo/t-0001 test".into(),
            ..Default::default()
        }
    }

    fn open(&self, id: &str, resume: bool) -> (Box<dyn Session>, Events) {
        let (tx, rx) = mpsc::channel();
        let session = self
            .claude()
            .open(&self.session(id, resume), Box::new(move |ev| {
                let _ = tx.send(ev);
            }))
            .unwrap();
        (session, Events { rx, seen: Vec::new() })
    }

    fn oneshot_spec(&self, prompt: &str) -> Oneshot {
        Oneshot {
            cwd: self.work(),
            prompt: prompt.into(),
            json_schema: Some(r#"{"type":"object","properties":{"say":{"type":"string"},"actions":{"type":"array"}},"required":["say","actions"]}"#.into()),
            model: "haiku".into(),
            effort: "low".into(),
            tools: vec!["Read".into(), "Glob".into(), "Grep".into()],
            env: self.env(),
            timeout_secs: 20,
            ..Default::default()
        }
    }

    fn oneshot(&self, prompt: &str) -> (loom_engine::TurnEnd, Vec<AgentEvent>) {
        let mut events = Vec::new();
        let end = self.claude().oneshot(&self.oneshot_spec(prompt), &mut |ev| events.push(ev), &mut |_| {}).unwrap();
        (end, events)
    }

    fn invocations(&self) -> Vec<Value> {
        loom_fakeagent::invocations(&self.log)
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// Events of one session, in arrival order.
struct Events {
    rx: Receiver<AgentEvent>,
    seen: Vec<AgentEvent>,
}

impl Events {
    /// Block until an event matching `pred` arrives; returns everything received since the last call.
    fn until(&mut self, what: &str, pred: impl Fn(&AgentEvent) -> bool) -> Vec<AgentEvent> {
        let start = self.seen.len();
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(ev) => {
                    let hit = pred(&ev);
                    self.seen.push(ev);
                    if hit {
                        return self.seen[start..].to_vec();
                    }
                }
                Err(_) => panic!("timed out waiting for {what}; got since last wait: {:#?}", &self.seen[start..]),
            }
        }
    }

    fn turn_end(&mut self) -> Vec<AgentEvent> {
        self.until("TurnEnded", |e| matches!(e, AgentEvent::TurnEnded { .. }))
    }

    fn exited(&mut self) -> Vec<AgentEvent> {
        self.until("Exited", |e| matches!(e, AgentEvent::Exited { .. }))
    }
}

fn end_of(events: &[AgentEvent]) -> (EndReason, String) {
    events
        .iter()
        .rev()
        .find_map(|e| match e {
            AgentEvent::TurnEnded { reason, final_text, .. } => Some((reason.clone(), final_text.clone())),
            _ => None,
        })
        .expect("a TurnEnded")
}

fn usage_of(events: &[AgentEvent]) -> TurnUsage {
    events.iter().rev().find_map(|e| if let AgentEvent::Usage(u) = e { Some(u.clone()) } else { None }).expect("a Usage")
}

fn count(events: &[AgentEvent], pred: impl Fn(&AgentEvent) -> bool) -> usize {
    events.iter().filter(|e| pred(e)).count()
}

fn text_of(events: &[AgentEvent]) -> String {
    events.iter().filter_map(|e| if let AgentEvent::TextDelta { text, .. } = e { Some(text.as_str()) } else { None }).collect()
}

fn argv(inv: &Value) -> Vec<String> {
    inv["argv"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_string()).collect()
}

fn has_pair(argv: &[String], flag: &str, value: &str) -> bool {
    argv.windows(2).any(|w| w[0] == flag && w[1] == value)
}

fn wait_gone(pid: i32) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while loom_engine::proc::is_alive(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!loom_engine::proc::is_alive(pid), "process group {pid} is still alive");
}

// ---- sessions ---------------------------------------------------------------------------------

#[test]
fn multi_turn_in_one_process() {
    let fx = Fx::new("multi");
    let (mut s, mut ev) = fx.open("sess-multi", false);
    assert!(s.is_alive());
    assert!(s.pgid() > 1);

    s.send("which turn is this?", Delivery::Now).unwrap();
    let t1 = ev.turn_end();
    assert_eq!(t1[0], AgentEvent::SessionStarted { native_id: "sess-multi".into(), model: "claude-haiku-5-5".into() });
    assert_eq!(t1[1], AgentEvent::TurnStarted);
    assert_eq!(text_of(&t1), "this is turn one");
    assert!(t1.contains(&AgentEvent::Message { blocks: vec![Block::Text { text: "this is turn one".into() }] }));
    assert_eq!(end_of(&t1), (EndReason::Completed, "this is turn one".into()));

    s.send("which turn is this?", Delivery::Now).unwrap();
    let t2 = ev.turn_end();
    assert_eq!(t2[0], AgentEvent::TurnStarted, "no second SessionStarted in the same process");
    assert_eq!(end_of(&t2), (EndReason::Completed, "this is turn two".into()));

    s.close();
    assert!(!s.is_alive());
    let tail = ev.exited();
    assert_eq!(tail.last(), Some(&AgentEvent::Exited { code: Some(0) }));
    assert_eq!(count(&ev.seen, |e| matches!(e, AgentEvent::Exited { .. })), 1);
    assert_eq!(count(&ev.seen, |e| matches!(e, AgentEvent::Raw { .. })), 0, "{:?}", ev.seen);

    let inv = fx.invocations();
    assert_eq!(inv.len(), 1, "both turns ran in one process");
    let a = argv(&inv[0]);
    assert!(has_pair(&a, "--session-id", "sess-multi") && has_pair(&a, "--permission-prompt-tool", "stdio"));
    assert!(has_pair(&a, "--input-format", "stream-json") && has_pair(&a, "--permission-mode", "manual"));
    assert!(a.contains(&"--name=demo/t-0001 test".to_string()));
    assert_eq!(inv[0]["env"]["LOOM_ROLE"], "thread");
    assert_eq!(inv[0]["env"]["LOOM_THREAD_ID"], "t-0001");
    assert_eq!(inv[0]["cwd"].as_str().map(|p| std::fs::canonicalize(p).unwrap()), Some(std::fs::canonicalize(fx.work()).unwrap()));
    assert_eq!(inv[0]["stdin"].as_array().unwrap().len(), 2);
    assert_eq!(inv[0]["stdin"][0]["message"]["content"][0]["text"], "which turn is this?");
}

#[test]
fn permission_allow_once_allow_session_and_deny() {
    let fx = Fx::new("perm");
    let (mut s, mut ev) = fx.open("sess-perm", false);
    let ask = |ev: &mut Events| -> (String, Option<Value>) {
        let got = ev.until("PermissionRequested", |e| matches!(e, AgentEvent::PermissionRequested { .. }));
        match got.last().unwrap() {
            AgentEvent::PermissionRequested { req, tool, input, session_rule, .. } => {
                assert!(tool == "Bash" || tool == "Write");
                assert!(input.is_object());
                (req.clone(), session_rule.clone())
            }
            _ => unreachable!(),
        }
    };

    // 1. Allow once: the tool runs, and the next call asks again.
    s.send("use bash", Delivery::Now).unwrap();
    let (req, rule) = ask(&mut ev);
    assert_eq!(rule.as_ref().unwrap()["destination"], "session");
    s.answer_permission(&req, Decision::AllowOnce).unwrap();
    let t = ev.turn_end();
    assert!(matches!(t.iter().find(|e| matches!(e, AgentEvent::ToolFinished { .. })).unwrap(), AgentEvent::ToolFinished { is_error: false, excerpt, .. } if excerpt == "total 0"));
    assert_eq!(end_of(&t).1, "bash step finished");
    assert!(s.answer_permission(&req, Decision::AllowOnce).is_err(), "a request can be answered once");

    // 2. Asked again; allow for the session (rule taken from the request).
    s.send("use bash", Delivery::Now).unwrap();
    let (req, _) = ask(&mut ev);
    s.answer_permission(&req, Decision::AllowSession { rule: None }).unwrap();
    ev.turn_end();

    // 3. Same tool again: no prompt this time.
    s.send("use bash", Delivery::Now).unwrap();
    let t = ev.turn_end();
    assert_eq!(count(&t, |e| matches!(e, AgentEvent::PermissionRequested { .. })), 0, "session rule was installed");
    assert_eq!(count(&t, |e| matches!(e, AgentEvent::ToolFinished { is_error: false, .. })), 1);

    // 4. A different tool still asks; deny it. The turn continues with an error result.
    s.send("use write", Delivery::Now).unwrap();
    let (req, _) = ask(&mut ev);
    s.answer_permission(&req, Decision::Deny { message: "not in this repo".into() }).unwrap();
    let t = ev.turn_end();
    assert!(matches!(t.iter().find(|e| matches!(e, AgentEvent::ToolFinished { .. })).unwrap(), AgentEvent::ToolFinished { is_error: true, excerpt, .. } if excerpt == "not in this repo"));
    assert_eq!(end_of(&t), (EndReason::Completed, "write step finished".into()));

    assert!(s.answer_permission("no-such-request", Decision::AllowOnce).is_err());
    s.close();
    ev.exited();

    // What the CLI actually received.
    let perms = fx.invocations()[0]["permissions"].as_array().unwrap().clone();
    assert_eq!(perms.len(), 3);
    assert_eq!(perms[0]["response"], json!({"behavior": "allow", "updatedInput": {"command": "ls -la"}}));
    assert_eq!(
        perms[1]["response"],
        json!({"behavior": "allow", "updatedInput": {"command": "ls -la"},
               "updatedPermissions": [{"type": "addRules", "rules": [{"toolName": "Bash"}], "behavior": "allow", "destination": "session"}]})
    );
    assert_eq!(perms[2]["response"], json!({"behavior": "deny", "message": "not in this repo"}));
}

#[test]
fn interrupt_ends_a_long_turn_within_two_seconds_and_the_session_stays_usable() {
    let fx = Fx::new("interrupt");
    let (mut s, mut ev) = fx.open("sess-int", false);
    s.send("long task please", Delivery::Now).unwrap();
    ev.until("first text", |e| matches!(e, AgentEvent::TextDelta { .. }));
    let t0 = Instant::now();
    s.interrupt().unwrap();
    let t = ev.turn_end();
    let took = t0.elapsed();
    assert!(took < Duration::from_secs(2), "interrupt took {took:?}");
    let (reason, final_text) = end_of(&t);
    assert_eq!(reason, EndReason::Interrupted);
    assert!(final_text.starts_with("tick ") && final_text.len() < 3000 * 5, "partial text survives: {final_text:?}");
    assert!(s.is_alive(), "an interrupt ends the turn, not the process");

    s.send("hello again", Delivery::Now).unwrap();
    let t = ev.turn_end();
    assert_eq!(end_of(&t).0, EndReason::Completed);
    assert!(text_of(&t).starts_with("ack: hello again"));

    s.close();
    // Like the real CLI, the process exits 1 after an interrupted turn; that is not a failure.
    assert_eq!(ev.exited().last(), Some(&AgentEvent::Exited { code: Some(1) }));
    assert_eq!(count(&ev.seen, |e| matches!(e, AgentEvent::TurnEnded { .. })), 2, "no synthesized error for the benign exit");
}

#[test]
fn resume_in_a_second_process_keeps_the_session_and_the_cumulative_cost() {
    let fx = Fx::new("resume");
    let (mut s, mut ev) = fx.open("sess-resume", false);
    s.send("which turn is this?", Delivery::Now).unwrap();
    let t1 = ev.turn_end();
    assert_eq!(usage_of(&t1), TurnUsage { input: 100, output: 20, cache_read: 1000, cache_write: 50, cost_total_usd: Some(0.001), context_window: Some(200_000), model: Some("claude-haiku-5-5".into()) });
    s.send("expensive question", Delivery::Now).unwrap();
    let t2 = ev.turn_end();
    let u2 = usage_of(&t2);
    assert_eq!((u2.input, u2.output, u2.context_window), (5000, 900, Some(1_000_000)), "a rule can override usage");
    assert_eq!(u2.cost_total_usd, Some(0.002));
    s.close();
    ev.exited();

    // Second process, same native id.
    let (mut s, mut ev) = fx.open("sess-resume", true);
    s.send("which turn is this?", Delivery::Now).unwrap();
    let t3 = ev.turn_end();
    assert_eq!(t3[0], AgentEvent::SessionStarted { native_id: "sess-resume".into(), model: "claude-haiku-5-5".into() });
    assert!(text_of(&t3).starts_with("ack: which turn"), "turn 3 of the session, so neither turn rule matches: {t3:?}");
    // A2: the counter is cumulative for the session and is surfaced exactly as reported.
    assert_eq!(usage_of(&t3).cost_total_usd, Some(0.003));
    assert_eq!(usage_of(&t3).input, 100, "tokens are per turn");
    s.close();
    ev.exited();

    let inv = fx.invocations();
    assert_eq!(inv.len(), 2);
    assert!(has_pair(&argv(&inv[0]), "--session-id", "sess-resume") && !argv(&inv[0]).contains(&"--resume".to_string()));
    assert!(has_pair(&argv(&inv[1]), "--resume", "sess-resume") && !argv(&inv[1]).contains(&"--session-id".to_string()));
    assert_eq!(inv[1]["turns"][0]["turn"], 3);
}

#[test]
fn resuming_an_unknown_session_reports_the_cli_error() {
    let fx = Fx::new("resume-unknown");
    let (mut s, mut ev) = fx.open("never-created", true);
    let _ = s.send("hello?", Delivery::Now);
    let all = ev.exited();
    let (reason, _) = end_of(&all);
    assert_eq!(reason, EndReason::Error("No conversation found with session ID: never-created".into()));
    assert_eq!(count(&all, |e| matches!(e, AgentEvent::TurnEnded { .. })), 1);
    assert_eq!(count(&all, |e| matches!(e, AgentEvent::Usage(_))), 0, "a zero cost must not look like a counter reset");
    assert!(all.contains(&AgentEvent::Stderr { line: "No conversation found with session ID: never-created".into() }));
    assert_eq!(all.last(), Some(&AgentEvent::Exited { code: Some(1) }));
    assert!(!s.is_alive());
    assert!(s.send("anyone?", Delivery::Now).is_err());
}

#[test]
fn reusing_a_session_id_without_resume_fails_the_pending_turn() {
    let fx = Fx::new("reuse");
    let (mut s, mut ev) = fx.open("sess-reuse", false);
    s.send("hi", Delivery::Now).unwrap();
    ev.turn_end();
    s.close();
    ev.exited();

    let (mut s, mut ev) = fx.open("sess-reuse", false);
    let sent = s.send("hi again", Delivery::Now);
    let all = ev.exited();
    // The CLI prints to stderr and dies without a `result`. Either the send was refused because
    // the process was already gone, or the message went out and its turn must still be ended.
    assert!(all.contains(&AgentEvent::Stderr { line: "Error: Session ID sess-reuse is already in use.".into() }));
    assert_eq!(all.last(), Some(&AgentEvent::Exited { code: Some(1) }));
    if sent.is_ok() {
        match end_of(&all).0 {
            EndReason::Error(text) => assert!(text.contains("process exited (code 1)") && text.contains("already in use"), "{text}"),
            other => panic!("{other:?}"),
        }
    } else {
        assert_eq!(count(&all, |e| matches!(e, AgentEvent::TurnEnded { .. })), 0);
    }
}

#[test]
fn mid_turn_crash_synthesizes_an_error_then_exited() {
    let fx = Fx::new("crash");
    let (mut s, mut ev) = fx.open("sess-crash", false);
    s.send("crash now", Delivery::Now).unwrap();
    let all = ev.exited();
    assert_eq!(text_of(&all), "about to crash");
    let n = all.len();
    assert_eq!(all[n - 1], AgentEvent::Exited { code: Some(3) });
    assert_eq!(
        all[n - 2],
        AgentEvent::TurnEnded { reason: EndReason::Error("process exited (code 3) before the turn finished".into()), final_text: "about to crash".into(), structured: None }
    );
    assert_eq!(count(&all, |e| matches!(e, AgentEvent::TurnEnded { .. })), 1);
    assert_eq!(count(&all, |e| matches!(e, AgentEvent::Exited { .. })), 1);
    assert!(!s.is_alive());

    // Crash recovery is the normal path: respawn with --resume and carry on.
    let (mut s, mut ev) = fx.open("sess-crash", true);
    s.send("are you back?", Delivery::Now).unwrap();
    assert_eq!(end_of(&ev.turn_end()).0, EndReason::Completed);
    s.close();
}

#[test]
fn model_error_and_usage_limit_results() {
    let fx = Fx::new("errors");
    let (mut s, mut ev) = fx.open("sess-err", false);
    s.send("model error please", Delivery::Now).unwrap();
    let t = ev.turn_end();
    assert_eq!(end_of(&t), (EndReason::Error("API Error: 500 internal server error".into()), "API Error: 500 internal server error".into()));
    assert!(s.is_alive(), "is_error with subtype success is a failed turn, not a dead process");

    let before = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    s.send("hit the limit", Delivery::Now).unwrap();
    let t = ev.turn_end();
    let resets = t
        .iter()
        .find_map(|e| match e {
            AgentEvent::RateLimit { status, resets_at, five_hour, .. } if status == "rejected" => {
                assert_eq!(*five_hour, Some(1.0));
                *resets_at
            }
            _ => None,
        })
        .expect("a rejected RateLimit event");
    assert!((before + 1..=before + 4).contains(&resets), "{resets} vs {before}");
    assert_eq!(end_of(&t).0, EndReason::UsageLimit { resets_at: Some(resets) });

    s.send("failing tool", Delivery::Now).unwrap();
    let t = ev.turn_end();
    assert!(t.iter().any(|e| matches!(e, AgentEvent::ToolFinished { is_error: true, excerpt, .. } if excerpt == "exit status 1")));
    assert_eq!(count(&t, |e| matches!(e, AgentEvent::PermissionRequested { .. })), 0);
    s.close();
}

#[test]
fn a_message_sent_mid_turn_runs_as_the_next_turn() {
    let fx = Fx::with_scenario(
        "steer",
        json!({"rules": [
            {"when": {"contains": "first"}, "script": [{"text": "one ", "repeat": 20, "delay_ms": 10}]},
            {"when": {"contains": "second"}, "script": [{"text": "two"}]}
        ]}),
    );
    let (mut s, mut ev) = fx.open("sess-steer", false);
    s.send("first", Delivery::Now).unwrap();
    ev.until("first text", |e| matches!(e, AgentEvent::TextDelta { .. }));
    s.send("second", Delivery::Steer).unwrap();
    let t1 = ev.turn_end();
    assert_eq!(end_of(&t1).0, EndReason::Completed);
    assert!(end_of(&t1).1.starts_with("one one"));
    let t2 = ev.turn_end();
    assert_eq!(end_of(&t2), (EndReason::Completed, "two".into()));
    s.close();
    assert_eq!(ev.exited().last(), Some(&AgentEvent::Exited { code: Some(0) }));
}

#[test]
fn every_script_step_kind_runs_through_the_adapter() {
    let fx = Fx::new("steps");
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git").args(args).current_dir(fx.work()).output().expect("git");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    git(&["init", "-q", "-b", "main"]);

    let (mut s, mut ev) = fx.open("sess-steps", false);
    s.send("do the work", Delivery::Now).unwrap();
    let asked = ev.until("PermissionRequested", |e| matches!(e, AgentEvent::PermissionRequested { .. }));
    let Some(AgentEvent::PermissionRequested { req, tool, input, description, .. }) = asked.last().cloned() else { unreachable!() };
    assert_eq!((tool.as_str(), description.as_str()), ("Bash", "Create fix.txt"));
    assert_eq!(input["command"], "touch fix.txt");
    assert!(asked.contains(&AgentEvent::ThinkingDelta { block: 0, text: "I should touch the".into() }) || count(&asked, |e| matches!(e, AgentEvent::ThinkingDelta { .. })) >= 1);
    assert!(asked.contains(&AgentEvent::Message { blocks: vec![Block::Thinking { text: "I should touch the file, then commit.".into() }] }));
    assert!(asked.contains(&AgentEvent::ToolStarted { id: "toolu_fake_000003".into(), name: "Bash".into(), input: input.clone() }));
    s.answer_permission(&req, Decision::AllowOnce).unwrap();
    let rest = ev.turn_end();

    assert_eq!(std::fs::read_to_string(fx.work().join("fix.txt")).unwrap(), "ok\n");
    assert_eq!(git(&["log", "--format=%an <%ae> %s"]), "fake <fake@example.invalid> fix: stabilise the login test");
    assert_eq!(std::fs::read_to_string(fx.dir.join("outbox/notes.md")).unwrap(), "# Notes\nLogin test needs TZ=UTC.\n");
    let (reason, final_text) = end_of(&rest);
    assert_eq!(reason, EndReason::Completed);
    let body = final_text.strip_prefix("```loom-report\n").and_then(|t| t.strip_suffix("\n```")).expect("a fenced loom-report block");
    let report: Value = serde_json::from_str(body).unwrap();
    assert_eq!(report["status"], "done");
    assert_eq!(report["remember"][0]["kind"], "pitfall");
    s.close();
    ev.exited();
    assert_eq!(count(&ev.seen, |e| matches!(e, AgentEvent::Raw { .. } | AgentEvent::Stderr { .. })), 0, "{:?}", ev.seen);
}

#[test]
fn dropping_a_session_kills_its_process_group() {
    let fx = Fx::new("drop");
    let (mut s, mut ev) = fx.open("sess-drop", false);
    s.send("long task", Delivery::Now).unwrap();
    ev.until("first text", |e| matches!(e, AgentEvent::TextDelta { .. }));
    let pgid = s.pgid();
    assert!(loom_engine::proc::is_alive(pgid));
    drop(s);
    wait_gone(pgid);
    let all = ev.exited();
    assert!(matches!(end_of(&all).0, EndReason::Error(_)), "the open turn is closed out");
}

// ---- one-shots --------------------------------------------------------------------------------

#[test]
fn oneshot_envelope_streams_structured_deltas() {
    let fx = Fx::new("oneshot");
    let system = fx.dir.join("coordinator.md");
    std::fs::write(&system, "You are the coordinator.").unwrap();
    let mut spec = fx.oneshot_spec("<project name=\"demo\"/>\n<event type=\"user_message\">What is 2+2?</event>");
    spec.system_prompt_file = Some(system.clone());
    spec.max_budget_usd = Some(0.25);
    let mut events = Vec::new();
    let mut handles: Vec<Arc<dyn Cancel>> = Vec::new();
    let end = fx.claude().oneshot(&spec, &mut |ev| events.push(ev), &mut |c| handles.push(c)).unwrap();
    assert_eq!(handles.len(), 1, "on_spawn hands out a cancel handle");

    let expected = json!({"say": "2 + 2 = 4.", "actions": []});
    assert_eq!(end.reason, EndReason::Completed);
    assert_eq!(end.structured, Some(expected.clone()));
    assert_eq!(end.exit_code, Some(0));
    assert_eq!(end.usage.cost_total_usd, Some(0.0005));
    assert_eq!((end.usage.input, end.usage.output), (100, 20));

    let deltas: Vec<&str> = events.iter().filter_map(|e| if let AgentEvent::StructuredDelta { partial_json } = e { Some(partial_json.as_str()) } else { None }).collect();
    assert!(deltas.len() >= 2, "the envelope streams in several pieces: {deltas:?}");
    assert!(deltas.concat().starts_with("{\"say\":\"2 + 2"), "say comes first: {}", deltas.concat());
    assert_eq!(serde_json::from_str::<Value>(&deltas.concat()).unwrap(), expected);
    assert_eq!(count(&events, |e| matches!(e, AgentEvent::ToolStarted { .. } | AgentEvent::ToolFinished { .. })), 0);
    assert_eq!(events.last(), Some(&AgentEvent::Exited { code: Some(0) }));
    assert!(matches!(events[0], AgentEvent::SessionStarted { .. }));

    let inv = fx.invocations();
    assert_eq!(inv.len(), 1);
    assert_eq!(inv[0]["prompt"], spec.prompt.as_str(), "the prompt travels on stdin");
    assert_eq!(inv[0]["env"]["LOOM_ROLE"], "coordinator");
    let a = argv(&inv[0]);
    for (flag, value) in [("--tools", "Read,Glob,Grep"), ("--permission-mode", "dontAsk"), ("--setting-sources", ""), ("--max-budget-usd", "0.25"), ("--model", "haiku")] {
        assert!(has_pair(&a, flag, value), "{flag} {value} in {a:?}");
    }
    assert!(has_pair(&a, "--system-prompt-file", &system.display().to_string()));
    assert!(a.contains(&"--json-schema".to_string()) && a.contains(&"--strict-mcp-config".to_string()) && a.contains(&"--disable-slash-commands".to_string()));
    assert!(!a.contains(&"--input-format".to_string()) && !a.contains(&"--permission-prompt-tool".to_string()));
}

#[test]
fn oneshot_plain_text_has_no_structured_output() {
    let fx = Fx::new("oneshot-text");
    let (end, events) = fx.oneshot("<event type=\"user_message\">plain text please</event>");
    assert_eq!(end.reason, EndReason::Completed);
    assert_eq!(end.structured, None);
    assert!(end.final_text.contains("```json\n{\"say\": \"fenced\""), "{}", end.final_text);
    assert_eq!(text_of(&events), end.final_text);
    assert_eq!(count(&events, |e| matches!(e, AgentEvent::StructuredDelta { .. })), 0);
}

#[test]
fn oneshot_default_rule_and_usage_override_and_delay() {
    let fx = Fx::new("oneshot-misc");
    let (end, _) = fx.oneshot("<event type=\"user_message\">nothing matches this</event>");
    assert_eq!(end.structured, Some(json!({"say": "(fakeagent: no rule matched)", "actions": []})));
    let (end, _) = fx.oneshot("<event type=\"thread_reports\">t-0001 done</event>");
    assert_eq!((end.usage.input, end.usage.output, end.usage.cost_total_usd), (300, 40, Some(0.002)));
    let t0 = Instant::now();
    let (end, _) = fx.oneshot("take your time");
    assert!(t0.elapsed() >= Duration::from_millis(300));
    assert_eq!(end.structured.unwrap()["say"], "Sorry for the wait.");
    // `attempt` lets a retry of the identical prompt get a different answer.
    let (first, _) = fx.oneshot("flaky coordinator");
    assert_eq!(first.reason, EndReason::Error("API Error: 529 overloaded".into()));
    let (second, _) = fx.oneshot("flaky coordinator");
    assert_eq!(second.structured.unwrap()["say"], "Second attempt worked.");
}

#[test]
fn oneshot_is_error_with_subtype_success_is_an_error() {
    let fx = Fx::new("oneshot-fail");
    let (end, events) = fx.oneshot("please fail");
    assert_eq!(end.reason, EndReason::Error("API Error: 500 internal server error".into()));
    assert_eq!(end.structured, None);
    assert_eq!(end.exit_code, Some(1));
    assert_eq!(count(&events, |e| matches!(e, AgentEvent::TurnEnded { .. })), 1);
}

#[test]
fn oneshot_process_death_without_a_result() {
    let fx = Fx::new("oneshot-crash");
    let (end, events) = fx.oneshot("please crash");
    assert_eq!(end.reason, EndReason::Error("process exited (code 7) before the turn finished".into()));
    assert_eq!(end.exit_code, Some(7));
    let n = events.len();
    assert!(matches!(events[n - 2], AgentEvent::TurnEnded { .. }));
    assert_eq!(events[n - 1], AgentEvent::Exited { code: Some(7) });
}

#[test]
fn oneshot_timeout_kills_the_group_and_reports_timeout() {
    let fx = Fx::new("oneshot-timeout");
    let mut spec = fx.oneshot_spec("please hang");
    spec.timeout_secs = 1;
    let mut events = Vec::new();
    let t0 = Instant::now();
    let end = fx.claude().oneshot(&spec, &mut |ev| events.push(ev), &mut |_| {}).unwrap();
    let took = t0.elapsed();
    assert!(took >= Duration::from_secs(1) && took < Duration::from_secs(6), "{took:?}");
    assert_eq!(end.reason, EndReason::Error("timeout".into()));
    assert_eq!(end.exit_code, None, "killed by a signal");
    assert!(events.contains(&AgentEvent::TurnEnded { reason: EndReason::Error("timeout".into()), final_text: String::new(), structured: None }));
    assert_eq!(events.last(), Some(&AgentEvent::Exited { code: None }));
    wait_gone(fx.invocations()[0]["pid"].as_i64().unwrap() as i32);
}

#[test]
fn oneshot_can_be_cancelled_from_another_thread() {
    let fx = Fx::new("oneshot-cancel");
    let spec = fx.oneshot_spec("please hang");
    let slot: Arc<Mutex<Option<Arc<dyn Cancel>>>> = Arc::new(Mutex::new(None));
    let canceller = {
        let slot = slot.clone();
        std::thread::spawn(move || {
            loop {
                if let Some(handle) = slot.lock().unwrap().clone() {
                    std::thread::sleep(Duration::from_millis(300));
                    handle.cancel();
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        })
    };
    let t0 = Instant::now();
    let end = fx.claude().oneshot(&spec, &mut |_| {}, &mut |c| *slot.lock().unwrap() = Some(c)).unwrap();
    canceller.join().unwrap();
    assert!(t0.elapsed() < Duration::from_secs(5), "{:?}", t0.elapsed());
    assert_eq!(end.reason, EndReason::Interrupted);
}

#[test]
fn a_large_prompt_does_not_deadlock_on_the_pipe() {
    let fx = Fx::new("oneshot-big");
    let prompt = format!("{}\n<event type=\"user_message\">What is 2+2?</event>", "context line that pads the prompt\n".repeat(40_000));
    assert!(prompt.len() > 1_000_000);
    let (end, _) = fx.oneshot(&prompt);
    assert_eq!(end.structured.unwrap()["say"], "2 + 2 = 4.");
    assert_eq!(fx.invocations()[0]["prompt"].as_str().unwrap().len(), prompt.len());
}

// ---- probe ------------------------------------------------------------------------------------

#[test]
fn probe_accepts_the_fake_cli_and_reports_a_missing_one() {
    let fx = Fx::new("probe");
    let probe = fx.claude().probe();
    assert_eq!(probe.provider, "claude");
    assert_eq!(probe.version.as_deref(), Some("2.1.326"));
    assert_eq!(probe.signed_in, Some(true));
    assert_eq!(probe.source, "config");
    assert_eq!(probe.path.as_deref(), Some(loom_fakeagent::bin_path().as_path()));
    assert!(probe.usable(), "{:?}", probe.problems);

    let missing = Claude::at(fx.dir.join("no-such-claude")).probe();
    assert!(!missing.usable());
    assert!(missing.problems[0].starts_with("not an executable file"), "{:?}", missing.problems);
    assert!(Claude::at(fx.dir.join("no-such-claude")).open(&fx.session("x", false), Box::new(|_| {})).is_err());
}

#[test]
fn probe_flags_an_old_or_signed_out_cli() {
    let fx = Fx::new("probe-old");
    // A wrapper script stands in for an outdated, signed-out install.
    let old = fx.dir.join("old-claude");
    std::fs::write(&old, format!("#!/bin/sh\nFAKEAGENT_VERSION='2.1.100 (Claude Code)' FAKEAGENT_LOGGED_IN=0 exec '{}' \"$@\"\n", loom_fakeagent::bin_path().display())).unwrap();
    make_executable(&old);
    let probe = Claude::at(&old).probe();
    assert_eq!(probe.version.as_deref(), Some("2.1.100"));
    assert_eq!(probe.signed_in, Some(false));
    assert_eq!(probe.problems.len(), 2, "{:?}", probe.problems);
    assert!(probe.problems[0].starts_with("too old (2.1.100 < 2.1.280)"));
    assert!(probe.problems[1].starts_with("not signed in"));
}

fn make_executable(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}
