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
    // R3.11 (re-pointed): the card is titled "Handoff packet" (the panel already names the
    // thread) and its subline says where it went and who wrote the summary, from the event.
    pump_until(&mut rt, 10.0, "the handoff card", |rt| handoff_key(rt).is_some_and(|k| text_under(rt, &format!("{k}:title")) == "Handoff packet"));
    let key = handoff_key(&rt).unwrap();
    let sub = text_under(&rt, &format!("{key}:subline"));
    assert!(sub.starts_with("From claude to pi · written by pi (") && sub.ends_with("), one call, no tools"), "{sub}");
    assert!(!text_under(&rt, &key).contains("Fix tests"), "the card does not repeat the thread's name");
    pump_until(&mut rt, 5.0, "the trail", |rt| text_under(rt, "thread-trail") == "Ran on claude, then pi");
    assert!(text_under(&rt, "thread-unattended").contains("pi"));
    // The packet is one click away, as Markdown.
    assert!(!has(&rt, &format!("{key}:packet")));
    click(&mut rt, &format!("{key}:toggle"));
    pump_until(&mut rt, 5.0, "the packet", |rt| has(rt, &format!("{key}:packet")));
    let packet = text_under(&rt, &format!("{key}:packet"));
    assert!(packet.contains("This thread, \"Fix tests\", was running on claude") && !packet.contains("Handoff packet") && packet.contains("Fix the tests") && packet.contains("Pin the clock"), "{packet}");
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

// ---- Q2: fan-out compare ----------------------------------------------------------------------

fn member(tid: &str, script: Value) -> Value {
    json!({"when": {"role": "thread", "thread": tid}, "script": script})
}

