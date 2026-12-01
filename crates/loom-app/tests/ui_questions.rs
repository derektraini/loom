//! A worker's mid-turn question (AskUserQuestion), driven headless through the real app: the
//! conversation mirrors it as a line that opens the thread, the card's option answers it with
//! one press, and the card settles to a record of the answer.

mod common;
use common::*;
use loom_core::model::ThreadState;
use rune::Runtime;
use loom_app::state::UiState;
use serde_json::json;

fn keys(rt: &Runtime<UiState>, prefix: &str) -> Vec<String> {
    rt.elements().into_iter().filter_map(|e| e.key).filter(|k| k.starts_with(prefix)).collect()
}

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

    pump_until(&mut rt, 20.0, "the mirror line", |rt| !keys(rt, "mirror:").is_empty());
    let mirror = keys(&rt, "mirror:")[0].clone();
    let req = mirror.trim_start_matches("mirror:").to_owned();
    assert!(text_under(&rt, &mirror).contains("Colours has a question"), "{}", text_under(&rt, &mirror));
    assert_eq!(rt.state.thread("t-0001").unwrap().reason, q);

    click(&mut rt, &mirror);
    pump_until(&mut rt, 5.0, "the question card", |rt| has(rt, &format!("q:{req}:0:1")));
    assert!(screen_text(&rt).contains(q));
    assert!(has(&rt, &format!("q:{req}:skip")));
    assert!(!has(&rt, &format!("q:{req}:answer")), "one question, one answer: no Answer button");

    click(&mut rt, &format!("q:{req}:0:1"));
    pump_until(&mut rt, 5.0, "the card settles", |rt| has(rt, &format!("q:{req}:done")));
    assert!(text_under(&rt, &format!("q:{req}:done")).contains("You answered: Blue"));
    pump_until(&mut rt, 5.0, "the mirror closes", |rt| keys(rt, "mirror:").is_empty());
    pump_until(&mut rt, 20.0, "the thread carries on", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state != ThreadState::WaitingOnYou && t.turns == 1));
    loom_app::bridge::shutdown(&mut rt.state);
}
