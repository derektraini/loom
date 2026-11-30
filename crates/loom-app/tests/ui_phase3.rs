//! Phase 3 (Tier 2) driven flows: the real app, headless, with a real hub and the fake CLI.

mod common;
use common::*;
use loom_app::state::UiState;
use rune::Runtime;
use serde_json::{Value, json};
use std::sync::Arc;

// ---- Q1: same-thread provider handoff ---------------------------------------------------------

fn strip(rt: &Runtime<UiState>) -> String {
    text_under(rt, "strip")
}

/// The app with both providers (claude and pi), each the fake CLI.
fn boot_both(f: &Fake) -> Runtime<UiState> {
    let env = [("FAKEAGENT_SCENARIO", f.scenario.to_string_lossy().into_owned()), ("FAKEAGENT_LOG", f.log.to_string_lossy().into_owned())];
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let pi: Arc<dyn loom_engine::Provider> = Arc::new(loom_engine::testing::WithEnv::new(Arc::new(loom_engine::pi::Pi::at(loom_fakeagent::bin_path())), &env));
    boot(f.home.clone(), vec![f.provider(), pi])
}

fn summary_rule() -> Value {
    json!({"when": {"role": "handoff"}, "text": "```json\n{\"goal\": \"Fix the tests\", \"decisions\": [\"Pin the clock\"], \"state\": \"One commit\", \"open_questions\": []}\n```"})
}

fn start_rule() -> Value {
    coord("tests", "Started **Fix tests**.", json!([{"type": "start_thread", "title": "Fix tests", "prompt": "do the work", "repo": "demo", "kind": "code"}]))
}

/// The key of the newest handoff event on screen (`handoff:<n>`).
fn handoff_key(rt: &Runtime<UiState>) -> Option<String> {
    rt.elements().into_iter().filter_map(|e| e.key).filter(|k| k.starts_with("handoff:") && k.matches(':').count() == 1).last()
}

fn open_thread(rt: &mut Runtime<UiState>) {
    pump_until(rt, 10.0, "the thread card", |rt| has(rt, "thread-card:t-0001"));
    click(rt, "thread-card:t-0001");
    pump_until(rt, 5.0, "the thread", |rt| has(rt, "thread-menu"));
}

#[test]
fn a_thread_continues_on_pi_from_its_menu_and_the_switch_is_an_event_in_the_thread_and_on_the_strip() {
    let rules = json!([start_rule(), quiet_reports(), summary_rule()]);
    let f = Fake::new("q1-ui-menu", rules);
    let mut rt = boot_both(&f);
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "The tests need fixing");
    pump_until(&mut rt, 20.0, "the first turn", |rt| rt.state.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state != loom_core::model::ThreadState::Working));
    open_thread(&mut rt);
    assert!(!has(&rt, "thread-trail"), "one provider so far: no trail");
    click(&mut rt, "thread-menu");
    pump_until(&mut rt, 5.0, "the menu", |rt| has(rt, "thread-menu-handoff"));
    assert!(screen_text(&rt).contains("Continue on pi"));
    click(&mut rt, "thread-menu-handoff");

    // The event in the thread, the sentence on the strip, the trail in the header.
    pump_until(&mut rt, 20.0, "the strip sentence", |rt| strip(rt).contains("Fix tests handed off from claude to pi"));
    pump_until(&mut rt, 10.0, "the handoff card", |rt| handoff_key(rt).is_some_and(|k| text_under(rt, &k).contains("Handed off from claude to pi")));
    let key = handoff_key(&rt).unwrap();
    assert!(text_under(&rt, &key).contains("Summary written by pi"), "{}", text_under(&rt, &key));
    pump_until(&mut rt, 5.0, "the trail", |rt| text_under(rt, "thread-trail") == "Ran on claude, then pi");
    assert!(text_under(&rt, "thread-unattended").contains("pi"));
    // The packet is one click away, as Markdown.
    assert!(!has(&rt, &format!("{key}:packet")));
    click(&mut rt, &format!("{key}:toggle"));
    pump_until(&mut rt, 5.0, "the packet", |rt| has(rt, &format!("{key}:packet")));
    let packet = text_under(&rt, &format!("{key}:packet"));
    assert!(packet.contains("Handoff packet: Fix tests") && packet.contains("Fix the tests") && packet.contains("Pin the clock"), "{packet}");
    click(&mut rt, &format!("{key}:toggle"));
    pump_until(&mut rt, 5.0, "the packet closed", |rt| !has(rt, &format!("{key}:packet")));
    // The menu now offers the way back.
    click(&mut rt, "thread-menu");
    pump_until(&mut rt, 5.0, "the menu again", |rt| has(rt, "thread-menu-handoff"));
    assert!(screen_text(&rt).contains("Continue on claude"));
    loom_app::bridge::shutdown(&mut rt.state);
}

