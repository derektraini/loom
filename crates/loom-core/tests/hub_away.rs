//! Hold-while-away and report batching: results wait while the person is away and come back as
//! one catch-up; while they are present, results batch behind threads still working, except a
//! thread that needs them.

mod common;
use common::*;
use loom_core::model::ThreadState::*;
use serde_json::json;
use std::time::Duration;

const REPORTS: &str = "<event type=\"thread_reports\">";
const CATCH_UP: &str = "<event type=\"catch_up\">";

fn report_prompts(h: &H) -> Vec<String> {
    h.coordinator_prompts().into_iter().filter(|p| p.contains(REPORTS) || p.contains(CATCH_UP)).collect()
}

#[test]
fn results_wait_while_away_and_come_back_as_one_catch_up() {
    let rules = json!([
        {"when": {"role": "coordinator", "event": "catch_up"}, "envelope": {"say": "Welcome back. Alpha is done; Beta has a question.", "actions": []}},
        coord("kick off", "Started two.", json!([start("Alpha", "do alpha"), start("Beta", "do beta")])),
        quiet_reports(),
        thread_rule("do alpha", json!([{"text": "working", "delay_ms": 1500}, {"report": {"status": "done", "summary": "alpha finished"}}])),
        thread_rule("do beta", json!([{"text": "working", "delay_ms": 1500}, {"report": {"status": "needs_input", "summary": "beta stuck", "question": "Which port?"}}])),
    ]);
    let mut h = H::with_presence("away-hold", rules, |_| {});
    h.send("kick off");
    h.wait("threads started", 15.0, |h| h.threads().len() == 2);
    // The person walks away while both threads work.
    h.away(31 * 60);
    h.wait("both finished", 20.0, |h| h.state("t-0001") == Some(Idle) && h.state("t-0002") == Some(WaitingOnYou));
    // Thread states still update at once; only the coordinator's messages are held.
    std::thread::sleep(Duration::from_millis(2_600));
    h.drain();
    assert!(report_prompts(&h).is_empty(), "nothing goes to the coordinator while the person is away");
    assert!(h.home.join("projects/demo/coordinator/pending_reports.json").exists(), "held results are on disk");

    h.back();
    h.wait("catch-up", 15.0, |h| h.conv_has("coordinator", "Welcome back"));
    let prompts = report_prompts(&h);
    assert_eq!(prompts.len(), 1, "one catch-up, not one message per thread: {prompts:?}");
    let p = &prompts[0];
    assert!(p.contains(CATCH_UP) && p.contains("away for 31m"), "{p}");
    assert!(p.contains("alpha finished") && p.contains("Which port?"), "{p}");
    assert!(!h.home.join("projects/demo/coordinator/pending_reports.json").exists());
}

#[test]
fn held_results_survive_a_restart() {
    let rules = json!([
        {"when": {"role": "coordinator", "event": "catch_up"}, "envelope": {"say": "Caught up.", "actions": []}},
        coord("kick off", "Started.", json!([start("Job", "do job")])),
        quiet_reports(),
        thread_rule("do job", json!([{"text": "working", "delay_ms": 1200}, {"report": {"status": "done", "summary": "job done"}}])),
    ]);
    let mut h = H::with_presence("away-restart", rules, |_| {});
    h.send("kick off");
    h.wait("thread started", 15.0, |h| h.threads().len() == 1);
    h.away(45 * 60);
    h.wait("thread done", 20.0, |h| h.state("t-0001") == Some(Idle));
    h.wait("held on disk", 5.0, |h| h.home.join("projects/demo/coordinator/pending_reports.json").exists());
    h.restart();
    h.back();
    h.wait("report after restart", 15.0, |h| report_prompts(h).iter().any(|p| p.contains("job done")));
}

#[test]
fn a_finished_thread_waits_for_the_others_still_working() {
    let rules = json!([
        coord("kick off", "Started two.", json!([start("Fast", "do fast"), start("Slow", "do slow")])),
        quiet_reports(),
        thread_rule("do fast", json!([{"report": {"status": "done", "summary": "fast finished"}}])),
        thread_rule("do slow", json!([{"text": "working", "delay_ms": 4000}, {"report": {"status": "done", "summary": "slow finished"}}])),
    ]);
    let mut h = H::with_presence("batch", rules, |_| {});
    h.send("kick off");
    h.wait("fast done", 15.0, |h| h.state("t-0001") == Some(Idle));
    h.wait("slow done", 20.0, |h| h.state("t-0002") == Some(Idle));
    h.wait("batched report", 10.0, |h| !report_prompts(h).is_empty());
    let prompts = report_prompts(&h);
    assert_eq!(prompts.len(), 1, "one report turn for both: {prompts:?}");
    assert!(prompts[0].contains("fast finished") && prompts[0].contains("slow finished"));
}

#[test]
fn a_thread_that_needs_the_person_is_not_held_behind_a_batch() {
    let rules = json!([
        coord("kick off", "Started two.", json!([start("Asker", "do ask"), start("Slow", "do slow")])),
        quiet_reports(),
        thread_rule("do ask", json!([{"report": {"status": "needs_input", "summary": "need a decision", "question": "Postgres or SQLite?"}}])),
        thread_rule("do slow", json!([{"text": "working", "delay_ms": 6000}, {"report": {"status": "done", "summary": "slow finished"}}])),
    ]);
    let mut h = H::with_presence("urgent", rules, |_| {});
    h.send("kick off");
    h.wait("question reported", 15.0, |h| report_prompts(h).iter().any(|p| p.contains("Postgres or SQLite?")));
    assert_eq!(h.state("t-0002"), Some(Working), "the question went through while the other thread still worked");
}

#[test]
fn without_a_probe_nothing_is_ever_held() {
    let rules = json!([
        coord("kick off", "Started.", json!([start("Job", "do job")])),
        quiet_reports(),
        thread_rule("do job", json!([{"report": {"status": "done", "summary": "job done"}}])),
    ]);
    let mut h = H::new("no-probe", rules);
    h.send("kick off");
    h.wait("thread started", 15.0, |h| h.threads().len() == 1);
    h.advance(3 * 3600);
    h.wait("report", 15.0, |h| report_prompts(h).iter().any(|p| p.contains(REPORTS) && p.contains("job done")));
}
