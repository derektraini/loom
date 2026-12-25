//! Phase 3 (Tier 2) driven flows: the real app, headless, with a real hub and the fake CLI.

mod common;
use common::*;
use loom_app::state::UiState;
use rune::Runtime;
use serde_json::{Value, json};
use std::sync::Arc;

// ---- Q1: same-thread provider handoff ---------------------------------------------------------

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
    rt.elements().into_iter().filter_map(|e| e.key).rfind(|k| k.starts_with("handoff:") && k.matches(':').count() == 1)
}

fn open_thread(rt: &mut Runtime<UiState>) {
    pump_until(rt, 10.0, "the thread card", |rt| has(rt, "thread-card:t-0001"));
    click(rt, "thread-card:t-0001");
    pump_until(rt, 5.0, "the thread", |rt| has(rt, "thread-menu") && rt.state.view().is_some_and(|v| v.checkpoints.contains_key("t-0001")));
}

#[test]
fn a_pi_thread_starts_fresh_from_its_menu_and_the_switch_is_an_event_in_the_thread_and_on_the_strip() {
    let rules = json!([start_rule(), quiet_reports(), summary_rule()]);
    let f = Fake::new("q1-ui-menu", rules);
    let mut rt = boot_both(&f);
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "The tests need fixing");
    pump_until(&mut rt, 20.0, "the first turn", |rt| rt.state.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state != loom_core::model::ThreadState::Working));
    open_thread(&mut rt);
    click(&mut rt, "thread-menu");
    pump_until(&mut rt, 5.0, "the menu", |rt| rt.elements().iter().any(|e| e.key.as_deref() == Some("thread-menu-fresh") && !e.exiting && e.opacity > 0.99));
    assert!(screen_text(&rt).contains("Start fresh"));
    assert!(!has(&rt, "thread-menu-handoff"), "a pi thread has no other provider to hand off to");
    click(&mut rt, "thread-menu-fresh");

    // The event in the thread and the live note in the activity model.
    pump_until(&mut rt, 20.0, "the note", |rt| loom_app::strip::model(&rt.state).sentences().iter().any(|s| s.contains("Fix tests started fresh on pi")));
    pump_until(&mut rt, 10.0, "the card", |rt| handoff_key(rt).is_some_and(|k| text_under(rt, &format!("{k}:title")) == "Started fresh"));
    let key = handoff_key(&rt).unwrap();
    let sub = text_under(&rt, &format!("{key}:subline"));
    assert!(sub.starts_with("A new pi session · written by pi (") && sub.ends_with("), one call, no tools"), "{sub}");
    assert!(!text_under(&rt, &key).contains("Fix tests"), "the card does not repeat the thread's name");
    assert!(!has(&rt, "thread-trail"), "still one provider: no trail");
    // The packet is one click away, as Markdown.
    click(&mut rt, &format!("{key}:toggle"));
    pump_until(&mut rt, 5.0, "the packet", |rt| has(rt, &format!("{key}:packet")));
    let packet = text_under(&rt, &format!("{key}:packet"));
    assert!(packet.contains("This thread, \"Fix tests\", starts fresh with you here") && packet.contains("Fix the tests") && packet.contains("Pin the clock"), "{packet}");
    loom_app::bridge::shutdown(&mut rt.state);
}

fn parked_rules() -> Value {
    json!([
        start_rule(),
        quiet_reports(),
        summary_rule(),
        {"when": {"role": "thread", "contains": "Continue the turn the usage limit interrupted"}, "script": [{"report": {"status": "done", "summary": "Finished on the new session"}}]},
        {"when": {"role": "thread", "contains": "do the work"}, "script": [{"text": "working"}, {"rate_limit": {"status": "rejected", "no_reset": true}}]},
    ])
}

#[test]
fn a_parked_pi_thread_offers_switch_model_and_starting_fresh_carries_the_interrupted_turn() {
    let f = Fake::new("q1-ui-parked", parked_rules());
    let mut rt = boot_both(&f);
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "The tests need fixing");
    pump_until(&mut rt, 20.0, "parked", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.park().is_some()));
    open_thread(&mut rt);
    pump_until(&mut rt, 5.0, "the park line", |rt| has(rt, "thread-park") && has(rt, "thread-continue") && has(rt, "thread-switch-model"));
    assert!(!has(&rt, "thread-handoff"), "no hand-to-another-provider on a pi thread");
    let before = rt.state.thread("t-0001").unwrap().native_session_id.clone();
    click(&mut rt, "thread-menu");
    pump_until(&mut rt, 5.0, "the menu", |rt| rt.elements().iter().any(|e| e.key.as_deref() == Some("thread-menu-fresh") && !e.exiting && e.opacity > 0.99));
    click(&mut rt, "thread-menu-fresh");
    pump_until(&mut rt, 20.0, "the pending turn finished fresh", |rt| rt.state.thread("t-0001").is_some_and(|t| t.native_session_id != before && t.last_report == "Finished on the new session"));
    pump_until(&mut rt, 5.0, "the park gone", |rt| !has(rt, "thread-park"));
    assert!(screen_text(&rt).contains("Continue the turn the usage limit interrupted on pi"));
    loom_app::bridge::shutdown(&mut rt.state);
}

// ---- A thread an earlier Loom imported read-only ----------------------------------------------

#[test]
fn a_stored_read_only_import_says_why_has_a_disabled_composer_and_offers_continue_as_new_thread() {
    let scene = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "import-readonly").expect("no scene import-readonly").1;
    let mut rt = rune::App::new(loom_app::spec())
        .init(move || {
            let mut s = loom_app::bridge::initial_state(loom_app::bridge::Boot { home: None, providers: None, hub: false });
            scene(&mut s);
            s
        })
        .headless_runtime(loom_app::SIZE, rune::Env::new(false, 2.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let banner = text_under(&rt, "thread-readonly");
    assert!(banner.contains("Read-only import") && banner.contains("cannot be sent messages"), "{banner}");
    assert!(has(&rt, "thread-continue-import"), "Continue as new thread is offered");
    assert!(has(&rt, "thread-composer-input") && !has(&rt, "thread-composer-send"), "the composer is shown disabled, with no send control");
    click(&mut rt, "thread-composer-input");
    type_text(&mut rt, "hello?");
    assert!(rt.state.thread_draft.text.is_empty(), "a disabled composer takes no text");

    // An import of a claude session that could once resume is read-only too: Loom no longer runs
    // claude, so it says that and still offers Continue as new thread.
    let mut rt = rune::App::new(loom_app::spec())
        .init(move || {
            let mut s = loom_app::bridge::initial_state(loom_app::bridge::Boot { home: None, providers: None, hub: false });
            scene(&mut s);
            let t = s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0007").unwrap();
            t.provider = "claude".into();
            t.imported.as_mut().unwrap().read_only = false;
            s
        })
        .headless_runtime(loom_app::SIZE, rune::Env::new(false, 2.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let banner = text_under(&rt, "thread-readonly");
    assert!(banner.contains("claude CLI") && banner.contains("cannot receive messages"), "{banner}");
    assert!(has(&rt, "thread-continue-import"), "Continue as new thread is offered for a resumable claude import");
    assert!(!screen_text(&rt).contains("resumed in place"), "no false claim that messages continue the session");
}
