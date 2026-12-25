//! The pi adapter driven end to end against fakeagent's pi mode (`--mode rpc` / `--mode json`).

use loom_engine::pi::Pi;
use loom_engine::{AgentEvent, Delivery, Effort, EndReason, Oneshot, Provider, SessionSpec, SessionStart};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::Duration;

#[cfg(test)]
fn temp(tag: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let p = std::env::temp_dir().join(format!("loom-pi-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).expect("create temp test dir");
    p
}

struct Fx {
    dir: PathBuf,
    env: Vec<(String, String)>,
}

#[cfg(test)]
fn fx(tag: &str, rules: serde_json::Value) -> Fx {
    let dir = temp(tag);
    let scenario = dir.join("scenario.json");
    std::fs::write(&scenario, serde_json::json!({ "rules": rules }).to_string()).expect("write fakeagent scenario");
    std::fs::create_dir_all(dir.join("work")).expect("create work subdir");
    let env = vec![("FAKEAGENT_SCENARIO".to_owned(), scenario.to_string_lossy().into_owned()), ("FAKEAGENT_LOG".to_owned(), dir.join("log").to_string_lossy().into_owned())];
    Fx { dir, env }
}

fn spec(f: &Fx, id: &str) -> SessionSpec {
    SessionSpec { start: SessionStart::New(id.into()), cwd: f.dir.join("work"), model: "haiku".into(), effort: Some(Effort::Low), brief_file: Some(f.dir.join("thread/brief.md")), env: f.env.clone(), name: "test".into(), ..SessionSpec::default() }
}

#[cfg(test)]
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
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::SessionStarted { native_id, model } if native_id == "sess-1" && model == "anthropic/claude-haiku-5-5")), "{evs:?}");
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::TextDelta { .. })));
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::ToolStarted { name, .. } if name == "bash")));
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::ToolFinished { excerpt, .. } if excerpt == "a.txt")));
    let usage = evs.iter().find_map(|e| if let AgentEvent::TurnEnded { usage: Some(u), .. } = e { Some(u.clone()) } else { None }).unwrap();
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
    let usage = evs.iter().find_map(|e| if let AgentEvent::TurnEnded { usage: Some(u), .. } = e { Some(u.clone()) } else { None }).unwrap();
    assert!((usage.cost_total_usd.unwrap() - 0.004).abs() < 1e-9, "seeded from session stats: {:?}", usage.cost_total_usd);
    let calls = loom_fakeagent::invocations(&f.dir.join("log"));
    assert_eq!(calls.len(), 2);
    assert_eq!((calls[0]["resume"].as_bool(), calls[1]["resume"].as_bool()), (Some(false), Some(true)));
    let argv: Vec<&str> = calls[1]["argv"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
    assert!(argv.windows(2).any(|w| w[0] == "--session-id" && w[1] == "sess-1") && argv.windows(2).any(|w| w[0] == "--model" && w[1] == "anthropic/claude-haiku-5-5"));
    assert_eq!(calls[1]["env"]["LOOM_ROLE"], "thread");
    assert_eq!(calls[1]["env"]["AI_AGENT"], "loom", "a thread's pi knows an agent runs it");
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
    assert!(s.answer_permission("x", loom_engine::Decision::Allow).is_err(), "pi has no permission prompts");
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
    let one = |prompt: &str| Oneshot { cwd: f.dir.join("work"), prompt: prompt.into(), system_prompt_file: Some(system.clone()), model: "haiku".into(), effort: Some(Effort::Low), env: f.env.clone(), timeout_secs: 10, ..Oneshot::default() };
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
    assert_eq!(calls[0]["env"]["AI_AGENT"], "loom");

    let end = pi.oneshot(&one("<event type=\"user_message\">\nplease fail\n</event>"), &mut |_| {}, &mut |_| {}).unwrap();
    assert!(matches!(end.reason, EndReason::Error(ref e) if e == "529 overloaded"), "{:?}", end.reason);
}

#[cfg(test)]
fn wait_question_request(rx: &mpsc::Receiver<AgentEvent>) -> (String, serde_json::Value) {
    loop {
        if let AgentEvent::PermissionRequested { req, tool, input, .. } = rx.recv_timeout(Duration::from_secs(10)).expect("question permission request") {
            assert_eq!(tool, "AskUserQuestion");
            return (req, input);
        }
    }
}

fn question_round_trip_fixture(q: &str) -> Fx {
    use serde_json::json;
    fx("question-ext", json!([
        {"when": {"role": "thread", "contains": "ask one"}, "script": [
            {"tool": "AskUserQuestion", "input": {"questions": [{"question": q, "header": "Colour", "options": [{"label": "Red"}, {"label": "Blue"}], "multiSelect": false}]}, "ask_permission": true},
            {"text": "Carried on after answer."}
        ]},
        {"when": {"role": "thread", "contains": "skip one"}, "script": [
            {"tool": "AskUserQuestion", "input": {"questions": [{"question": "Skip me?", "options": [{"label": "Yes"}]}]}, "ask_permission": true},
            {"text": "Carried on after skip."}
        ]},
        {"when": {"role": "thread", "contains": "external dialog"}, "script": [
            {"extension_ui_dialog": {"method": "confirm", "title": "Third-party prompt"}},
            {"text": "Did not hang."}
        ]},
        {"when": {"role": "thread", "contains": "bad question json"}, "script": [
            {"extension_ui_dialog": {"method": "input", "title": "__loom_ask_user_question__:{not valid json"}},
            {"text": "Got error instead of skip."}
        ]}
    ]))
}

