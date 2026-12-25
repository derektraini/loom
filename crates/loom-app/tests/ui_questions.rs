//! A worker's mid-turn question (AskUserQuestion), driven headless through the real app: the
//! queue shows it as a card that opens the thread, the card's option answers it with one press,
//! and the card settles to a record of the answer.

mod common;
use common::*;
use loom_core::model::StateKind;
use serde_json::json;

#[test]
fn a_question_card_is_answered_with_one_press() {
    let q = "Which colour do you prefer, red or blue?";
    let rules = json!([
        coord("colour", "Started **Colours**.", json!([{"type": "start_thread", "title": "Colours", "prompt": "ask about colour", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "ask about colour"}, "script": [
            {"tool": "AskUserQuestion", "input": {"questions": [{"question": q, "header": "Colour", "options": [{"label": "Red", "description": "Choose red"}, {"label": "Blue", "description": "Choose blue"}], "multiSelect": false}]}, "ask_permission": true},
            {"report": {"status": "done", "summary": "Asked"}}
        ]},
    ]);
    let f = Fake::new("q-card", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "Pick a colour with me");

    pump_until(&mut rt, 20.0, "the queue card", |rt| has(rt, "needs-ask:t-0001") && has(rt, "needs-open:t-0001"));
    let words = text_under(&rt, "needs-ask:t-0001");
    assert!(words.contains("Colours") && words.contains(q) && words.contains("Open the thread to answer."), "{words}");
    assert_eq!(rt.state.thread("t-0001").unwrap().reason(), q);
    let req = rt.state.view().and_then(|v| v.transcripts.get("t-0001")).and_then(|t| t.iter().find_map(|i| i.permission().filter(|p| p.status == loom_core::model::ReqStatus::Open))).map(|p| p.id.clone()).expect("the open request");

    click(&mut rt, "needs-open:t-0001");
    pump_until(&mut rt, 5.0, "the question card", |rt| has(rt, &format!("q:{req}:0:1")));
    assert!(screen_text(&rt).contains(q));
    assert!(has(&rt, &format!("q:{req}:skip")));
    assert!(!has(&rt, &format!("q:{req}:answer")), "one question, one answer: no Answer button");

    click(&mut rt, &format!("q:{req}:0:1"));
    pump_until(&mut rt, 5.0, "the card settles", |rt| has(rt, &format!("q:{req}:done")));
    assert!(text_under(&rt, &format!("q:{req}:done")).contains("You answered: Blue"));
    pump_until(&mut rt, 5.0, "the queue card closes", |rt| !has(rt, "needs-ask:t-0001"));
    pump_until(&mut rt, 20.0, "the thread carries on", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() != StateKind::WaitingOnYou && t.turns == 1));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn a_pi_question_card_is_answered_with_one_press() {
    let q = "Which colour do you prefer, red or blue?";
    let rules = json!([
        coord("colour", "Started **Pi Colours**.", json!([{"type": "start_thread", "title": "Pi Colours", "prompt": "ask pi colour", "repo": "demo", "kind": "code", "provider": "pi"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "ask pi colour"}, "script": [
            {"tool": "AskUserQuestion", "input": {"questions": [{"question": q, "header": "Colour", "options": [{"label": "Red", "description": "Choose red"}, {"label": "Blue", "description": "Choose blue"}], "multiSelect": false}]}, "ask_permission": true},
            {"report": {"status": "done", "summary": "Asked on pi"}}
        ]},
    ]);
    let f = Fake::new("q-card-pi", rules);
    let env = [("FAKEAGENT_SCENARIO", f.scenario.to_string_lossy().into_owned()), ("FAKEAGENT_LOG", f.log.to_string_lossy().into_owned())];
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let pi: std::sync::Arc<dyn loom_engine::Provider> = std::sync::Arc::new(loom_engine::testing::WithEnv::new(std::sync::Arc::new(loom_engine::pi::Pi::at(loom_fakeagent::bin_path())), &env));
    let mut rt = boot(f.home.clone(), vec![f.provider(), pi]);
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "Pick a colour on pi");

    pump_until(&mut rt, 20.0, "the pi queue card", |rt| has(rt, "needs-ask:t-0001") && has(rt, "needs-open:t-0001"));
    assert_eq!(rt.state.thread("t-0001").unwrap().provider, "pi");
    assert_eq!(rt.state.thread("t-0001").unwrap().reason(), q);
    let req = rt.state.view().and_then(|v| v.transcripts.get("t-0001")).and_then(|t| t.iter().find_map(|i| i.permission().filter(|p| p.status == loom_core::model::ReqStatus::Open))).map(|p| p.id.clone()).expect("the open pi request");

    click(&mut rt, "needs-open:t-0001");
    pump_until(&mut rt, 5.0, "the pi question card", |rt| has(rt, &format!("q:{req}:0:1")) && !has(rt, "thread-unattended"));
    assert!(screen_text(&rt).contains(q));
    assert!(has(&rt, &format!("q:{req}:skip")));

    click(&mut rt, &format!("q:{req}:0:1"));
    pump_until(&mut rt, 5.0, "the pi card settles", |rt| has(rt, &format!("q:{req}:done")));
    assert!(text_under(&rt, &format!("q:{req}:done")).contains("You answered: Blue"));
    pump_until(&mut rt, 5.0, "the pi queue card closes", |rt| !has(rt, "needs-ask:t-0001"));
    pump_until(&mut rt, 20.0, "the pi thread carries on", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() != StateKind::WaitingOnYou && t.turns == 1));
    loom_app::bridge::shutdown(&mut rt.state);
}

/// A pi thread's `bash` call waits on Loom's tool gate (acceptEdits: commands ask): the queue card
/// names the command, no tool row runs before the answer, and Allow once lets it run.
#[test]
fn a_pi_tool_gate_waits_on_you_and_allow_runs_it() {
    let rules = json!([
        coord("touch", "Started **Pi Touch**.", json!([{"type": "start_thread", "title": "Pi Touch", "prompt": "pi touch a file", "repo": "demo", "kind": "code", "provider": "pi"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "pi touch a file"}, "script": [
            {"tool": "Bash", "input": {"command": "touch fix.txt"}, "ask_permission": true, "result": "ok"},
            {"report": {"status": "done", "summary": "Touched on pi"}}
        ]},
    ]);
    let f = Fake::new("gate-pi", rules);
    let env = [("FAKEAGENT_SCENARIO", f.scenario.to_string_lossy().into_owned()), ("FAKEAGENT_LOG", f.log.to_string_lossy().into_owned())];
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let pi: std::sync::Arc<dyn loom_engine::Provider> = std::sync::Arc::new(loom_engine::testing::WithEnv::new(std::sync::Arc::new(loom_engine::pi::Pi::at(loom_fakeagent::bin_path())), &env));
    let mut rt = boot(f.home.clone(), vec![f.provider(), pi]);
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "Please touch a file on pi");

    pump_until(&mut rt, 20.0, "the pi permission card", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::WaitingOnYou));
    assert_eq!(rt.state.thread("t-0001").unwrap().provider, "pi");
    let items = rt.state.view().and_then(|v| v.transcripts.get("t-0001")).cloned().unwrap_or_default();
    let perm = items.iter().find_map(|i| i.permission().filter(|p| p.status == loom_core::model::ReqStatus::Open)).expect("the open pi gate").clone();
    assert_eq!(perm.detail, "touch fix.txt", "the card shows the command, not raw JSON");
    assert!(!items.iter().any(|i| i.tool_call().is_some_and(|c| c.detail.contains("touch fix.txt"))), "no running tool row before the answer: {items:?}");
    let req = perm.id;
    pump_until(&mut rt, 5.0, "the queue card", |rt| has(rt, &format!("needs-perm:{req}:allow")));
    assert!(text_under(&rt, &format!("needs-perm:{req}:detail")).contains("touch fix.txt"));
    assert!(screen_text(&rt).contains("Run command?"));

    click(&mut rt, &format!("needs-perm:{req}:allow"));
    pump_until(&mut rt, 20.0, "the pi thread carries on", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() != StateKind::WaitingOnYou && t.turns == 1));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn denying_a_thread_permission_with_a_note_sends_feedback_and_shows_it() {
    let rules = json!([
        coord("touch", "Started **Pi Touch**.", json!([{"type": "start_thread", "title": "Pi Touch", "prompt": "pi touch a file", "repo": "demo", "kind": "code", "provider": "pi"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "pi touch a file"}, "script": [
            {"tool": "Bash", "input": {"command": "touch fix.txt"}, "ask_permission": true, "result": "ok"},
            {"report": {"status": "done", "summary": "Done after denial"}}
        ]},
    ]);
    let f = Fake::new("gate-pi-deny-note", rules);
    let env = [("FAKEAGENT_SCENARIO", f.scenario.to_string_lossy().into_owned()), ("FAKEAGENT_LOG", f.log.to_string_lossy().into_owned())];
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let pi: std::sync::Arc<dyn loom_engine::Provider> = std::sync::Arc::new(loom_engine::testing::WithEnv::new(std::sync::Arc::new(loom_engine::pi::Pi::at(loom_fakeagent::bin_path())), &env));
    let mut rt = boot(f.home.clone(), vec![f.provider(), pi]);
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "Please touch a file on pi");

    pump_until(&mut rt, 20.0, "the pi permission card", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::WaitingOnYou));
    click(&mut rt, "needs-open:t-0001");
    let req = rt.state.view().and_then(|v| v.transcripts.get("t-0001")).and_then(|t| t.iter().find_map(|i| i.permission().filter(|p| p.status == loom_core::model::ReqStatus::Open))).map(|p| p.id.clone()).expect("open req");
    let note_key = format!("perm:{req}:deny-note");
    let deny_key = format!("perm:{req}:deny");
    pump_until(&mut rt, 5.0, "the thread permission card", |rt| has(rt, &note_key) && has(rt, &deny_key));

    click(&mut rt, &note_key);
    type_text(&mut rt, "Use printf instead of touch.");
    click(&mut rt, &deny_key);

    pump_until(&mut rt, 20.0, "the denial is recorded with its note", |rt| screen_text(rt).contains("Denied: Use printf instead of touch."));
    assert!(!has(&rt, &deny_key));
    loom_app::bridge::shutdown(&mut rt.state);
}
