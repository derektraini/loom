//! Driven UI test for the thread command log card: filtering by level, pausing a live stream with
//! buffered lines, resuming, and folding/re-opening the card.

mod common;
use common::*;
use loom_app::scenes;
use rune::{App, Env, Runtime};

fn boot_scene(name: &str) -> Runtime<loom_app::state::UiState> {
    boot_scene_at(name, loom_app::SIZE)
}

#[cfg(test)]
fn boot_scene_at(name: &str, size: (f32, f32)) -> Runtime<loom_app::state::UiState> {
    let setup = scenes::SCENES
        .iter()
        .find(|(n, _)| *n == name)
        .unwrap_or_else(|| panic!("scene {name} exists"))
        .1;
    let mut rt = App::new(loom_app::spec())
        .chrome(loom_app::chrome())
        .init(move || {
            let mut s = loom_app::bridge::initial_state(loom_app::bridge::Boot { home: None, providers: None, hub: false });
            setup(&mut s);
            s
        })
        .headless_runtime(size, Env::new(true, 2.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn assert_log_filters(rt: &mut Runtime<loom_app::state::UiState>) {
    click(rt, "log:4:filter:error");
    rt.frame(1.0 / 60.0);
    assert!(!has(rt, "log:4:row:1"), "info row hidden under Error filter");
    assert!(has(rt, "log:4:row:2") && has(rt, "log:4:row:8") && has(rt, "log:4:row:14"));

    click(rt, "log:4:filter:warn");
    rt.frame(1.0 / 60.0);
    assert!(!has(rt, "log:4:row:2"));
    assert!(has(rt, "log:4:row:5") && has(rt, "log:4:row:9") && has(rt, "log:4:row:12"));

    click(rt, "log:4:filter:all");
    rt.frame(1.0 / 60.0);
    assert!(has(rt, "log:4:row:1"));
}

#[test]
fn log_card_filters_pauses_buffers_resumes_and_hides() {
    let mut rt = boot_scene("thread-log-card");
    assert!(has(&rt, "log:4"), "running command log card opens automatically");
    assert_eq!(text_under(&rt, "log:4:source"), "tail -f /var/log/worker.log");
    assert!(inside(&rt, "log:4:head", "log:4:source") && !inside(&rt, "log:4:foot", "log:4:source"));
    assert_eq!(text_under(&rt, "log:4:meta"), "Bash · running");
    assert!(has(&rt, "log:4:filters") && text_under(&rt, "log:4:status") == "Streaming · 14 lines");
    assert!(has(&rt, "log:4:row:1") && has(&rt, "log:4:row:2") && has(&rt, "log:4:row:14"));

    assert_log_filters(&mut rt);

    click(&mut rt, "log:4:pause");
    rt.frame(1.0 / 60.0);
    assert_eq!(text_under(&rt, "log:4:status"), "Paused · 14 lines");
    assert_eq!(text_under(&rt, "log:4:pause"), "Resume");

    rt.update(|s, _| {
        s.view_mut().unwrap().transcripts.get_mut("t-0001").unwrap().last_mut().unwrap().body.text_mut().unwrap()
            .push_str("18:23:16 info worker ready · pid=4091\n18:23:17 warn cache miss · key=session-9\n");
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(text_under(&rt, "log:4:status"), "Paused · 14 lines · 2 new");
    assert_eq!(text_under(&rt, "log:4:pause"), "Resume · 2 new");
    assert!(!has(&rt, "log:4:row:15") && !has(&rt, "log:4:row:16"));

    click(&mut rt, "log:4:pause");
    rt.frame(1.0 / 60.0);
    assert_eq!(text_under(&rt, "log:4:status"), "Streaming · 16 lines");
    assert_eq!(text_under(&rt, "log:4:pause"), "Pause");
    assert!(has(&rt, "log:4:row:15") && has(&rt, "log:4:row:16"));

    click(&mut rt, "log:4:hide");
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "log:4"), "Hide output folds the card");
    click(&mut rt, "run:3");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "item:4"));
    click(&mut rt, "item:4");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "log:4"), "clicking the Bash tool row re-opens the log card");
}