#[test]
fn question_extension_round_trip_answers_skips_and_auto_cancels_other_dialogs() {
    use loom_engine::Decision;
    use serde_json::json;
    let q = "Which colour do you prefer, red or blue?";
    let f = question_round_trip_fixture(q);
    let pi = Pi::at(loom_fakeagent::bin_path());
    let sp = spec(&f, "sess-q");
    let ext_path = loom_engine::pi::worker_ext_path(&sp);
    let (tx, rx) = mpsc::channel();
    let mut s = pi.open(&sp, Box::new(move |ev| drop(tx.send(ev)))).unwrap();
    assert!(ext_path.is_file(), "bundled worker extension written to disk");
    assert_eq!(std::fs::read_to_string(&ext_path).unwrap(), loom_engine::pi::LOOM_WORKER_EXT);

    // 1. Answer a question.
    s.send("ask one", Delivery::Now).unwrap();
    let (req, input) = wait_question_request(&rx);
    assert_eq!(input["questions"][0]["question"], q);
    assert!(s.answer_permission(&req, Decision::Allow).is_err(), "AskUserQuestion rejects allow decisions");
    s.answer_permission(&req, Decision::Answer { answers: json!({ q: "Blue" }) }).unwrap();
    let gone = s.answer_permission(&req, Decision::Answer { answers: json!({ q: "Red" }) }).unwrap_err().to_string();
    assert!(gone.contains("no longer open"), "{gone}");
    let evs = turn(&rx);
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::ToolFinished { is_error: false, excerpt, .. } if excerpt.contains("\"Blue\""))), "{evs:?}");
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Completed, final_text, .. }) if final_text == "Carried on after answer."));

    // 2. Skip a question.
    s.send("skip one", Delivery::Now).unwrap();
    let (req2, _) = wait_question_request(&rx);
    s.answer_permission(&req2, Decision::Deny { message: Some("The user skipped this question. Use your best judgment and continue.".into()) }).unwrap();
    let evs2 = turn(&rx);
    assert!(evs2.iter().any(|e| matches!(e, AgentEvent::ToolFinished { is_error: false, excerpt, .. } if excerpt.contains("best judgment"))), "{evs2:?}");

    // 3. Unexpected blocking dialog from another extension is auto-cancelled without hanging.
    s.send("external dialog", Delivery::Now).unwrap();
    let evs3 = turn(&rx);
    assert!(matches!(evs3.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Completed, final_text, .. }) if final_text == "Did not hang."));

    // 4. Malformed JSON on Loom's own sentinel replies with an explicit error (NOT cancelled/skip).
    s.send("bad question json", Delivery::Now).unwrap();
    let evs4 = turn(&rx);
    assert!(matches!(evs4.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Completed, final_text, .. }) if final_text == "Got error instead of skip."));
    s.close();

    let calls = loom_fakeagent::invocations(&f.dir.join("log"));
    let argv: Vec<&str> = calls[0]["argv"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
    assert!(argv.windows(2).any(|w| w[0] == "--extension" && w[1] == ext_path.to_string_lossy()), "{argv:?}");
    let ui_dialogs = calls[0]["ui_dialogs"].as_array().unwrap();
    assert_eq!(ui_dialogs.len(), 2);
    assert_eq!(ui_dialogs[0]["response"]["cancelled"], true);
    let bad_val = ui_dialogs[1]["response"]["value"].as_str().unwrap();
    assert!(bad_val.contains("Loom could not show the question"), "{bad_val}");
    assert!(ui_dialogs[1]["response"]["cancelled"].is_null(), "bad JSON must not pretend user cancelled: {:?}", ui_dialogs[1]);
}

