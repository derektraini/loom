//! A worker's AskUserQuestion: a question card in the thread that parks it on Waiting on you,
//! answered with an option, the user's own words from the composer, or Skip. Runs the real
//! adapter against `fakeagent`, which answers the tool the way the real CLI does (spike S7).

mod common;
use common::*;
use loom_core::hub::{Command, SendMode};
use loom_core::model::ThreadState::*;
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
    h.transcript("t-0001").into_iter().find(|i| i.kind == "permission" && i.tool == "AskUserQuestion" && i.status == "open").map(|i| i.id)
}

/// What fakeagent received for each permission request in the thread's process.
fn responses(h: &H) -> Vec<Value> {
    h.thread_calls("t-0001").iter().flat_map(|c| c["permissions"].as_array().cloned().unwrap_or_default()).map(|p| p["response"].clone()).collect()
}

fn ask(tag: &str) -> (H, String) {
    let mut h = H::new(tag, rules());
    h.send("please ask me something");
    h.wait("question open", 20.0, |h| h.state("t-0001") == Some(WaitingOnYou) && open_question(h).is_some());
    let req = open_question(&h).unwrap();
    (h, req)
}

#[test]
fn a_question_parks_the_thread_and_an_option_answers_it() {
    let (mut h, req) = ask("q-option");
    let t = h.thread("t-0001").unwrap();
    assert_eq!(t.reason, Q, "the question itself is why the thread waits");
    let card = h.transcript("t-0001").into_iter().find(|i| i.id == req).unwrap();
    let questions = loom_core::questions::parse(&serde_json::from_str(&card.detail).unwrap());
    assert_eq!(questions[0].options.len(), 2, "the card carries the options");

    h.cmd(Command::AnswerQuestion { slug: "demo".into(), tid: "t-0001".into(), req: req.clone(), answers: Some(vec![(Q.into(), "Blue".into())]) });
    h.wait("turn finished", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state != WaitingOnYou));
    let card = h.transcript("t-0001").into_iter().find(|i| i.id == req).unwrap();
    assert_eq!((card.status.as_str(), card.text.as_str()), ("answered", "Blue"));
    let r = &responses(&h)[0];
    assert_eq!(r["behavior"], "allow");
    assert_eq!(r["updatedInput"]["answers"][Q], "Blue");
    assert_eq!(r["updatedInput"]["questions"][0]["header"], "Colour", "the original input goes back with the answers");
    assert!(h.transcript("t-0001").iter().any(|i| i.kind == "tool" && i.text.contains("\"Blue\"")), "the worker saw the answer");

    // Answering twice is refused, not double-sent.
    h.cmd(Command::AnswerQuestion { slug: "demo".into(), tid: "t-0001".into(), req, answers: None });
    h.wait("refusal toast", 5.0, |h| h.toasts().iter().any(|t| t.contains("already answered") || t.contains("no longer open")));
    assert_eq!(responses(&h).len(), 1);
}

#[test]
fn a_composer_message_answers_an_open_question_in_the_users_words() {
    let (mut h, req) = ask("q-words");
    h.cmd(Command::SendThreadWith { slug: "demo".into(), tid: "t-0001".into(), text: "  green, actually  ".into(), mode: SendMode::Steer });
    h.wait("turn finished", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state != WaitingOnYou));
    assert_eq!(responses(&h)[0]["updatedInput"]["answers"][Q], "green, actually");
    let card = h.transcript("t-0001").into_iter().find(|i| i.id == req).unwrap();
    assert_eq!(card.text, "green, actually");
    assert!(!h.transcript("t-0001").iter().any(|i| i.kind == "user" && i.text.contains("green")), "it was an answer, not a separate message");
}

#[test]
fn skip_tells_the_worker_to_use_its_judgment() {
    let (mut h, req) = ask("q-skip");
    h.cmd(Command::AnswerQuestion { slug: "demo".into(), tid: "t-0001".into(), req: req.clone(), answers: None });
    h.wait("turn finished", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state != WaitingOnYou));
    assert_eq!(h.transcript("t-0001").into_iter().find(|i| i.id == req).unwrap().status, "skipped");
    let r = &responses(&h)[0];
    assert_eq!(r["behavior"], "deny");
    assert!(r["message"].as_str().unwrap().contains("best judgment"));
}

#[test]
fn the_thread_brief_points_workers_at_the_question_tool() {
    let (h, _) = ask("q-brief");
    let brief = std::fs::read_to_string(h.home.join("projects/demo/threads/t-0001/brief.md")).unwrap();
    assert!(brief.contains("AskUserQuestion tool"), "{brief}");
    assert!(brief.contains("needs_input"), "the end-of-turn route is still there");
}
