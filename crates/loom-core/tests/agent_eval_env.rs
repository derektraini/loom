//! `evals/agent-failures` replays agent failures with the prompts Loom really sends. This keeps
//! its copies equal to them. After a prompt change, run it once with `LOOM_BLESS=1`.

mod common;
use common::*;
use loom_core::coordinator::prompt;
use loom_core::model::StateKind::*;
use serde_json::json;
use std::path::PathBuf;

fn check(name: &str, text: &str) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../evals/agent-failures/env").join(name);
    if std::env::var_os("LOOM_BLESS").is_some() {
        assert!(std::fs::write(&path, text).is_ok(), "cannot write {}", path.display());
    }
    let kept = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(kept == text, "{} is out of date. Run this test once with LOOM_BLESS=1.", path.display());
}

#[test]
fn the_eval_runs_the_brief_a_worker_gets() {
    let rules = json!([
        coord("tidy", "Started.", json!([start("Tidy the docs", "tidy the docs")])),
        quiet_reports(),
        thread_rule("tidy the docs", work_script("a.txt", "Tidied")),
    ]);
    let mut h = H::new("evalenv", rules);
    h.send("tidy please");
    h.wait("done", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let brief = std::fs::read_to_string(h.store.thread_dir("demo", "t-0001").join("brief.md")).unwrap();
    let thread = h.thread("t-0001").unwrap();
    let outbox = h.store.ensure_outbox("demo", "t-0001");
    let brief = brief
        .replace(&outbox.display().to_string(), "{{OUTBOX}}")
        .replace(&thread.cwd, "{{WORKTREE}}")
        .replace(&h.home.display().to_string(), "{{LOOM_HOME}}");
    check("worker-brief.md", &brief);
}

#[test]
fn the_eval_runs_the_coordinators_system_prompt() {
    check("coordinator.md", prompt::SYSTEM);
}