#[test]
fn pi_tool_gate_allows_denies_and_fails_closed() {
    use loom_engine::Decision;
    use serde_json::json;
    let f = fx("tool-gate", json!([
        {"when": {"role": "thread", "contains": "allow bash"}, "script": [
            {"tool": "Bash", "input": {"command": "echo hi"}, "ask_permission": true, "result": "hi"},
            {"text": "Ran it."}
        ]},
        {"when": {"role": "thread", "contains": "deny bash"}, "script": [
            {"tool": "Bash", "input": {"command": "rm -rf /etc/x"}, "ask_permission": true, "result": "should not run"},
            {"text": "Skipped it."}
        ]},
        {"when": {"role": "thread", "contains": "bad gate json"}, "script": [
            {"extension_ui_dialog": {"method": "input", "title": "__loom_tool_gate__:{broken"}},
            {"text": "Blocked safely."}
        ]}
    ]));
    let pi = Pi::at(loom_fakeagent::bin_path());
    let sp = spec(&f, "sess-gate");
    let (tx, rx) = mpsc::channel();
    let mut s = pi.open(&sp, Box::new(move |ev| drop(tx.send(ev)))).unwrap();

    // 1. AllowOnce: ToolStarted does not arrive until approved, then ToolStarted + ToolFinished arrive.
    s.send("allow bash", Delivery::Now).unwrap();
    let mut before_allow = Vec::new();
    let req = loop {
        let ev = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        if let AgentEvent::PermissionRequested { req, tool, input, .. } = &ev {
            assert_eq!(tool, "bash");
            assert_eq!(input["command"], "echo hi");
            break req.clone();
        }
        before_allow.push(ev);
    };
    assert!(!before_allow.iter().any(|e| matches!(e, AgentEvent::ToolStarted { .. })), "pending tool must not show as running: {before_allow:?}");
    assert!(s.answer_permission(&req, Decision::Answer { answers: json!({}) }).is_err(), "tool gate rejects Answer decision");
    s.answer_permission(&req, Decision::Allow).unwrap();
    let after_allow = turn(&rx);
    assert!(after_allow.iter().any(|e| matches!(e, AgentEvent::ToolStarted { name, .. } if name == "bash")), "{after_allow:?}");
    assert!(after_allow.iter().any(|e| matches!(e, AgentEvent::ToolFinished { is_error: false, excerpt, .. } if excerpt == "hi")), "{after_allow:?}");

    // 2. Deny: neither ToolStarted nor ToolFinished is emitted.
    s.send("deny bash", Delivery::Now).unwrap();
    let req2 = loop {
        if let AgentEvent::PermissionRequested { req, tool, .. } = rx.recv_timeout(Duration::from_secs(10)).unwrap() {
            assert_eq!(tool, "bash");
            break req;
        }
    };
    s.answer_permission(&req2, Decision::Deny { message: Some("No way.".into()) }).unwrap();
    let after_deny = turn(&rx);
    assert!(!after_deny.iter().any(|e| matches!(e, AgentEvent::ToolStarted { .. } | AgentEvent::ToolFinished { .. })), "denied tool must not show as running/finished: {after_deny:?}");
    assert!(matches!(after_deny.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Completed, final_text, .. }) if final_text == "Skipped it."));

    // 3. Malformed gate JSON fails closed with allow: false.
    s.send("bad gate json", Delivery::Now).unwrap();
    let evs3 = turn(&rx);
    assert!(matches!(evs3.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Completed, .. })));
    s.close();

    let calls = loom_fakeagent::invocations(&f.dir.join("log"));
    let ui_dialogs = calls[0]["ui_dialogs"].as_array().unwrap();
    assert_eq!(ui_dialogs.len(), 1);
    let parsed: serde_json::Value = serde_json::from_str(ui_dialogs[0]["response"]["value"].as_str().unwrap()).unwrap();
    assert_eq!(parsed["allow"], false, "{parsed:?}");
}

#[test]
fn pi_structured_oneshot_streams_deltas_and_falls_back_on_plain_text() {
    use loom_engine::Oneshot;
    use serde_json::json;

    let f = fx("structured-oneshot", json!([
        {"when": {"role": "coordinator", "contains": "structured please"}, "envelope": {"say": "Hello from loom_respond", "actions": []}},
        {"when": {"role": "coordinator", "contains": "retry please"}, "retry_envelope": {"say": "bad draft"}, "envelope": {"say": "Recovered answer", "actions": []}},
        {"when": {"role": "coordinator", "contains": "plain fallback"}, "text": "```json\n{\"say\": \"Plain fenced\", \"actions\": []}\n```"}
    ]));
    let pi = Pi::at(loom_fakeagent::bin_path());
    let sys = f.dir.join("coordinator/system.md");
    std::fs::create_dir_all(sys.parent().unwrap()).unwrap();
    std::fs::write(&sys, "You are a coordinator.").unwrap();
    let make_spec = |prompt: &str| Oneshot {
        cwd: f.dir.join("work"),
        prompt: prompt.into(),
        system_prompt_file: Some(sys.clone()),
        json_schema: Some(r#"{"type":"object","properties":{"say":{"type":"string"},"actions":{"type":"array"}},"required":["say","actions"]}"#.into()),
        model: "haiku".into(),
        effort: Some(Effort::Low),
        tools: vec!["Read".into(), "Glob".into(), "Grep".into()],
        max_tool_turns: None,
        env: f.env.clone(),
        max_budget_usd: None,
        timeout_secs: 15,
    };

    // 1. Structured call streams StructuredReset + StructuredDelta chunks and sets TurnEnd.structured.
    let mut evs = Vec::new();
    let end = pi.oneshot(&make_spec("structured please"), &mut |e| evs.push(e), &mut |_| {}).unwrap();
    assert_eq!(end.reason, EndReason::Completed);
    assert_eq!(end.structured.as_ref().and_then(|v| v["say"].as_str()), Some("Hello from loom_respond"));
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::StructuredReset)));
    let deltas: Vec<&str> = evs.iter().filter_map(|e| if let AgentEvent::StructuredDelta { partial_json } = e { Some(partial_json.as_str()) } else { None }).collect();
    assert!(deltas.len() >= 2, "expected chunked streaming deltas: {deltas:?}");
    assert!(deltas.concat().contains("Hello from loom_respond"));
    assert!(!evs.iter().any(|e| matches!(e, AgentEvent::ToolStarted { .. } | AgentEvent::ToolFinished { .. })), "loom_respond stays hidden: {evs:?}");

    // 2. Retried loom_respond emits two StructuredReset events and keeps the final structured value.
    let mut evs2 = Vec::new();
    let end2 = pi.oneshot(&make_spec("retry please"), &mut |e| evs2.push(e), &mut |_| {}).unwrap();
    assert_eq!(evs2.iter().filter(|e| matches!(e, AgentEvent::StructuredReset)).count(), 2);
    assert_eq!(end2.structured.as_ref().and_then(|v| v["say"].as_str()), Some("Recovered answer"));

    // 3. Plain-text answer leaves structured: None so envelope::extract_from_text still works.
    let end3 = pi.oneshot(&make_spec("plain fallback"), &mut |_| {}, &mut |_| {}).unwrap();
    assert!(end3.structured.is_none());
    assert!(end3.final_text.contains("Plain fenced"));

    // Extension written, tools mapped to read,find,grep,ls,loom_respond, temp schema files cleaned up.
    let ext_dir = sys.parent().unwrap().join("pi-extensions");
    assert!(ext_dir.join("loom-coordinator.mjs").is_file());
    let leftover_schemas: Vec<_> = std::fs::read_dir(&ext_dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("schema-")).collect();
    assert!(leftover_schemas.is_empty(), "temp schema files should be removed: {leftover_schemas:?}");
    let calls = loom_fakeagent::invocations(&f.dir.join("log"));
    assert_eq!(calls[0]["tools"], "read,find,grep,ls,loom_respond");
    assert_eq!(calls[0]["structured"], true);
}