fn press_path(rt: &mut Runtime<UiState>, suffix: &str) {
    let e = rt.elements().into_iter().find(|e| e.path.ends_with(suffix) && !e.exiting).unwrap_or_else(|| panic!("no element whose path ends with {suffix}"));
    let (x, y) = (e.rect[0] + e.rect[2] / 2.0, e.rect[1] + e.rect[3] / 2.0);
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

fn show_overview(rt: &mut Runtime<UiState>) {
    if !rt.state.inspector.is_open() {
        click(rt, "overview-toggle");
    }
    pump_until(rt, 5.0, "the overview", |rt| has(rt, "overview-tabs") || has(rt, "overview-threads"));
}

#[test]
fn fan_out_from_the_dialog_compare_comment_on_a_candidate_pick_a_winner_and_reopen_an_archived_one() {
    let rules = json!([
        member("t-0001", json!([{"fs": {"write": "a.txt", "content": "one\ntwo\n"}}, {"git_commit": "attempt one"}, {"report": {"status": "done", "summary": "Attempt one wrote a.txt"}}])),
        member("t-0002", json!([{"fs": {"write": "b.txt", "content": "bee\n"}}, {"git_commit": "attempt two"}, {"report": {"status": "done", "summary": "Attempt two wrote b.txt"}}])),
        member("t-0003", json!([{"fs": {"write": "c.txt", "content": "sea\n"}}, {"git_commit": "attempt three"}, {"fs": {"write": "u.txt", "content": "untracked\n"}}, {"report": {"status": "done", "summary": "Attempt three wrote c.txt"}}])),
        quiet_reports(),
    ]);
    let f = Fake::new("q2-ui-flow", rules);
    // The main checkout has a file of the user's that is not committed (not part of a fan-out).
    std::fs::write(f.repo.join("scratch.txt"), "mine\n").unwrap();
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);

    // The dialog: prompt, count with 3 preselected, the ceiling line, the dirty-checkout line.
    click(&mut rt, "fanout-open");
    pump_until(&mut rt, 5.0, "the dialog", |rt| has(rt, "fanout-prompt") && has(rt, "fanout-dirty"));
    assert_eq!(rt.state.fanout_dialog.count, 3);
    assert!(text_under(&rt, "fanout-ceiling").contains("up to 4 workers may run at once instead of 2"), "{}", text_under(&rt, "fanout-ceiling"));
    assert!(text_under(&rt, "fanout-dirty").contains("uncommitted changes") && text_under(&rt, "fanout-dirty").contains("last commit on main"));
    assert!(text_under(&rt, "fanout-start").contains("Start 3 attempts"));
    click(&mut rt, "fanout-prompt");
    type_text(&mut rt, "Add a small file");
    click(&mut rt, "fanout-start");
    pump_until(&mut rt, 5.0, "the dialog closed", |rt| !has(rt, "fanout-prompt"));
    pump_until(&mut rt, 30.0, "all three reported", |rt| ["t-0001", "t-0002", "t-0003"].iter().all(|t| rt.state.thread(t).is_some_and(|t| t.state == loom_core::model::ThreadState::ReadyForReview)));
    assert!(has(&rt, "fanout-card:f-001"), "one card in the conversation");

    // The group in the Overview, and its comparison.
    show_overview(&mut rt);
    pump_until(&mut rt, 5.0, "the group in the overview", |rt| has(rt, "fanout:f-001"));
    assert!(text_under(&rt, "fanout:f-001").contains("3 attempts from main"));
    click(&mut rt, "fanout:f-001:compare");
    pump_until(&mut rt, 10.0, "the cards", |rt| ["t-0001", "t-0002", "t-0003"].iter().all(|t| has(rt, &format!("compare-card:{t}"))));
    // A turn's usage row can land a moment after its last state change; the card follows it.
    pump_until(&mut rt, 10.0, "the first card's cost", |rt| text_under(rt, "compare-card:t-0001").contains("$0."));
    let c1 = text_under(&rt, "compare-card:t-0001");
    assert!(c1.contains("Attempt 1") && c1.contains("+2") && c1.contains("a.txt") && c1.contains("Attempt one wrote a.txt") && c1.contains("in turns") && c1.contains("$0."), "{c1}");
    let c3 = text_under(&rt, "compare-card:t-0003");
    assert!(c3.contains("c.txt") && c3.contains("u.txt") && c3.contains("some uncommitted"), "{c3}");
    // R1: the reason is the one refusal prediction, and the pick it predicts is disabled.
    assert!(text_under(&rt, "compare-card:t-0003:merge-note").to_lowercase().contains("uncommitted"), "{:?}", text_under(&rt, "compare-card:t-0003"));

    // A candidate's full diff, a comment on one of its lines, and back to the comparison.
    click(&mut rt, "compare-card:t-0001:diff");
    pump_until(&mut rt, 10.0, "the review page", |rt| has(rt, "review-diff") && rt.state.review.as_ref().is_some_and(|r| r.tid == "t-0001"));
    press_path(&mut rt, ".n2/gutter/plus");
    pump_until(&mut rt, 5.0, "the comment composer", |rt| has(rt, "comment-draft-input"));
    click(&mut rt, "comment-draft-input");
    type_text(&mut rt, "Why two lines?");
    enter(&mut rt);
    pump_until(&mut rt, 10.0, "the comment saved", |rt| text_under(rt, "review-comments-count").contains("1 open comment"));
    assert!(f.home.join("projects/demo/threads/t-0001/comments.json").exists());
    click(&mut rt, "review-back");
    pump_until(&mut rt, 5.0, "back on the comparison", |rt| has(rt, "compare-card:t-0001") && !has(rt, "review-diff"));

    // Pick a winner: it merges, the others are archived.
    click(&mut rt, "compare-card:t-0002:pick");
    pump_until(&mut rt, 20.0, "picked", |rt| has(rt, "compare-card:t-0001:reopen") && has(rt, "compare-card:t-0003:reopen"));
    pump_until(&mut rt, 5.0, "the winner card", |rt| text_under(rt, "compare-card:t-0002:state").contains("Winner"));
    assert!(f.repo.join("b.txt").exists() && !f.repo.join("a.txt").exists());
    assert!(text_under(&rt, "compare-summary").contains("Attempt 2 was picked and merged into main. 2 archived."));
    assert!(text_under(&rt, "compare-card:t-0003:note").contains("Worktree removed"));
    let wt3 = std::path::PathBuf::from(rt.state.thread("t-0003").unwrap().cwd.clone());
    assert!(!wt3.exists());

    // An archived candidate, opened: it says so and offers Reopen; Reopen gives its files back.
    click(&mut rt, "compare-back");
    show_overview(&mut rt);
    rt.update(|s, _| s.open_thread("t-0003"));
    pump_until(&mut rt, 5.0, "the archived thread", |rt| has(rt, "thread-archived") && has(rt, "thread-archived-reopen"));
    assert!(text_under(&rt, "thread-archived").contains("Archived: another attempt of its fan-out was picked"));
    click(&mut rt, "thread-archived-reopen");
    pump_until(&mut rt, 10.0, "reopened", |rt| rt.state.thread("t-0003").is_some_and(|t| !t.archived) && !has(rt, "thread-archived"));
    assert_eq!(std::fs::read_to_string(wt3.join("u.txt")).unwrap(), "untracked\n");
    // The thread's own line about the reopen arrives just after its state does.
    pump_until(&mut rt, 5.0, "the reopen line in the thread", |rt| screen_text(rt).contains("uncommitted and untracked ones included"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn the_coordinators_fan_out_suggestion_is_a_card_with_fan_out_and_dismiss() {
    let rules = json!([
        coord("ways", "Worth trying a few ways.", json!([{"type": "suggest_fanout", "title": "Small file", "prompt": "Add a small file", "repo": "demo", "count": 2}])),
        quiet_reports(),
    ]);
    let f = Fake::new("q2-ui-suggest", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "a few ways to do this?");
    let card = |rt: &Runtime<UiState>| rt.elements().into_iter().filter_map(|e| e.key).filter(|k| k.starts_with("fsuggest:") && k.ends_with(":start")).last().map(|k| k.trim_end_matches(":start").to_owned());
    pump_until(&mut rt, 20.0, "the card", |rt| card(rt).is_some());
    let first = card(&rt).unwrap();
    assert!(text_under(&rt, &first).contains("Suggested fan-out: Small file") && text_under(&rt, &format!("{first}:start")).contains("Fan out 2"));
    assert!(rt.state.view().unwrap().threads.is_empty(), "only a card");
    click(&mut rt, &format!("{first}:dismiss"));
    pump_until(&mut rt, 5.0, "dismissed", |rt| !has(rt, &format!("{first}:start")) && screen_text(rt).contains("Dismissed"));
    send_message(&mut rt, "other ways?");
    pump_until(&mut rt, 20.0, "a second card", |rt| card(rt).is_some_and(|c| c != first));
    let second = card(&rt).unwrap();
    click(&mut rt, &format!("{second}:start"));
    pump_until(&mut rt, 20.0, "started", |rt| screen_text(rt).contains("Started as a fan-out") && has(rt, "fanout-card:f-001"));
    pump_until(&mut rt, 30.0, "two attempts", |rt| rt.state.view().is_some_and(|v| v.threads.len() == 2 && v.threads.iter().all(|t| t.fanout.as_deref() == Some("f-001") && t.turns == 1)));
    loom_app::bridge::shutdown(&mut rt.state);
}