fn parked_rules() -> Value {
    json!([
        start_rule(),
        quiet_reports(),
        summary_rule(),
        {"when": {"role": "thread", "contains": "Continue the turn the usage limit interrupted"}, "script": [{"report": {"status": "done", "summary": "Finished on pi"}}]},
        {"when": {"role": "thread", "contains": "do the work"}, "script": [{"text": "working"}, {"rate_limit": {"status": "rejected", "no_reset": true}}]},
    ])
}

#[test]
fn a_parked_thread_offers_continue_on_pi_beside_resume_now() {
    let f = Fake::new("q1-ui-parked", parked_rules());
    let mut rt = boot_both(&f);
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "The tests need fixing");
    pump_until(&mut rt, 20.0, "parked", |rt| rt.state.thread("t-0001").is_some_and(|t| t.limit_park.is_some()));
    open_thread(&mut rt);
    pump_until(&mut rt, 5.0, "the park line", |rt| has(rt, "thread-park") && has(rt, "thread-continue") && has(rt, "thread-handoff"));
    assert!(text_under(&rt, "thread-handoff").contains("Continue on pi"));
    assert!(text_under(&rt, "thread-handoff-reason").contains("takes the interrupted turn over"));
    click(&mut rt, "thread-handoff");
    pump_until(&mut rt, 20.0, "the pending turn finished on pi", |rt| rt.state.thread("t-0001").is_some_and(|t| t.provider == "pi" && t.last_report == "Finished on pi"));
    pump_until(&mut rt, 5.0, "the park gone", |rt| !has(rt, "thread-park") && !has(rt, "thread-handoff"));
    assert!(screen_text(&rt).contains("Continue the turn the usage limit interrupted on claude"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn without_pi_the_handoff_control_is_disabled_and_says_why() {
    let f = Fake::new("q1-ui-nopi", parked_rules());
    // claude only: pi is not available here.
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "The tests need fixing");
    pump_until(&mut rt, 20.0, "parked", |rt| rt.state.thread("t-0001").is_some_and(|t| t.limit_park.is_some()));
    open_thread(&mut rt);
    pump_until(&mut rt, 5.0, "the control", |rt| has(rt, "thread-handoff"));
    let why = text_under(&rt, "thread-handoff-reason");
    assert!(why.contains("pi is not available here") && why.contains("cannot continue there"), "{why}");
    // Disabled: pressing it does nothing.
    click(&mut rt, "thread-handoff");
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(handoff_key(&rt).is_none());
    assert_eq!(rt.state.thread("t-0001").unwrap().provider, "claude");
    // The menu item says the same in place.
    click(&mut rt, "thread-menu");
    pump_until(&mut rt, 5.0, "the menu", |rt| has(rt, "thread-menu-handoff"));
    assert!(screen_text(&rt).contains("pi is not available here"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn the_coordinators_handoff_suggestion_is_a_card_with_continue_and_dismiss() {
    let rules = json!([
        start_rule(),
        coord("stuck", "pi could continue it.", json!([{"type": "suggest_handoff", "thread": "t-0001", "reason": "pi could continue Fix tests now"}])),
        quiet_reports(),
        summary_rule(),
    ]);
    let f = Fake::new("q1-ui-suggest", rules);
    let mut rt = boot_both(&f);
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "The tests need fixing");
    pump_until(&mut rt, 20.0, "the first turn", |rt| rt.state.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state != loom_core::model::ThreadState::Working));
    send_message(&mut rt, "is it stuck?");
    let card = |rt: &Runtime<UiState>| rt.elements().into_iter().filter_map(|e| e.key).filter(|k| k.starts_with("hsuggest:") && k.ends_with(":dismiss")).last().map(|k| k.trim_end_matches(":dismiss").to_owned());
    pump_until(&mut rt, 20.0, "the card", |rt| card(rt).is_some());
    let first = card(&rt).unwrap();
    assert!(text_under(&rt, &first).contains("continue Fix tests on pi") && text_under(&rt, &first).contains("pi could continue Fix tests now"));
    assert_eq!(rt.state.thread("t-0001").unwrap().provider, "claude", "only a card");
    click(&mut rt, &format!("{first}:dismiss"));
    pump_until(&mut rt, 5.0, "dismissed", |rt| screen_text(rt).contains("Dismissed") && !has(rt, &format!("{first}:continue")));
    send_message(&mut rt, "still stuck?");
    pump_until(&mut rt, 20.0, "a second card", |rt| card(rt).is_some_and(|c| c != first));
    let second = card(&rt).unwrap();
    click(&mut rt, &format!("{second}:continue"));
    pump_until(&mut rt, 20.0, "handed off", |rt| rt.state.thread("t-0001").is_some_and(|t| t.provider == "pi"));
    pump_until(&mut rt, 5.0, "the card says so", |rt| screen_text(rt).contains("Handed off; Fix tests is on pi now"));
    loom_app::bridge::shutdown(&mut rt.state);
}