#[test]
fn pi_live_set_model_thinking_levels_and_probe_model_thinking() {
    use serde_json::json;

    let f = fx("live-set-model", json!([
        {"when": {"role": "thread", "contains": "ping"}, "script": [{"text": "pong"}]}
    ]));
    let pi = Pi::at(loom_fakeagent::bin_path());
    let probe = pi.probe();
    assert!(probe.usable(), "{probe:?}");
    assert_eq!(probe.model_thinking.get("google/gemini-4-argon").map(Vec::as_slice), Some(&["low".to_string(), "medium".to_string(), "high".to_string(), "xhigh".to_string()][..]), "{:?}", probe.model_thinking);
    assert_eq!(probe.model_thinking.get("google/gemini-no-think").map(Vec::as_slice), Some(&["off".to_string()][..]), "{:?}", probe.model_thinking);

    let sp = spec(&f, "sess-model");
    let (tx, rx) = mpsc::channel();
    let mut s = pi.open(&sp, Box::new(move |ev| drop(tx.send(ev)))).unwrap();
    // Switch live to neon and request `minimal` (which neon lacks -> clamped to `low`).
    s.set_model("google/gemini-4-argon").unwrap();
    s.set_thinking_level(Effort::Minimal).unwrap();
    // Switch to a non-reasoning model -> available_levels becomes ["off"].
    s.set_model("google/gemini-no-think").unwrap();
    s.send("ping", Delivery::Now).unwrap();
    let evs = turn(&rx);
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::ModelChanged { model, available_levels, .. } if model == "google/gemini-4-argon" && available_levels == &vec!["low".to_string(), "medium".to_string(), "high".to_string(), "xhigh".to_string()])), "{evs:?}");
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::ModelChanged { model, available_levels, .. } if model == "google/gemini-no-think" && available_levels == &vec!["off".to_string()])), "{evs:?}");
    s.close();
}

#[cfg(test)]
/// Collect events until one matches `stop` (included).
fn until(rx: &mpsc::Receiver<AgentEvent>, stop: impl Fn(&AgentEvent) -> bool) -> Vec<AgentEvent> {
    let mut out = Vec::new();
    loop {
        let ev = rx.recv_timeout(Duration::from_secs(10)).expect("an event within 10 s");
        let done = stop(&ev);
        out.push(ev);
        if done {
            return out;
        }
    }
}

fn ended(evs: &[AgentEvent]) -> usize {
    evs.iter().filter(|e| matches!(e, AgentEvent::TurnEnded { .. })).count()
}

/// No turn starts or ends after the one just collected (real pi folds a steer into one run).
fn no_second_turn(rx: &mpsc::Receiver<AgentEvent>) {
    let late: Vec<AgentEvent> = std::iter::from_fn(|| rx.recv_timeout(Duration::from_millis(600)).ok()).collect();
    assert!(!late.iter().any(|e| matches!(e, AgentEvent::TurnStarted | AgentEvent::TurnEnded { .. })), "a second turn: {late:?}");
}

