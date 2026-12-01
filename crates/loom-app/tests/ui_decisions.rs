//! Decision cards, driven headless through the real app: a thread's question with options shows
//! as a card above the conversation composer, a pick answers the thread, and the thread panel
//! keeps the pick as a record.

mod common;
use common::*;
use loom_app::state::UiState;
use loom_core::model::ThreadState;
use rune::Runtime;
use serde_json::json;

fn keys(rt: &Runtime<UiState>, prefix: &str) -> Vec<String> {
    rt.elements().into_iter().filter_map(|e| e.key).filter(|k| k.starts_with(prefix)).collect()
}

#[test]
fn a_decision_card_is_answered_from_the_conversation() {
    let card = json!({"status": "needs_input", "summary": "Collected every error string.", "question": "Which locales?",
        "options": [{"label": "The 12 launch locales", "consequence": "Ships this week"}, {"label": "All 31", "consequence": "Needs two more days"}], "recommended": 0});
    let rules = json!([
        coord("copy", "Started **Audit copy**.", json!([{"type": "start_thread", "title": "Audit copy", "prompt": "audit job", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "audit job"}, "script": [{"report": card}]},
    ]);
    let f = Fake::new("decision-card", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "Audit the copy");

    pump_until(&mut rt, 20.0, "the decision card", |rt| has(rt, "decision-card:t-0001"));
    let words = text_under(&rt, "decision-card:t-0001");
    assert!(words.contains("Audit copy asks") && words.contains("Which locales?"), "{words}");
    assert!(words.contains("Ships this week") && words.contains("Recommended"), "{words}");
    let rows: Vec<String> = keys(&rt, "decision:t-0001:").into_iter().filter(|k| k.matches(':').count() == 3).collect();
    assert_eq!(rows.len(), 2, "{rows:?}");

    click(&mut rt, &rows[1]);
    pump_until(&mut rt, 10.0, "the card closes", |rt| !has(rt, "decision-card:t-0001"));
    pump_until(&mut rt, 20.0, "the thread took the answer", |rt| rt.state.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state != ThreadState::WaitingOnYou));
    let sent = rt.state.view().and_then(|v| v.transcripts.get("t-0001")).is_some_and(|t| t.iter().any(|i| i.kind == "user" && i.text == "Picked option 2: All 31 (Needs two more days)"));
    assert!(sent, "the pick reached the thread as the user's answer");

    // The thread panel keeps the card as a record of what was picked, with no live controls.
    rt.state.open_thread("t-0001");
    pump_until(&mut rt, 5.0, "the record", |rt| screen_text(rt).contains("Picked"));
    assert!(!screen_text(&rt).contains("Pick one, or reply in your own words."));
    loom_app::bridge::shutdown(&mut rt.state);
}
