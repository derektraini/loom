//! A thread's "Coordinator" crumb carries the unread dot when the coordinator wrote while you were
//! in the thread, and loses it once you have seen the conversation.

mod common;
use common::*;
use serde_json::json;

#[test]
fn the_coordinator_crumb_says_when_the_coordinator_wrote_while_you_were_away() {
    let rules = json!([
        coord("Make three files please", "Started a thread for it.", json!([{"type": "start_thread", "title": "Three files", "prompt": "make three files", "repo": "demo", "kind": "code"}])),
        // The thread's report wakes the coordinator, and it says something.
        {"when": {"role": "coordinator", "event": "thread_reports"}, "envelope": {"say": "Three files is done: it made the files.", "actions": []}},
        {"when": {"role": "thread", "contains": "make three files"}, "script": [{"sleep_ms": 400}, {"report": {"status": "done", "summary": "Finished the job"}}]},
    ]);
    let f = Fake::new("crumb-dot", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "Make three files please");
    pump_until(&mut rt, 20.0, "the thread", |rt| has(rt, "needs-line:t-0001"));

    // In the thread, before the coordinator says more: no dot.
    click(&mut rt, "needs-line:t-0001");
    pump_until(&mut rt, 5.0, "the thread view", |rt| has(rt, "thread-back"));
    assert!(!has(&rt, "thread-back-unread"));

    // The report wakes the coordinator, which writes while you are in the thread: the dot.
    pump_until(&mut rt, 20.0, "the unread dot", |rt| has(rt, "thread-back-unread"));
    assert_eq!(help_of(&rt, "thread-back").as_deref(), Some("Back to the coordinator. It wrote since you last looked."));
    // The other way back says the same.
    assert!(has(&rt, "needs-coordinator-unread"));

    // Back to the conversation: seen. Into the thread again: no dot.
    click(&mut rt, "thread-back");
    pump_until(&mut rt, 5.0, "back", |rt| rt.state.open_thread.is_none());
    pump_until(&mut rt, 5.0, "the conversation", |rt| rt.state.view().is_some_and(|v| v.conv.iter().any(|e| e.text().contains("Three files is done"))));
    pump_until(&mut rt, 2.0, "a few frames on the conversation", |rt| rt.state.clock > 0.0);
    rt.update(|s, _| s.open_thread = Some("t-0001".into()));
    pump_until(&mut rt, 5.0, "the thread again", |rt| has(rt, "thread-back"));
    assert!(!has(&rt, "thread-back-unread"), "what was seen is not news");
    assert!(!has(&rt, "needs-coordinator-unread"));
    loom_app::bridge::shutdown(&mut rt.state);
}

fn help_of(rt: &rune::Runtime<loom_app::state::UiState>, key: &str) -> Option<String> {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).and_then(|e| e.help)
}