#[test]
fn a_steer_sent_while_a_tool_runs_is_taken_at_the_tool_boundary_in_the_same_turn() {
    let f = fx("steer-tool", serde_json::json!([
        {"when": {"role": "thread", "contains": "long job"}, "script": [{"tool": "Bash", "input": {"command": "sleep 1"}, "run_ms": 1500, "result": "ok"}, {"report": {"status": "done", "summary": "Long job done"}}]}
    ]));
    let pi = Pi::at(loom_fakeagent::bin_path());
    let (tx, rx) = mpsc::channel();
    let mut s = pi.open(&spec(&f, "sess-steer"), Box::new(move |ev| drop(tx.send(ev)))).unwrap();
    s.send("long job", Delivery::Now).unwrap();
    // `run_ms`: the tool shows as running before it finishes.
    let mut evs = until(&rx, |e| matches!(e, AgentEvent::ToolStarted { name, .. } if name == "bash"));
    let started = std::time::Instant::now();
    s.send("also update the changelog", Delivery::Steer).unwrap();
    evs.extend(turn(&rx));
    assert_eq!(ended(&evs), 1, "{evs:?}");
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Completed, final_text, .. }) if final_text.contains("Long job done")), "{evs:?}");
    let finished = evs.iter().position(|e| matches!(e, AgentEvent::ToolFinished { .. })).unwrap();
    let taken = evs.iter().position(|e| matches!(e, AgentEvent::MessageTaken { mid_turn: true })).expect("the steer is reported as taken");
    assert!(finished < taken, "taken at the tool boundary: {evs:?}");
    assert!(evs[taken..].iter().any(|e| matches!(e, AgentEvent::Message { blocks } if blocks.iter().any(|b| matches!(b, loom_engine::Block::Text { text } if text == "Noted: also update the changelog")))), "{evs:?}");
    assert!(started.elapsed() >= Duration::from_millis(800), "the tool kept running for its run_ms");
    no_second_turn(&rx);
    let calls = loom_fakeagent::invocations(&f.dir.join("log"));
    assert_eq!(calls[0]["turns"].as_array().unwrap().len(), 1);
    assert_eq!(calls[0]["steered"][0]["text"], "also update the changelog");
    s.close();
}

#[test]
fn a_steer_and_a_follow_up_with_no_tool_step_left_run_as_inner_turns_of_the_same_run() {
    let f = fx("steer-end", serde_json::json!([
        {"when": {"role": "thread", "contains": "long job"}, "script": [{"sleep_ms": 800}, {"text": "first done"}]},
        {"when": {"role": "thread", "contains": "one more thing"}, "script": [{"text": "did one more thing"}]},
        {"when": {"role": "thread", "contains": "and then this"}, "script": [{"text": "did this too"}]}
    ]));
    let pi = Pi::at(loom_fakeagent::bin_path());
    let (tx, rx) = mpsc::channel();
    let mut s = pi.open(&spec(&f, "sess-steer-end"), Box::new(move |ev| drop(tx.send(ev)))).unwrap();
    s.send("long job", Delivery::Now).unwrap();
    let mut evs = until(&rx, |e| matches!(e, AgentEvent::TurnStarted));
    // Follow-up first: pi still takes the steer before it.
    s.send("and then this", Delivery::FollowUp).unwrap();
    s.send("one more thing", Delivery::Steer).unwrap();
    evs.extend(turn(&rx));
    assert_eq!(ended(&evs), 1, "{evs:?}");
    assert_eq!(evs.iter().filter(|e| matches!(e, AgentEvent::MessageTaken { mid_turn: true })).count(), 2, "{evs:?}");
    let texts: Vec<String> = evs.iter().filter_map(|e| if let AgentEvent::Message { blocks } = e { Some(blocks) } else { None }).flatten().filter_map(|b| if let loom_engine::Block::Text { text } = b { Some(text.clone()) } else { None }).collect();
    assert_eq!(texts, ["first done", "did one more thing", "did this too"]);
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Completed, final_text, .. }) if final_text == "did this too"), "{evs:?}");
    no_second_turn(&rx);
    let calls = loom_fakeagent::invocations(&f.dir.join("log"));
    assert_eq!(calls[0]["turns"].as_array().unwrap().len(), 1);
    assert_eq!(calls[0]["steered"][0]["at"], "end");
    assert_eq!(calls[0]["followed_up"][0]["text"], "and then this");
    s.close();
}

#[test]
fn a_usage_limit_carries_the_reset_time_the_scenario_asks_for() {
    let f = fx("limit", serde_json::json!([
        {"when": {"role": "thread", "contains": "in an hour"}, "script": [{"text": "working"}, {"rate_limit": {"status": "rejected", "resets_in_secs": 3600}}, {"text": "never reached"}]},
        {"when": {"role": "thread", "contains": "no reset"}, "script": [{"rate_limit": {"status": "rejected", "no_reset": true}}]},
        {"when": {"role": "thread", "contains": "no key"}, "script": [{"rate_limit": {}}]},
        {"when": {"role": "thread", "contains": "warning"}, "script": [{"rate_limit": {"status": "allowed_warning", "resets_in_secs": 60}}, {"text": "carried on"}]}
    ]));
    let pi = Pi::at(loom_fakeagent::bin_path());
    let (tx, rx) = mpsc::channel();
    let mut s = pi.open(&spec(&f, "sess-limit"), Box::new(move |ev| drop(tx.send(ev)))).unwrap();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    s.send("limit in an hour", Delivery::Now).unwrap();
    let evs = turn(&rx);
    let Some(AgentEvent::TurnEnded { reason: EndReason::UsageLimit { resets_at: Some(at) }, final_text, .. }) = evs.last() else { panic!("{evs:?}") };
    assert!((now + 3590..now + 3610).contains(at), "{at} vs {now}");
    assert_eq!(final_text, "working", "the limit ends the run");
    for (text, want) in [("limit with no reset", None), ("limit with no key", None)] {
        s.send(text, Delivery::Now).unwrap();
        let evs = turn(&rx);
        assert!(matches!(evs.last(), Some(AgentEvent::TurnEnded { reason: EndReason::UsageLimit { resets_at }, .. }) if *resets_at == want), "{text}: {evs:?}");
    }
    s.send("only a warning", Delivery::Now).unwrap();
    let evs = turn(&rx);
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Completed, final_text, .. }) if final_text == "carried on"), "{evs:?}");
    s.close();
}

