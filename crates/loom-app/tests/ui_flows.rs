//! L3 driven flows: the real app, headless, with a real hub and the fake CLI. These click and
//! type through the same views a person uses and assert on what is on screen and on disk.

mod common;
use common::*;
use loom_app::state::{Screen, SettingsTab};
use loom_core::model::{INSTRUCTIONS_LIMIT, ThreadState};
use rune::{Key, KeyEvent, Mods};
use serde_json::json;

#[test]
fn a_new_project_answers_a_question_and_the_reply_survives_a_restart() {
    let f = Fake::new("m2", json!([coord("2+2", "The answer is **4**.", json!([]))]));
    let mut rt = f.boot();
    pump_until(&mut rt, 5.0, "the CLI probe", |rt| rt.state.probed);
    assert!(!has(&rt, "banner-cli-missing"), "the fake CLI probes as installed and signed in");
    create_project(&mut rt, "Demo");
    assert!(has(&rt, "project:demo") && has(&rt, "conv-welcome"));
    send_message(&mut rt, "What is 2+2?");
    pump_until(&mut rt, 10.0, "the streamed reply", |rt| has(rt, "entry:2") && screen_text(rt).contains("The answer is"));
    assert!(screen_text(&rt).contains("What is 2+2?"));
    pump_until(&mut rt, 5.0, "idle", |rt| !rt.state.view().unwrap().busy);
    assert!(!has(&rt, "conv-stream"), "the live row is gone once the reply landed");
    loom_app::bridge::shutdown(&mut rt.state);
    drop(rt);

    // Quit and relaunch: the same conversation is there.
    let mut rt = f.boot();
    pump_until(&mut rt, 10.0, "the conversation after relaunch", |rt| has(rt, "entry:2") && screen_text(rt).contains("The answer is"));
    assert_eq!(rt.state.current.as_deref(), Some("demo"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn work_is_routed_to_a_thread_that_asks_permission_and_ends_ready_for_review() {
    let rules = json!([
        coord("flaky login", "Started **Fix flaky login**.", json!([{"type": "start_thread", "title": "Fix flaky login", "prompt": "do the work", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "do the work"}, "script": [
            {"text": "Looking at the test.", "delay_ms": 5},
            {"tool": "Bash", "input": {"command": "touch fix.txt", "description": "Create fix.txt"}, "ask_permission": true, "result": "ok"},
            {"fs": {"write": "fix.txt", "content": "ok\n"}},
            {"git_commit": "fix"},
            {"report": {"status": "done", "summary": "Fixed the flaky login test", "verify": "tests: 50 passed"}}
        ]},
        {"when": {"role": "thread", "contains": "one more thing"}, "script": [{"report": {"status": "done", "summary": "Did one more thing"}}]},
    ]);
    let f = Fake::new("m3", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "The flaky login test needs fixing");

    // A thread card appears in the conversation and the thread shows up in the Overview.
    pump_until(&mut rt, 20.0, "the thread card", |rt| has(rt, "thread-card:t-0001"));
    pump_until(&mut rt, 20.0, "waiting on you", |rt| inside(rt, "group:waiting_on_you", "thread:t-0001"));
    assert!(screen_text(&rt).contains("Started"));

    // Open the thread from its card: transcript, tool pill, permission card.
    click(&mut rt, "thread-card:t-0001");
    pump_until(&mut rt, 10.0, "the permission card", |rt| rt.elements().iter().any(|e| e.key.as_deref().is_some_and(|k| k.starts_with("perm:") && k.ends_with(":allow"))));
    assert!(has(&rt, "thread-back") && has(&rt, "thread-composer-input"));
    assert!(screen_text(&rt).contains("Bash wants permission") && screen_text(&rt).contains("touch fix.txt"));
    let allow = rt.elements().into_iter().filter_map(|e| e.key).find(|k| k.starts_with("perm:") && k.ends_with(":allow")).unwrap();
    click(&mut rt, &allow);

    // Allowed: the thread finishes and is ready for review, with its report in the transcript.
    pump_until(&mut rt, 20.0, "ready for review", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state == ThreadState::ReadyForReview));
    pump_until(&mut rt, 5.0, "the report", |rt| screen_text(rt).contains("Fixed the flaky login test"));
    assert!(screen_text(&rt).contains("Allowed once"));
    assert!(has(&rt, "thread-review"));

    // The thread's own composer goes straight to the thread.
    click(&mut rt, "thread-composer-input");
    type_text(&mut rt, "one more thing please");
    enter(&mut rt);
    pump_until(&mut rt, 20.0, "the direct follow-up", |rt| screen_text(rt).contains("Did one more thing"));
    assert!(!rt.state.view().unwrap().conv.iter().any(|e| e.text.contains("one more thing")), "it never entered the conversation");

    // Back to the list: it sits under Ready for review.
    click(&mut rt, "thread-back");
    pump_until(&mut rt, 5.0, "the group list", |rt| inside(rt, "group:ready_for_review", "thread:t-0001"));

    // Review shows the diff and offers the guarded merge.
    click(&mut rt, "thread:t-0001");
    pump_until(&mut rt, 5.0, "thread view", |rt| has(rt, "thread-review"));
    click(&mut rt, "thread-review");
    pump_until(&mut rt, 10.0, "the review page", |rt| rt.state.screen == Screen::Review && has(rt, "review-merge") && has(rt, "review-diff"));
    assert!(screen_text(&rt).contains("1 file changed"), "{}", text_under(&rt, "review-summary"));
    click(&mut rt, "review-merge");
    pump_until(&mut rt, 15.0, "merged", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state == ThreadState::Resolved));
    assert!(f.repo.join("fix.txt").exists(), "the work landed on the base branch locally");
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn suggestions_start_from_their_card() {
    let rules = json!([
        coord("where to start", "Two places to start.", json!([{"type": "suggest_threads", "items": [{"title": "First idea", "prompt": "idea one", "repo": null}, {"title": "Second idea", "prompt": "idea two", "repo": null}]}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "idea"}, "script": [{"report": {"status": "done", "summary": "Explored"}}]},
    ]);
    let f = Fake::new("suggest", rules);
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    send_message(&mut rt, "where to start?");
    pump_until(&mut rt, 10.0, "the suggestion card", |rt| has(rt, "suggest:3:start-all") && has(rt, "suggest:3:start:0"));
    assert!(rt.state.view().unwrap().threads.is_empty());
    click(&mut rt, "suggest:3:start-all");
    pump_until(&mut rt, 20.0, "both started and finished", |rt| rt.state.view().unwrap().threads.len() == 2 && rt.state.view().unwrap().threads.iter().all(|t| t.state == ThreadState::Idle));
    assert!(!has(&rt, "suggest:3:start-all"), "nothing left to start");
    // Both finished without changes: shown as Done (phase 4, R5.17).
    assert!(inside(&rt, "group:done", "thread:t-0001") && inside(&rt, "group:done", "thread:t-0002"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn instructions_past_the_limit_cannot_be_saved() {
    let f = Fake::new("settings", json!([]));
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    click(&mut rt, "settings-open");
    pump_until(&mut rt, 5.0, "settings", |rt| rt.state.screen == Screen::Settings && has(rt, "settings-instructions-input"));

    // Phase 4 (R5.18): no Save button; the field saves on Cmd+Enter and on blur.
    assert!(!has(&rt, "settings-instructions-save") && !has(&rt, "settings-instructions-discard"));
    reveal(&mut rt, "settings-instructions-input");
    click(&mut rt, "settings-instructions-input");
    type_text(&mut rt, "Use pnpm.");
    pump_until(&mut rt, 2.0, "counter", |rt| text_under(rt, "settings-instructions-count").contains("9 / 16000"));
    rt.key(KeyEvent { key: Key::Enter, mods: Mods { cmd: true, ..Mods::default() } });
    pump_until(&mut rt, 5.0, "saved", |rt| rt.state.view().unwrap().instructions == "Use pnpm.");
    pump_until(&mut rt, 2.0, "the Saved mark", |rt| has(rt, "settings-saved:settings-instructions-input"));
    assert_eq!(std::fs::read_to_string(f.home.join("projects/demo/instructions.md")).unwrap(), "Use pnpm.");

    // Past 16,000 characters the counter turns into an error and nothing is saved, on Cmd+Enter
    // or on leaving the field.
    rt.paste("x".repeat(INSTRUCTIONS_LIMIT));
    pump_until(&mut rt, 5.0, "over the limit", |rt| has(rt, "settings-instructions-over"));
    assert!(text_under(&rt, "settings-instructions-count").contains(&format!("{} / 16000", INSTRUCTIONS_LIMIT + 9)));
    rt.key(KeyEvent { key: Key::Enter, mods: Mods { cmd: true, ..Mods::default() } });
    rt.update(|_, tx| tx.blur());
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(std::fs::read_to_string(f.home.join("projects/demo/instructions.md")).unwrap(), "Use pnpm.", "the over-limit text was not saved");
    // Escape in the field restores the saved text (and stays on the page).
    click(&mut rt, "settings-instructions-input");
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    pump_until(&mut rt, 2.0, "restored", |rt| rt.state.instr_edit.text == "Use pnpm.");
    assert_eq!(rt.state.screen, Screen::Settings);

    // The other tabs render with their controls.
    for (tab, key) in [(SettingsTab::Memory, "settings-memory-enabled"), (SettingsTab::Environment, "settings-repo-add"), (SettingsTab::Usage, "settings-usage-row:total"), (SettingsTab::Advanced, "settings-pause")] {
        rt.update(move |s, _| s.settings_tab = tab);
        pump_until(&mut rt, 3.0, key, |rt| has(rt, key));
    }
    // Pause from Advanced shows the banner over the composer and disables sending.
    click(&mut rt, "settings-pause");
    pump_until(&mut rt, 5.0, "paused", |rt| rt.state.project().is_some_and(|p| p.status == loom_core::model::ProjectStatus::Paused));
    click(&mut rt, "settings-back");
    pump_until(&mut rt, 5.0, "the paused banner", |rt| has(rt, "banner-paused"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn a_file_is_added_to_the_library_through_the_picker_and_a_clash_asks_before_replacing() {
    let f = Fake::new("context", json!([]));
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    let spec = f.root.join("spec.md");
    std::fs::write(&spec, "version one").unwrap();

    // A project without threads opens with the rail hidden (R6.23): Context is one click away.
    open_rail(&mut rt);
    rt.update(|s, _| s.tab = loom_app::state::OverviewTab::Context);
    pump_until(&mut rt, 5.0, "the context tab", |rt| has(rt, "context-add") && has(rt, "context-empty"));
    click(&mut rt, "context-add");
    pump_until(&mut rt, 5.0, "the file picker", |rt| rt.file_dialog().is_some());
    rt.resolve_file_dialog_files(Some(vec![spec.clone()])).unwrap();
    pump_until(&mut rt, 10.0, "the library item", |rt| rt.state.view().unwrap().library.len() == 1);
    let id = rt.state.view().unwrap().library[0].id.clone();
    pump_until(&mut rt, 5.0, "its row", |rt| has(rt, &format!("context-item:{id}")));
    assert!(screen_text(&rt).contains("spec.md") && screen_text(&rt).contains("You"));
    assert!(rt.state.confirm.is_none(), "no clash, no prompt");

    // Adding the same name again asks first, and only Replace overwrites the copy.
    std::fs::write(&spec, "version two").unwrap();
    click(&mut rt, "context-add");
    pump_until(&mut rt, 5.0, "the file picker", |rt| rt.file_dialog().is_some());
    rt.resolve_file_dialog_files(Some(vec![spec.clone()])).unwrap();
    pump_until(&mut rt, 10.0, "the replace prompt", |rt| has(rt, "confirm-replace"));
    let lib = f.home.join("projects/demo/library/files/spec.md");
    assert_eq!(std::fs::read_to_string(&lib).unwrap(), "version one");
    click(&mut rt, "confirm-replace");
    pump_until(&mut rt, 10.0, "replaced", |_| std::fs::read_to_string(&lib).unwrap() == "version two");
    pump_until(&mut rt, 5.0, "prompt closed", |rt| rt.state.confirm.is_none());
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn every_control_on_the_live_main_screen_has_an_accessible_name() {
    let f = Fake::new("a11y", json!([coord("hello", "Hi.", json!([]))]));
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    send_message(&mut rt, "hello");
    pump_until(&mut rt, 10.0, "reply", |rt| has(rt, "entry:2"));
    // The send control says Send once the turn has ended (Queue while it runs).
    pump_until(&mut rt, 10.0, "the turn ends", |rt| !rt.state.view().unwrap().busy);
    click(&mut rt, "composer-input");
    type_text(&mut rt, "draft");
    pump_until(&mut rt, 5.0, "the send control", |rt| rt.accessibility_json().to_string().contains("Send"));
    // The whole main screen, the rail included (a project without threads opens with it hidden).
    open_rail(&mut rt);
    let tree = rt.accessibility_json().to_string();
    for name in ["New project", "Message", "Send", "Project settings", "Overview"] {
        assert!(tree.contains(name), "accessibility tree lacks {name:?}");
    }
    for e in rt.elements().iter().filter(|e| e.focusable && e.role == "button") {
        assert!(e.label.as_deref().is_some_and(|l| !l.is_empty()) || e.text.as_deref().is_some_and(|t| !t.is_empty()), "unnamed button at {}", e.path);
    }
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn the_dot_shows_when_a_thread_needs_you_and_the_overview_is_closed() {
    let rules = json!([
        coord("audit", "Started **Audit**.", json!([{"type": "start_thread", "title": "Audit", "prompt": "audit job", "repo": null, "kind": "research"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "audit job"}, "script": [{"report": {"status": "needs_input", "summary": "Collected strings", "question": "Which locales?"}}]},
    ]);
    let f = Fake::new("dot", rules);
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    // Closed by hand, so the first thread does not open it (R6.23).
    close_rail_by_hand(&mut rt);
    pump_until(&mut rt, 5.0, "overview closed", |rt| !rt.state.inspector.is_open());
    assert!(!has(&rt, "overview-dot"));
    send_message(&mut rt, "audit the copy");
    pump_until(&mut rt, 20.0, "the dot", |rt| has(rt, "overview-dot"));
    // Opening the Overview clears it and shows the thread waiting with its question.
    click(&mut rt, "overview-toggle");
    pump_until(&mut rt, 5.0, "dot cleared, thread listed", |rt| !has(rt, "overview-dot") && inside(rt, "group:waiting_on_you", "thread:t-0001"));
    assert!(screen_text(&rt).contains("Which locales?"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn files_dropped_on_the_context_tab_are_added_and_delete_asks_first() {
    let f = Fake::new("drop", json!([]));
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    let notes = f.root.join("notes.md");
    std::fs::write(&notes, "dropped").unwrap();
    // A project without threads opens with the rail hidden (R6.23): Context is one click away.
    open_rail(&mut rt);
    rt.update(|s, _| s.tab = loom_app::state::OverviewTab::Context);
    pump_until(&mut rt, 5.0, "the context tab", |rt| has(rt, "context-empty"));
    let at = rt.find("context-empty");
    rt.drop_files(vec![notes], at);
    pump_until(&mut rt, 10.0, "the dropped file in the library", |rt| rt.state.view().unwrap().library.iter().any(|i| i.path == "files/notes.md"));
    assert_eq!(std::fs::read_to_string(f.home.join("projects/demo/library/files/notes.md")).unwrap(), "dropped");

    // Delete lives in Settings > Advanced and asks before doing anything.
    click(&mut rt, "settings-open");
    rt.update(|s, _| s.settings_tab = SettingsTab::Advanced);
    pump_until(&mut rt, 5.0, "advanced settings", |rt| has(rt, "settings-delete"));
    click(&mut rt, "settings-delete");
    pump_until(&mut rt, 5.0, "the confirm dialog", |rt| has(rt, "confirm-delete") && has(rt, "confirm-cancel"));
    click(&mut rt, "confirm-cancel");
    pump_until(&mut rt, 5.0, "dialog closed", |rt| rt.state.confirm.is_none());
    assert!(f.home.join("projects/demo/project.json").exists(), "cancel deletes nothing");
    click(&mut rt, "settings-delete");
    pump_until(&mut rt, 5.0, "the confirm dialog again", |rt| has(rt, "confirm-delete"));
    click(&mut rt, "confirm-delete");
    pump_until(&mut rt, 10.0, "the project is gone", |rt| rt.state.projects.is_empty() && !f.home.join("projects/demo").exists());
    assert!(has(&rt, "empty-new"), "back to the empty state");
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn the_window_reopens_the_way_it_was_left() {
    let f = Fake::new("prefs", json!([]));
    let mut rt = f.boot();
    create_project(&mut rt, "Alpha");
    create_project(&mut rt, "Beta");
    pump_until(&mut rt, 5.0, "two projects", |rt| has(rt, "project:alpha") && has(rt, "project:beta"));
    click(&mut rt, "project:alpha");
    pump_until(&mut rt, 5.0, "alpha open", |rt| rt.state.current.as_deref() == Some("alpha"));
    // Alpha has no threads, so its rail is hidden but still the user's open rail (R6.23): the
    // user opens it and closes it by hand, and that is what is saved.
    close_rail_by_hand(&mut rt);
    // The layout is handed to the hub about a second later (not on every drag tick).
    pump_until(&mut rt, 10.0, "state.json written", |_| std::fs::read_to_string(f.home.join("state.json")).is_ok_and(|s| s.contains("\"last_project\": \"alpha\"") && s.contains("\"inspector_open\": false")));
    loom_app::bridge::shutdown(&mut rt.state);
    drop(rt);

    let mut rt = f.boot();
    pump_until(&mut rt, 10.0, "alpha reopened with the Overview closed", |rt| rt.state.current.as_deref() == Some("alpha") && !rt.state.inspector.is_open());
    assert!(has(&rt, "composer-input"));
    loom_app::bridge::shutdown(&mut rt.state);
}
