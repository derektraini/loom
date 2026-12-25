//! Decision cards, driven headless through the real app: a thread's question with options shows
//! as a card at the top of the "Needs you" queue, a pick answers the thread, and the thread panel
//! keeps the pick as a record.

mod common;
use common::*;
use loom_app::state::UiState;
use loom_core::model::StateKind;
use rune::Runtime;
use serde_json::json;

fn keys(rt: &Runtime<UiState>, prefix: &str) -> Vec<String> {
    rt.elements().into_iter().filter_map(|e| e.key).filter(|k| k.starts_with(prefix)).collect()
}

#[test]
fn a_decision_card_is_answered_from_the_queue() {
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

    pump_until(&mut rt, 20.0, "the decision card", |rt| has(rt, "needs-ask:t-0001") && !keys(rt, "needs-answer:t-0001:").is_empty());
    let words = text_under(&rt, "needs-ask:t-0001");
    assert!(words.contains("Audit copy") && words.contains("Which locales?"), "{words}");
    assert!(words.contains("The 12 launch locales") && words.contains("All 31"), "{words}");
    let rows = keys(&rt, "needs-answer:t-0001:");
    assert_eq!(rows.len(), 2, "{rows:?}");

    click(&mut rt, &rows[1]);
    pump_until(&mut rt, 20.0, "the thread took the answer", |rt| rt.state.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state.kind() != StateKind::WaitingOnYou));
    pump_until(&mut rt, 10.0, "the card closes", |rt| !has(rt, "needs-ask:t-0001"));
    let sent = rt.state.view().and_then(|v| v.transcripts.get("t-0001")).is_some_and(|t| t.iter().any(|i| matches!(i.body, loom_core::model::Item::User { .. }) && i.text() == "Picked option 2: All 31 (Needs two more days)"));
    assert!(sent, "the pick reached the thread as the user's answer");

    // The conversation keeps a one-line receipt of the pick, where the card was pointed at.
    pump_until(&mut rt, 10.0, "the receipt", |rt| !keys(rt, "receipt:").is_empty());
    let receipt = text_under(&rt, &keys(&rt, "receipt:")[0]);
    assert!(receipt.contains("Answered") && receipt.contains("Audit copy") && receipt.contains("All 31"), "{receipt}");

    // The thread panel keeps the card as a record of what was picked, with no live controls.
    rt.state.open_thread("t-0001");
    pump_until(&mut rt, 5.0, "the record", |rt| screen_text(rt).contains("Picked"));
    assert!(!screen_text(&rt).contains("Pick one, or reply in your own words."));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn a_destructive_decision_option_is_marked_and_never_recommended() {
    let card = json!({
        "status": "needs_input",
        "summary": "Cache reset choices ready.",
        "question": "How should I reset the cache?",
        "options": [
            {"label": "Archive cache", "consequence": "Keeps a local backup"},
            {"label": "Delete cache", "consequence": "Permanently deletes files", "destructive": true}
        ],
        "recommended": 1
    });
    let rules = json!([
        coord("cache", "Started **Reset cache**.", json!([{"type": "start_thread", "title": "Reset cache", "prompt": "cache job", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "cache job"}, "script": [{"report": card}]},
    ]);
    let f = Fake::new("decision-destructive", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "Reset the cache");

    // The decision is answered from the queue; the destructive answer says so in words.
    pump_until(&mut rt, 20.0, "the destructive decision in the queue", |rt| has(rt, "needs-answers:t-0001"));
    let words = text_under(&rt, "needs-ask:t-0001");
    assert!(words.contains("Destructive"), "{words}");
    assert!(!words.contains("Recommended"), "a destructive option must never be recommended: {words}");
    loom_app::bridge::shutdown(&mut rt.state);
}