#[test]
fn text_streams_in_parts_over_time() {
    let f = fx("stream", serde_json::json!([{"when": {"role": "thread"}, "script": [{"text": "one two three four five six", "delay_ms": 300}]}]));
    let pi = Pi::at(loom_fakeagent::bin_path());
    let (tx, rx) = mpsc::channel();
    let mut s = pi.open(&spec(&f, "sess-stream"), Box::new(move |ev| drop(tx.send(ev)))).unwrap();
    s.send("go", Delivery::Now).unwrap();
    let mut deltas = Vec::new();
    loop {
        let ev = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        if let AgentEvent::TextDelta { text, .. } = ev {
            deltas.push((std::time::Instant::now(), text));
        } else if matches!(ev, AgentEvent::TurnEnded { .. }) {
            break;
        }
    }
    assert_eq!(deltas.len(), 3, "{deltas:?}");
    assert_eq!(deltas.iter().map(|(_, t)| t.as_str()).collect::<String>(), "one two three four five six");
    assert!(deltas[2].0 - deltas[0].0 >= Duration::from_millis(500), "the parts arrive a while apart");
    s.close();
}

#[test]
fn an_abort_sent_right_after_the_prompt_stops_the_run() {
    // The abort can reach the fake before its run has begun: it must still abort that run.
    let f = fx("abort-early", serde_json::json!([{"when": {"role": "thread"}, "script": [{"text": "tick ", "repeat": 2000, "delay_ms": 10}]}]));
    let pi = Pi::at(loom_fakeagent::bin_path());
    let (tx, rx) = mpsc::channel();
    let mut s = pi.open(&spec(&f, "sess-abort-early"), Box::new(move |ev| drop(tx.send(ev)))).unwrap();
    s.send("go", Delivery::Now).unwrap();
    s.interrupt().unwrap();
    let t0 = std::time::Instant::now();
    let evs = until(&rx, |e| matches!(e, AgentEvent::TurnEnded { .. }));
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Interrupted, .. })), "{:?}", evs.last());
    assert!(t0.elapsed() < Duration::from_secs(3), "{:?}", t0.elapsed());
    s.close();
}

/// `node` on `PATH`: the `via_extension` steps run the real `loom-worker.mjs` under it.
fn have_node() -> bool {
    let ok = std::process::Command::new("node").arg("--version").output().is_ok_and(|o| o.status.success());
    if !ok {
        eprintln!("skipped: node is not on PATH, so the worker extension cannot run");
    }
    ok
}

#[cfg(test)]
/// An executable shell script at `path`.
fn script(path: &std::path::Path, body: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).expect("write test script");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod test script");
    path.to_string_lossy().into_owned()
}

/// One `bash` call routed through the real worker extension's `tool_call` hook.
fn ext_rules() -> serde_json::Value {
    serde_json::json!([
        {"when": {"role": "thread"}, "script": [
            {"tool": "Bash", "input": {"command": "echo hi"}, "via_extension": true, "result": "hi"},
            {"text": "Turn done."}
        ]}
    ])
}

#[cfg(test)]
/// Open a session on `f` with `extra` env, send one prompt, and return the events up to the first
/// gate prompt (answered with `gate`) or the end of the turn.
fn run_ext_turn(f: &Fx, id: &str, extra: &[(&str, &str)], gate: Option<loom_engine::Decision>) -> (Vec<AgentEvent>, bool) {
    let pi = Pi::at(loom_fakeagent::bin_path());
    let mut sp = spec(f, id);
    sp.env.extend(extra.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
    let (tx, rx) = mpsc::channel();
    let mut s = pi.open(&sp, Box::new(move |ev| drop(tx.send(ev)))).expect("open fake pi session");
    s.send("run the tool", Delivery::Now).expect("send prompt to fake pi");
    let mut evs = until(&rx, |e| matches!(e, AgentEvent::PermissionRequested { .. } | AgentEvent::TurnEnded { .. }));
    let gated = matches!(evs.last(), Some(AgentEvent::PermissionRequested { .. }));
    if let Some(AgentEvent::PermissionRequested { req, tool, .. }) = evs.last().cloned() {
        assert_eq!(tool, "bash");
        s.answer_permission(&req, gate.expect("the test expected no gate prompt")).expect("answer permission request");
        evs.extend(turn(&rx));
    }
    s.close();
    (evs, gated)
}

fn blocked(f: &Fx) -> Vec<serde_json::Value> {
    let calls = loom_fakeagent::invocations(&f.dir.join("log"));
    calls[0]["tool_blocked"].as_array().cloned().unwrap_or_default()
}

#[test]
fn without_a_pre_tool_script_the_worker_extension_goes_straight_to_the_gate() {
    if !have_node() {
        return;
    }
    let f = fx("pre-tool-none", ext_rules());
    let (evs, gated) = run_ext_turn(&f, "sess-pre-none", &[], Some(loom_engine::Decision::Allow));
    assert!(gated, "Loom's gate asked: {evs:?}");
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::ToolFinished { is_error: false, excerpt, .. } if excerpt == "hi")), "{evs:?}");
    assert!(blocked(&f).is_empty());
}

