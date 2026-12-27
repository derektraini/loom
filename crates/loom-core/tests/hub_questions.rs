//! A worker's AskUserQuestion: a question card in the thread that parks it on Waiting on you,
//! answered with an option, the user's own words from the composer, or Skip. Runs the real
//! adapter against `fakeagent`, which answers the tool the way the real CLI does (spike S7).

mod common;
use common::*;
use loom_core::hub::{Command, SendMode, Target};
use loom_core::model::StateKind::*;
use serde_json::{Value, json};

const Q: &str = "Which colour do you prefer, red or blue?";

fn rules() -> Value {
    json!([
        coord("ask me", "Started.", json!([start("Colours", "ask about colour")])),
        quiet_reports(),
        thread_rule("ask about colour", json!([
            {"tool": "AskUserQuestion", "input": {"questions": [{"question": Q, "header": "Colour", "options": [{"label": "Red", "description": "Choose red"}, {"label": "Blue", "description": "Choose blue"}], "multiSelect": false}]}, "ask_permission": true},
            {"report": {"status": "done", "summary": "Asked and carried on"}}
        ])),
    ])
}

fn open_question(h: &H) -> Option<String> {
    h.transcript("t-0001").into_iter().find(|i| i.kind() == "permission" && i.tool() == "AskUserQuestion" && i.status() == "open").map(|i| i.id())
}

/// What fakeagent received for each gate in the thread's process (decoded `extension_ui_response`).
fn responses(h: &H) -> Vec<Value> {
    h.thread_gates("t-0001")
}

#[cfg(test)]
fn ask(tag: &str) -> (H, String) {
    let mut h = H::new(tag, rules());
    h.send("please ask me something");
    h.wait("question open", 20.0, |h| h.state("t-0001") == Some(WaitingOnYou) && open_question(h).is_some());
    let req = open_question(&h).expect("open question request");
    (h, req)
}

#[test]
fn a_question_parks_the_thread_and_an_option_answers_it() {
    let (mut h, req) = ask("q-option");
    let t = h.thread("t-0001").unwrap();
    assert_eq!(t.reason(), Q, "the question itself is why the thread waits");
    let card = h.transcript("t-0001").into_iter().find(|i| i.id() == req).unwrap();
    let questions = loom_core::questions::parse(&serde_json::from_str(&card.detail()).unwrap());
    assert_eq!(questions[0].options.len(), 2, "the card carries the options");

    h.cmd(Command::AnswerQuestion { slug: "demo".into(), tid: "t-0001".into(), req: req.clone(), answers: Some(vec![(Q.into(), "Blue".into())]) });
    h.wait("turn finished", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state.kind() != WaitingOnYou));
    let card = h.transcript("t-0001").into_iter().find(|i| i.id() == req).unwrap();
    assert_eq!((card.status().as_str(), card.text()), ("answered", "Blue"));
    let r = &responses(&h)[0];
    assert_eq!(r["tool"], "AskUserQuestion");
    assert_eq!(r["answers"][Q], "Blue", "{r}");
    assert!(h.transcript("t-0001").iter().any(|i| i.kind() == "tool" && i.text().contains("\"Blue\"")), "the worker saw the answer");

    // Answering twice is refused, not double-sent.
    h.cmd(Command::AnswerQuestion { slug: "demo".into(), tid: "t-0001".into(), req, answers: None });
    h.wait("refusal toast", 5.0, |h| h.toasts().iter().any(|t| t.contains("already answered") || t.contains("no longer open")));
    assert_eq!(responses(&h).len(), 1);
}

