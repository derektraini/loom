//! Phase 2 (Tier 1) hub behaviour, against the fake CLI: the activity stream behind the strip,
//! usage-limit park and resume, composer send modes, per-turn checkpoints and diff comments.

mod common;
use common::*;
use loom_core::hub::UiEvent;
use loom_core::model::ThreadState::*;
use serde_json::json;

fn activity(h: &H) -> Vec<Vec<loom_core::activity::ThreadActivity>> {
    h.events.iter().filter_map(|e| if let UiEvent::Activity { items, .. } = e { Some(items.clone()) } else { None }).collect()
}

#[test]
fn the_activity_stream_names_each_real_tool_event_and_ends_with_the_turn() {
    let rules = json!([
        coord("tests", "Started.", json!([start("Fix the tests", "run them")])),
        quiet_reports(),
        thread_rule("run them", json!([
            {"text": "Looking.", "delay_ms": 5},
            {"tool": "Bash", "input": {"command": "cargo test"}, "result": "ok"},
            {"sleep_ms": 150},
            {"tool": "Edit", "input": {"file_path": "/repo/src/main.rs"}, "result": "ok"},
            {"sleep_ms": 150},
            {"report": {"status": "done", "summary": "Fixed"}}
        ])),
    ]);
    let mut h = H::new("p1-activity", rules);
    h.send("please fix the tests");
    h.wait("the turn to finish", 30.0, |h| h.state("t-0001") == Some(Idle) && activity(h).last().is_some_and(|l| l.is_empty()));
    let seen: Vec<String> = activity(&h).into_iter().flatten().filter(|a| a.tid == "t-0001").map(|a| a.action).collect();
    for want in ["starting", "running cargo test", "editing src/main.rs"] {
        assert!(seen.iter().any(|a| a == want), "never said {want:?}: {seen:?}");
    }
    let first = activity(&h).into_iter().flatten().next().unwrap();
    assert!(first.turn_started > 0 && first.last_event >= first.turn_started);
    // The coordinator's outcome is a sentence.
    let outcomes: Vec<String> = h.events.iter().filter_map(|e| if let UiEvent::CoordOutcome { text, .. } = e { Some(text.clone()) } else { None }).collect();
    assert_eq!(outcomes, ["Coordinator sent 'Fix the tests' to a new thread"]);
}

#[test]
fn a_permission_prompt_is_the_named_action_while_it_waits() {
    let rules = json!([
        coord("touch", "Started.", json!([start("Touch a file", "touch it")])),
        quiet_reports(),
        thread_rule("touch it", json!([
            {"tool": "Bash", "input": {"command": "touch a.txt"}, "ask_permission": true, "result": "ok"},
            {"report": {"status": "done", "summary": "Touched"}}
        ])),
    ]);
    let mut h = H::with_config("p1-perm", rules, |_| {});
    h.send("touch a file");
    h.wait("the prompt", 30.0, |h| h.state("t-0001") == Some(WaitingOnYou));
    h.wait("the named wait", 5.0, |h| activity(h).last().is_some_and(|l| l.iter().any(|a| a.action == "waiting for permission to use Bash")));
}