#[test]
fn a_pre_tool_script_that_exits_zero_lets_the_call_go_on_to_the_gate() {
    if !have_node() {
        return;
    }
    let f = fx("pre-tool-allow", ext_rules());
    let seen = f.dir.join("seen.json");
    let wd = f.dir.join("pwd.txt");
    let path = script(&f.dir.join("allow.sh"), &format!("cat > '{}'\npwd > '{}'\nexit 0", seen.display(), wd.display()));
    let (evs, gated) = run_ext_turn(&f, "sess-pre-allow", &[("LOOM_PRE_TOOL", &path)], Some(loom_engine::Decision::Allow));
    assert!(gated, "the script cannot skip Loom's gate: {evs:?}");
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::ToolStarted { name, .. } if name == "bash")), "{evs:?}");
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::ToolFinished { is_error: false, excerpt, .. } if excerpt == "hi")), "{evs:?}");
    assert!(blocked(&f).is_empty());
    // The script got {tool, args, cwd} on stdin and ran in the thread's cwd.
    let got: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&seen).unwrap()).unwrap();
    let work = f.dir.join("work").canonicalize().unwrap();
    assert_eq!((got["tool"].as_str(), got["args"]["command"].as_str()), (Some("bash"), Some("echo hi")), "{got}");
    assert_eq!(std::path::PathBuf::from(got["cwd"].as_str().unwrap()).canonicalize().unwrap(), work);
    assert_eq!(std::path::PathBuf::from(std::fs::read_to_string(&wd).unwrap().trim()).canonicalize().unwrap(), work);
}

#[test]
fn a_pre_tool_script_that_exits_non_zero_blocks_the_call_with_its_stdout() {
    if !have_node() {
        return;
    }
    let f = fx("pre-tool-deny", ext_rules());
    let path = script(&f.dir.join("deny.sh"), "cat > /dev/null\necho '  No shell commands on Fridays.  '\nexit 3");
    let (evs, gated) = run_ext_turn(&f, "sess-pre-deny", &[("LOOM_PRE_TOOL", &path)], None);
    assert!(!gated, "a blocked call never reaches the gate: {evs:?}");
    // The denied status kept the parser in step: the call never shows as running or finished.
    assert!(!evs.iter().any(|e| matches!(e, AgentEvent::ToolStarted { .. } | AgentEvent::ToolFinished { .. })), "{evs:?}");
    assert!(matches!(evs.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Completed, final_text, .. }) if final_text == "Turn done."), "{evs:?}");
    let b = blocked(&f);
    assert_eq!(b.len(), 1, "{b:?}");
    assert_eq!(b[0]["reason"], "No shell commands on Fridays.");

    // No stdout: a plain sentence that names the script.
    let f = fx("pre-tool-deny-quiet", ext_rules());
    let path = script(&f.dir.join("quiet.sh"), "exit 1");
    let (_, gated) = run_ext_turn(&f, "sess-pre-quiet", &[("LOOM_PRE_TOOL", &path)], None);
    assert!(!gated);
    assert_eq!(blocked(&f)[0]["reason"], format!("The project's policy script ({path}) blocked this tool call."));
}

#[test]
fn a_pre_tool_script_that_times_out_or_cannot_run_fails_closed() {
    if !have_node() {
        return;
    }
    // Timeout: the script and what it started are stopped, and the call is blocked.
    let f = fx("pre-tool-timeout", ext_rules());
    let path = script(&f.dir.join("slow.sh"), "sleep 30\nexit 0");
    let t0 = std::time::Instant::now();
    let (evs, gated) = run_ext_turn(&f, "sess-pre-slow", &[("LOOM_PRE_TOOL", &path), ("LOOM_PRE_TOOL_TIMEOUT_MS", "400")], None);
    assert!(!gated, "{evs:?}");
    assert!(t0.elapsed() < Duration::from_secs(8), "{:?}", t0.elapsed());
    assert!(!evs.iter().any(|e| matches!(e, AgentEvent::ToolStarted { .. } | AgentEvent::ToolFinished { .. })), "{evs:?}");
    let reason = blocked(&f)[0]["reason"].as_str().unwrap().to_owned();
    assert!(reason.contains(&path) && reason.contains("did not finish"), "{reason}");

    // A script that is not there, and a path that is not absolute (never looked up in the repo).
    for (tag, given, want) in [("missing", f.dir.join("nope.sh").to_string_lossy().into_owned(), "could not run"), ("relative", "policy.sh".to_owned(), "not absolute")] {
        let f = fx(&format!("pre-tool-{tag}"), ext_rules());
        script(&f.dir.join("work").join("policy.sh"), "exit 0");
        let (evs, gated) = run_ext_turn(&f, &format!("sess-pre-{tag}"), &[("LOOM_PRE_TOOL", &given)], None);
        assert!(!gated, "{tag}: {evs:?}");
        let reason = blocked(&f)[0]["reason"].as_str().unwrap().to_owned();
        assert!(reason.contains(want) && reason.contains(&given), "{tag}: {reason}");
    }
}

