//! The pi adapter driven end to end against fakeagent's pi mode (`--mode rpc` / `--mode json`).

use loom_engine::pi::Pi;
use loom_engine::{AgentEvent, Delivery, EndReason, Oneshot, Provider, SessionSpec};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::Duration;

fn temp(tag: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let p = std::env::temp_dir().join(format!("loom-pi-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

struct Fx {
    dir: PathBuf,
    env: Vec<(String, String)>,
}

fn fx(tag: &str, rules: serde_json::Value) -> Fx {
    let dir = temp(tag);
    let scenario = dir.join("scenario.json");
    std::fs::write(&scenario, serde_json::json!({ "rules": rules }).to_string()).unwrap();
    std::fs::create_dir_all(dir.join("work")).unwrap();
    let env = vec![("FAKEAGENT_SCENARIO".to_owned(), scenario.to_string_lossy().into_owned()), ("FAKEAGENT_LOG".to_owned(), dir.join("log").to_string_lossy().into_owned())];
    Fx { dir, env }
}

fn spec(f: &Fx, id: &str) -> SessionSpec {
    SessionSpec { native_id: id.into(), cwd: f.dir.join("work"), model: "haiku".into(), effort: "low".into(), brief_file: Some(f.dir.join("thread/brief.md")), env: f.env.clone(), name: "test".into(), ..SessionSpec::default() }
}

/// Collect events until a turn ends (or the process exits).
fn turn(rx: &mpsc::Receiver<AgentEvent>) -> Vec<AgentEvent> {
    let mut out = Vec::new();
    loop {
        let ev = rx.recv_timeout(Duration::from_secs(10)).expect("an event within 10 s");
        let done = matches!(ev, AgentEvent::TurnEnded { .. } | AgentEvent::Exited { .. });
        out.push(ev);
        if done {
            return out;
        }
    }
}

#[test]
fn probe_reports_version_and_readiness() {
    let p = Pi::at(loom_fakeagent::bin_path()).probe();
    assert!(p.usable(), "{:?}", p.problems);
    assert_eq!(p.signed_in, Some(true));
    assert!(p.version.is_some());
}

#[test]
fn a_session_streams_text_reports_usage_and_resumes_with_a_growing_cost() {
    let f = fx("session", serde_json::json!([
        {"when": {"role": "thread", "contains": "first"}, "script": [{"text": "Hello from pi"}, {"tool": "Bash", "input": {"command": "ls"}, "result": "a.txt"}, {"report": {"status": "done", "summary": "First done"}}]},
        {"when": {"role": "thread", "contains": "second"}, "script": [{"text": "Second answer"}]}
    ]));
    let pi = Pi::at(loom_fakeagent::bin_path());
    let (tx, rx) = mpsc::channel();
    let mut s = pi.open(&spec(&f, "sess-1"), Box::new(move |ev| drop(tx.send(ev)))).unwrap();
    s.send("first job", Delivery::Now).unwrap();
    let evs = turn(&rx);
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::SessionStarted { native_id, model } if native_id == "sess-1" && model == "claude-haiku-5-5")), "{evs:?}");
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::TextDelta { .. })));
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::ToolStarted { name, .. } if name == "bash")));
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::ToolFinished { excerpt, .. } if excerpt == "a.txt")));
    let usage = evs.iter().find_map(|e| if let AgentEvent::Usage(u) = e { Some(u.clone()) } else { None }).unwrap();
    // Three assistant messages in the turn, usage summed across them; cost cumulative.
    assert_eq!((usage.input, usage.output), (300, 60));
    assert!((usage.cost_total_usd.unwrap() - 0.003).abs() < 1e-9);
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Completed, final_text, .. }) if final_text.contains("loom-report")));
    s.close();
    assert!(matches!(turn(&rx).last(), Some(AgentEvent::Exited { code: Some(0) })));

    // A second process with the same session id continues it: the cumulative cost keeps growing.
    let (tx, rx) = mpsc::channel();
    let mut s = pi.open(&spec(&f, "sess-1"), Box::new(move |ev| drop(tx.send(ev)))).unwrap();
    s.send("second job", Delivery::Now).unwrap();
    let evs = turn(&rx);
    let usage = evs.iter().find_map(|e| if let AgentEvent::Usage(u) = e { Some(u.clone()) } else { None }).unwrap();
    assert!((usage.cost_total_usd.unwrap() - 0.004).abs() < 1e-9, "seeded from session stats: {:?}", usage.cost_total_usd);
    let calls = loom_fakeagent::invocations(&f.dir.join("log"));
    assert_eq!(calls.len(), 2);
    assert_eq!((calls[0]["resume"].as_bool(), calls[1]["resume"].as_bool()), (Some(false), Some(true)));
    let argv: Vec<&str> = calls[1]["argv"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
    assert!(argv.windows(2).any(|w| w[0] == "--session-id" && w[1] == "sess-1") && argv.windows(2).any(|w| w[0] == "--model" && w[1] == "anthropic/claude-haiku-5-5"));
    assert_eq!(calls[1]["env"]["LOOM_ROLE"], "thread");
    s.close();
}