#[test]
fn a_composer_message_answers_an_open_question_in_the_users_words() {
    let (mut h, req) = ask("q-words");
    h.cmd(Command::Send { slug: "demo".into(), target: Target::Thread("t-0001".into()), text: "  green, actually  ".into(), mode: SendMode::Steer });
    h.wait("turn finished", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state.kind() != WaitingOnYou));
    assert_eq!(responses(&h)[0]["answers"][Q], "green, actually");
    let card = h.transcript("t-0001").into_iter().find(|i| i.id() == req).unwrap();
    assert_eq!((card.status().as_str(), card.text()), ("answered", "green, actually"));
    assert!(!h.transcript("t-0001").iter().any(|i| i.kind() == "user" && i.text().contains("green")), "it was an answer, not a separate message");
}

#[test]
fn skip_tells_the_worker_to_use_its_judgment() {
    let (mut h, req) = ask("q-skip");
    h.cmd(Command::AnswerQuestion { slug: "demo".into(), tid: "t-0001".into(), req: req.clone(), answers: None });
    h.wait("turn finished", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state.kind() != WaitingOnYou));
    assert_eq!(h.transcript("t-0001").into_iter().find(|i| i.id() == req).unwrap().status(), "skipped");
    let r = &responses(&h)[0];
    assert_eq!(r["skipped"], true, "{r}");
    assert!(r["message"].as_str().unwrap().contains("best judgment"));
}

#[test]
fn the_thread_brief_points_workers_at_the_question_tool() {
    let (h, _) = ask("q-brief");
    let brief = std::fs::read_to_string(h.home.join("projects/demo/threads/t-0001/brief.md")).unwrap();
    assert!(brief.contains("AskUserQuestion tool"), "{brief}");
    assert!(brief.contains("needs_input"), "the end-of-turn route is still there");
}

fn pi_question_rules(q_multi: &str) -> serde_json::Value {
    json!([
        coord("ask on pi", "Started.", json!([
            {"type": "start_thread", "title": "Pi platforms", "prompt": "ask pi multi", "repo": "demo", "provider": "pi"}
        ])),
        quiet_reports(),
        thread_rule("ask pi option", json!([
            {"tool": "AskUserQuestion", "input": {"questions": [{"question": Q, "header": "Colour", "options": [{"label": "Red", "description": "Choose red"}, {"label": "Blue", "description": "Choose blue"}], "multiSelect": false}]}, "ask_permission": true},
            {"report": {"status": "done", "summary": "Answered option on pi"}}
        ])),
        thread_rule("ask pi multi", json!([
            {"tool": "AskUserQuestion", "input": {"questions": [{"question": q_multi, "header": "Targets", "options": [{"label": "macOS"}, {"label": "iOS"}, {"label": "visionOS"}], "multiSelect": true}]}, "ask_permission": true},
            {"report": {"status": "done", "summary": "Answered multi-select on pi"}}
        ])),
    ])
}

#[test]
fn a_multi_select_answer_joins_labels_and_stop_expires_an_open_question() {
    let q_multi = "Which platforms should we ship?";
    let mut h = H::new("q-pi-multi", pi_question_rules(q_multi));
    h.send("ask on pi please");
    h.wait("multi-select question open", 20.0, |h| h.state("t-0001") == Some(WaitingOnYou) && open_question(h).is_some());
    let req = open_question(&h).unwrap();
    h.cmd(Command::AnswerQuestion { slug: "demo".into(), tid: "t-0001".into(), req, answers: Some(vec![(q_multi.into(), "macOS, iOS".into())]) });
    h.wait("turn 1 finished", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state.kind() != WaitingOnYou));
    assert!(h.transcript("t-0001").iter().any(|i| i.kind() == "tool" && i.tool() == "AskUserQuestion" && i.text().contains("macOS, iOS")));

    h.send_thread("t-0001", "ask pi option");
    h.wait("second question open", 20.0, |h| h.state("t-0001") == Some(WaitingOnYou) && open_question(h).is_some());
    let req = open_question(&h).unwrap();
    h.cmd(Command::StopThread { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("stopped while question open", 15.0, |h| h.state("t-0001") == Some(Stopped));
    h.wait("question card expired", 5.0, |h| h.transcript("t-0001").iter().any(|i| i.id() == req && i.status() != "open"));
}