#[test]
fn a_pre_tool_script_that_is_not_executable_or_dies_by_signal_fails_closed() {
    use std::os::unix::fs::PermissionsExt;
    if !have_node() {
        return;
    }
    // Spawn error: the file exists but is not executable (EACCES), so it cannot run.
    let f = fx("pre-tool-noexec", ext_rules());
    let path = script(&f.dir.join("noexec.sh"), "exit 0");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let (evs, gated) = run_ext_turn(&f, "sess-pre-noexec", &[("LOOM_PRE_TOOL", &path)], None);
    assert!(!gated, "{evs:?}");
    assert!(!evs.iter().any(|e| matches!(e, AgentEvent::ToolStarted { .. } | AgentEvent::ToolFinished { .. })), "{evs:?}");
    let reason = blocked(&f)[0]["reason"].as_str().unwrap().to_owned();
    assert!(reason.contains("could not run") && reason.contains(&path), "{reason}");

    // A script killed by a signal has no exit code 0: the call is blocked, never allowed.
    let f = fx("pre-tool-signal", ext_rules());
    let path = script(&f.dir.join("crash.sh"), "cat > /dev/null\nkill -9 $$");
    let (evs, gated) = run_ext_turn(&f, "sess-pre-signal", &[("LOOM_PRE_TOOL", &path)], None);
    assert!(!gated, "{evs:?}");
    assert!(!evs.iter().any(|e| matches!(e, AgentEvent::ToolStarted { .. })), "{evs:?}");
    assert_eq!(blocked(&f)[0]["reason"], format!("The project's policy script ({path}) blocked this tool call."));

    // Known good, same fixture shape: a script that exits zero lets the call reach the gate.
    let f = fx("pre-tool-good", ext_rules());
    let path = script(&f.dir.join("fine.sh"), "cat > /dev/null\nexit 0");
    let (_, gated) = run_ext_turn(&f, "sess-pre-good", &[("LOOM_PRE_TOOL", &path)], Some(loom_engine::Decision::Allow));
    assert!(gated && blocked(&f).is_empty());
}

#[test]
fn allowing_one_exact_tool_call_does_not_allow_the_same_tool_with_a_changed_argument() {
    use loom_engine::Decision;
    if !have_node() {
        return;
    }
    // Two `bash` calls through the real worker extension: command A, then command B (same tool,
    // changed argument), then A again. Each one reaches Loom's gate on its own.
    let f = fx("exact-action", serde_json::json!([
        {"when": {"role": "thread"}, "script": [
            {"tool": "Bash", "input": {"command": "echo A"}, "via_extension": true, "result": "ran A"},
            {"tool": "Bash", "input": {"command": "echo B"}, "via_extension": true, "result": "ran B"},
            {"tool": "Bash", "input": {"command": "echo A"}, "via_extension": true, "result": "ran A again"},
            {"text": "Turn done."}
        ]}
    ]));
    let pi = Pi::at(loom_fakeagent::bin_path());
    let (tx, rx) = mpsc::channel();
    let mut s = pi.open(&spec(&f, "sess-exact"), Box::new(move |ev| drop(tx.send(ev)))).unwrap();
    s.send("run the tools", Delivery::Now).unwrap();
    let mut seen: Vec<AgentEvent> = Vec::new();
    let mut gate = |want: &str| -> String {
        let evs = until(&rx, |e| matches!(e, AgentEvent::PermissionRequested { .. } | AgentEvent::TurnEnded { .. }));
        seen.extend(evs.iter().cloned());
        match evs.last() {
            Some(AgentEvent::PermissionRequested { req, input, .. }) => {
                assert_eq!(input["command"], want, "{evs:?}");
                req.clone()
            }
            other => panic!("expected a gate for {want}, got {other:?}"),
        }
    };
    let a = gate("echo A");
    s.answer_permission(&a, Decision::Allow).unwrap();
    // Allowing A did not allow B: it stops at its own gate, and a Deny keeps it from running.
    let b = gate("echo B");
    assert_ne!(a, b);
    s.answer_permission(&b, Decision::Deny { message: Some("No B.".into()) }).unwrap();
    // Nor does A's earlier Allow carry over to a repeat of A.
    let a2 = gate("echo A");
    s.answer_permission(&a2, Decision::Deny { message: Some("No A2.".into()) }).unwrap();
    let rest = turn(&rx);
    seen.extend(rest.iter().cloned());
    assert!(matches!(rest.last(), Some(AgentEvent::TurnEnded { reason: EndReason::Completed, .. })), "{rest:?}");
    s.close();
    let finished: Vec<&str> = seen.iter().filter_map(|e| if let AgentEvent::ToolFinished { excerpt, .. } = e { Some(excerpt.as_str()) } else { None }).collect();
    assert_eq!(finished, ["ran A"], "only the one allowed call ran: {seen:?}");
    let reasons: Vec<String> = blocked(&f).iter().filter_map(|b| b["reason"].as_str().map(str::to_owned)).collect();
    assert_eq!(reasons, ["No B.", "No A2."]);
}