#[test]
fn abort_interrupts_a_long_turn() {
    let f = fx("abort", serde_json::json!([{"when": {"role": "thread"}, "script": [{"text": "tick ", "repeat": 2000, "delay_ms": 10}]}]));
    let pi = Pi::at(loom_fakeagent::bin_path());
    let (tx, rx) = mpsc::channel();
    let mut s = pi.open(&spec(&f, "sess-abort"), Box::new(move |ev| drop(tx.send(ev)))).unwrap();
    s.send("go", Delivery::Now).unwrap();
    // Wait for streaming to begin, then abort.
    loop {
        if matches!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), AgentEvent::TextDelta { .. }) {
            break;
        }
    }
    let t0 = std::time::Instant::now();
    s.interrupt().unwrap();
    let evs = turn(&rx);
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Interrupted, .. })), "{:?}", evs.last());
    assert!(t0.elapsed() < Duration::from_secs(2));
    assert!(s.answer_permission("x", loom_engine::Decision::AllowOnce).is_err(), "pi has no permission prompts");
    s.close();
}

#[test]
fn a_mid_turn_crash_ends_the_turn_with_an_error() {
    let f = fx("crash", serde_json::json!([{"when": {"role": "thread"}, "script": [{"text": "about to die"}, {"exit": 3}]}]));
    let pi = Pi::at(loom_fakeagent::bin_path());
    let (tx, rx) = mpsc::channel();
    let mut s = pi.open(&spec(&f, "sess-crash"), Box::new(move |ev| drop(tx.send(ev)))).unwrap();
    s.send("go", Delivery::Now).unwrap();
    let evs = turn(&rx);
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Error(e), .. }) if e.contains("process exited")), "{:?}", evs.last());
    assert!(matches!(turn(&rx).last(), Some(AgentEvent::Exited { code: Some(3) })));
    s.close();
}

#[test]
fn the_coordinator_one_shot_returns_a_fenced_envelope_as_text() {
    let f = fx("oneshot", serde_json::json!([
        {"when": {"role": "coordinator", "event_contains": "2+2"}, "envelope": {"say": "4", "actions": []}},
        {"when": {"role": "coordinator", "event_contains": "fail"}, "fail": "529 overloaded"}
    ]));
    let pi = Pi::at(loom_fakeagent::bin_path());
    let system = f.dir.join("system.md");
    std::fs::write(&system, "You are the coordinator.").unwrap();
    let one = |prompt: &str| Oneshot { cwd: f.dir.join("work"), prompt: prompt.into(), system_prompt_file: Some(system.clone()), model: "haiku".into(), effort: "low".into(), env: f.env.clone(), timeout_secs: 10, ..Oneshot::default() };
    let end = pi.oneshot(&one("<event type=\"user_message\">\nWhat is 2+2?\n</event>"), &mut |_| {}, &mut |_| {}).unwrap();
    assert_eq!(end.reason, EndReason::Completed);
    assert!(end.structured.is_none(), "pi has no schema output");
    assert!(end.final_text.contains("```json") && end.final_text.contains("\"say\": \"4\""), "{}", end.final_text);
    assert_eq!(end.usage.input, 100);
    let calls = loom_fakeagent::invocations(&f.dir.join("log"));
    let argv: Vec<&str> = calls[0]["argv"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
    assert!(argv.contains(&"--no-session") && argv.contains(&"--no-tools") && argv.windows(2).any(|w| w[0] == "--system-prompt" && w[1] == "You are the coordinator."));
    assert!(calls[0]["prompt"].as_str().unwrap().contains("What is 2+2?"), "the prompt went in on stdin");
    assert_eq!(calls[0]["env"]["LOOM_ROLE"], "coordinator");

    let end = pi.oneshot(&one("<event type=\"user_message\">\nplease fail\n</event>"), &mut |_| {}, &mut |_| {}).unwrap();
    assert!(matches!(end.reason, EndReason::Error(ref e) if e == "529 overloaded"), "{:?}", end.reason);
}