/// A short failed command: the shell's closing "Command exited with code N" is not a row but the
/// header's "exit N"; a plain line claims no level; three lines get no filter bar.
#[test]
fn a_short_failed_log_names_its_exit_in_the_header() {
    let rt = boot_scene("thread-tool-runs");
    assert!(has(&rt, "log:13"), "a failed command's card opens under its folded run");
    assert_eq!(text_under(&rt, "log:13:meta"), "Bash · failed · exit 101");
    assert_eq!(text_under(&rt, "log:13:source"), "cargo test -p loom-app dither");
    assert_eq!(text_under(&rt, "log:13:status"), "3 lines", "the exit line is not counted");
    assert!(has(&rt, "log:13:row:1") && has(&rt, "log:13:row:3"));
    assert!(!has(&rt, "log:13:row:4"), "the exit line is not a row");
    assert!(!has(&rt, "log:13:filters"), "three lines have nothing to filter");
    let plain = text_under(&rt, "log:13:row:1");
    assert!(plain.contains("running 12 tests") && !plain.contains("info"), "a plain line claims no level: {plain:?}");
    assert!(text_under(&rt, "log:13:row:2").contains("error"), "a FAILED test line is an error");
}

/// Both streaming and completed log cards stay aligned to the 760 pt column on wide windows even
/// when long compiler/worktree lines overflow 760 pt, and `agent-cli` `line=...` rows render
/// verbatim without middot separators between words.
#[test]
fn streaming_and_completed_log_cards_stay_at_760_pt_and_keep_agent_cli_lines_verbatim() {
    use loom_app::theme::COLUMN;
    let mut rt = boot_scene_at("thread-log-card", (2560.0, 1440.0));

    let long_output = "\
line=test checks::tests::pr_section_renders_states_and_evidence_and_is_none_when_empty ... ok
line=test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 354 filtered out; finished in 0.00s
line=   Compiling loom-fakeagent v0.6.0 (/Users/you/Library/Application Support/Loom Dev/worktrees/loom/loom/t-0111-safeguards-s4-thread-board/crates/loom-fakeagent)
";
    rt.update(|s, _| {
        let t = s.view_mut().unwrap().transcripts.get_mut("t-0001").unwrap().last_mut().unwrap();
        *t.body.text_mut().unwrap() = long_output.into();
    });
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(1.0 / 60.0);

    let col = rt.elements().into_iter().find(|e| !e.exiting && e.key.as_deref() == Some("thread-composer")).expect("composer").rect;
    let streaming_log = rt.elements().into_iter().find(|e| !e.exiting && e.key.as_deref() == Some("log:4")).expect("streaming log card").rect;
    assert!(
        (streaming_log[0] - col[0]).abs() < 0.5 && (streaming_log[2] - col[2]).abs() < 0.5 && (streaming_log[2] - COLUMN).abs() < 0.5,
        "streaming log card must stay aligned to {COLUMN} pt column: log={streaming_log:?} col={col:?}"
    );

    let row2 = text_under(&rt, "log:4:row:2");
    assert!(row2.starts_with("line=test result: ok. 13 passed;"), "expected verbatim agent-cli line, got: {row2:?}");
    assert!(!row2.contains(" · "), "agent-cli line must not split words with middots: {row2:?}");

    // Mark the command completed (error so the card stays open by default) and verify width stays 760 pt.
    rt.update(|s, _| {
        let t = s.view_mut().unwrap().transcripts.get_mut("t-0001").unwrap().last_mut().unwrap();
        if let loom_core::model::Item::Tool(c) = &mut t.body {
            c.status = loom_core::model::ToolStatus::Error;
            c.text.push_str("Command exited with code 1\n");
        }
    });
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(1.0 / 60.0);

    let completed_log = rt.elements().into_iter().find(|e| !e.exiting && e.key.as_deref() == Some("log:4")).expect("completed log card").rect;
    assert!(
        (completed_log[0] - col[0]).abs() < 0.5 && (completed_log[2] - col[2]).abs() < 0.5 && (completed_log[2] - COLUMN).abs() < 0.5,
        "completed log card must stay aligned to {COLUMN} pt column: log={completed_log:?} col={col:?}"
    );
}
