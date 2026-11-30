//! Phase 3 lane B (Q4) driven flows: the real app, headless, with a real hub and the fake CLI.
//! The prompt picker on both composers, prompt management in the picker and in Settings, the
//! todo list in the Context tab, the Review page's merge guard, "Make todo" on a diff comment,
//! and the coordinator's suggested todos.

mod common;
use common::*;
use loom_app::state::{OverviewTab, Screen, SettingsTab, UiState};
use loom_core::hub::Command;
use loom_core::model::ThreadState;
use loom_core::prompts::Prompt;
use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::json;

fn key(rt: &mut Runtime<UiState>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    rt.frame(1.0 / 60.0);
}

fn cmd_p(rt: &mut Runtime<UiState>) {
    key(rt, Key::Command('p'), Mods { cmd: true, ..Mods::default() });
}

fn calls(f: &Fake) -> Vec<serde_json::Value> {
    loom_fakeagent::invocations(&f.log)
}

/// Every byte the app has handed the fake CLI (prompts, stdin lines).
fn everything_sent(f: &Fake) -> String {
    calls(f).iter().map(|c| c.to_string()).collect::<Vec<_>>().join("\n")
}

fn save_prompt(rt: &mut Runtime<UiState>, global: bool, name: &str, description: &str, body: &str) {
    let slug = if global { None } else { rt.state.current.clone() };
    rt.state.send(Command::SavePrompt { slug, prompt: Prompt { id: String::new(), name: name.into(), body: body.into(), description: description.into() } });
}

fn picker_items(rt: &Runtime<UiState>) -> Vec<String> {
    rt.elements().into_iter().filter_map(|e| e.key).filter(|k| k.starts_with("picker-item:")).collect()
}

fn opacity(rt: &Runtime<UiState>, key: &str) -> f32 {
    rt.presented(key).map(|(_, o)| o).unwrap_or(0.0)
}

fn build_rules() -> serde_json::Value {
    json!([
        coord("build", "Started **Build it**.", json!([{"type": "start_thread", "title": "Build it", "prompt": "turn one", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "turn one"}, "script": [{"fs": {"write": "a.txt", "content": "one\ntwo\nthree\n"}}, {"git_commit": "one"}, {"report": {"status": "done", "summary": "Did turn one"}}]},
    ])
}

const CHANGELOG: &str = "Write a changelog entry for this change, one line, past tense.";
const TESTS: &str = "Before changing code, write a failing test that shows the problem.";
const EXPLAIN: &str = "Explain the failing test in two sentences.";

#[test]
fn the_picker_opens_by_button_and_keyboard_from_both_composers_and_inserts_without_sending() {
    let f = Fake::new("q4-picker", build_rules());
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    // A thread to have a second composer.
    send_message(&mut rt, "Please build it");
    pump_until(&mut rt, 20.0, "the thread", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state == ThreadState::ReadyForReview));
    save_prompt(&mut rt, false, "Changelog entry", "One line for CHANGELOG.md", CHANGELOG);
    save_prompt(&mut rt, true, "Write tests first", "Red, green, refactor", TESTS);
    save_prompt(&mut rt, true, "Explain the failure", "", EXPLAIN);
    pump_until(&mut rt, 5.0, "the prompts", |rt| rt.state.prompts_global.len() == 2 && rt.state.view().is_some_and(|v| v.prompts.len() == 1));
    let sent_before = calls(&f).len();
    let conv_before = rt.state.view().unwrap().conv.len();

    // Coordinator composer, by the button: it animates in with the popover token.
    assert!(!has(&rt, "picker"));
    click(&mut rt, "composer-library");
    assert!(has(&rt, "picker") && has(&rt, "picker-search"));
    assert!(opacity(&rt, "picker") < 0.99, "the button opens it with an entrance");
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(opacity(&rt, "picker") > 0.99);
    assert_eq!(rt.state.picker.as_ref().map(|p| (p.target, p.instant)), Some((loom_app::view::prompts::Target::Coordinator, false)));
    // Project prompts first, then global ones by name.
    assert_eq!(picker_items(&rt), ["picker-item:pr-001", "picker-item:g-002", "picker-item:g-001"]);
    assert!(inside(&rt, "picker-item:pr-001", "picker-edit:pr-001") || has(&rt, "picker-edit:pr-001"));

    // Fuzzy filtering: "chlog" finds only the changelog prompt; "tst" two of them.
    type_text(&mut rt, "chlog");
    assert_eq!(picker_items(&rt), ["picker-item:pr-001"]);
    rt.update(|s, _| s.picker_query = rune::TextEdit::new(""));
    rt.frame(1.0 / 60.0);
    type_text(&mut rt, "wrt tst");
    assert_eq!(picker_items(&rt), ["picker-item:g-001"], "every word has to match");
    rt.update(|s, _| s.picker_query = rune::TextEdit::new(""));
    rt.frame(1.0 / 60.0);
    type_text(&mut rt, "kubernetes");
    assert!(picker_items(&rt).is_empty() && has(&rt, "picker-empty"));
    assert!(text_under(&rt, "picker-empty").contains("No prompts match"));

    // Escape closes it; the composer keeps its draft.
    key(&mut rt, Key::Escape, Mods::default());
    assert!(!has(&rt, "picker") && rt.state.picker.is_none());

    // From the keyboard (Cmd+P in the composer): it appears at once, with no animation.
    click(&mut rt, "composer-input");
    type_text(&mut rt, "Next: ");
    cmd_p(&mut rt);
    assert!(has(&rt, "picker"), "Cmd+P opens the picker");
    assert!(opacity(&rt, "picker") > 0.99, "keyboard-opened: no entrance animation");
    assert_eq!(rt.state.picker.as_ref().map(|p| p.instant), Some(true));
    // Arrow keys move the highlight (wrapping), Enter inserts the highlighted prompt.
    key(&mut rt, Key::Down, Mods::default());
    key(&mut rt, Key::Down, Mods::default());
    key(&mut rt, Key::Down, Mods::default());
    key(&mut rt, Key::Up, Mods::default());
    assert_eq!(rt.state.picker.as_ref().map(|p| p.sel), Some(2));
    enter(&mut rt);
    assert!(rt.state.picker.is_none(), "choosing closes the picker");
    assert_eq!(rt.state.draft.text, format!("Next: {TESTS}"), "inserted at the caret of the composer it came from");
    assert_eq!(rt.state.thread_draft.text, "", "not into the other composer");

    // Thread composer, by the button; choose with a click.
    click(&mut rt, "thread-card:t-0001");
    pump_until(&mut rt, 5.0, "the thread", |rt| has(rt, "thread-composer-library"));
    click(&mut rt, "thread-composer-library");
    assert_eq!(rt.state.picker.as_ref().map(|p| p.target), Some(loom_app::view::prompts::Target::Thread));
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    click(&mut rt, "picker-item:pr-001");
    assert!(rt.state.picker.is_none());
    assert_eq!(rt.state.thread_draft.text, CHANGELOG);
    assert_eq!(rt.state.draft.text, format!("Next: {TESTS}"), "the coordinator draft is untouched");

    // Thread composer, from the keyboard.
    click(&mut rt, "thread-composer-input");
    // The click lands mid-text since the panel widened (R6.22): put the caret at the end first.
    key(&mut rt, Key::End, Mods { cmd: true, ..Mods::default() });
    type_text(&mut rt, " Then: ");
    cmd_p(&mut rt);
    assert_eq!(rt.state.picker.as_ref().map(|p| (p.target, p.instant)), Some((loom_app::view::prompts::Target::Thread, true)));
    assert!(opacity(&rt, "picker") > 0.99);
    type_text(&mut rt, "explain");
    enter(&mut rt);
    assert_eq!(rt.state.thread_draft.text, format!("{CHANGELOG} Then: {EXPLAIN}"));

    // Nothing was sent: no new CLI call, no message in the conversation or the thread.
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(calls(&f).len(), sent_before, "the fake CLI received nothing");
    let all = everything_sent(&f);
    for body in [CHANGELOG, TESTS, EXPLAIN] {
        assert!(!all.contains(body), "{body:?} reached the CLI");
    }
    assert_eq!(rt.state.view().unwrap().conv.len(), conv_before);
    assert!(!rt.state.view().unwrap().transcripts.get("t-0001").unwrap().iter().any(|i| i.kind == "user" && i.text.contains("changelog")));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn prompts_are_added_edited_and_deleted_in_the_picker_and_in_settings() {
    let f = Fake::new("q4-manage", json!([]));
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);

    // In the picker: add.
    click(&mut rt, "composer-library");
    assert!(has(&rt, "picker-empty") && text_under(&rt, "picker-empty").contains("No saved prompts yet"));
    click(&mut rt, "picker-new");
    pump_until(&mut rt, 5.0, "the form", |rt| has(rt, "prompt-form-name"));
    click(&mut rt, "prompt-form-name");
    type_text(&mut rt, "Review the spec");
    click(&mut rt, "prompt-form-desc");
    type_text(&mut rt, "Compare with cart-spec.md");
    click(&mut rt, "prompt-form-body");
    type_text(&mut rt, "List every difference from the spec.");
    click(&mut rt, "prompt-form-save");
    let home = f.home.clone();
    pump_until(&mut rt, 5.0, "saved to the project", |rt| rt.state.view().is_some_and(|v| v.prompts.len() == 1) && !has(rt, "prompt-form"));
    let disk: Vec<Prompt> = loom_core::store::read_json(&home.join("projects/demo/prompts.json")).unwrap();
    assert_eq!((disk[0].id.as_str(), disk[0].name.as_str(), disk[0].description.as_str(), disk[0].body.as_str()), ("pr-001", "Review the spec", "Compare with cart-spec.md", "List every difference from the spec."));
    assert_eq!(picker_items(&rt), ["picker-item:pr-001"]);

    // In the picker: edit (and move it to every project).
    click(&mut rt, "picker-edit:pr-001");
    pump_until(&mut rt, 5.0, "the edit form", |rt| has(rt, "prompt-form-name") && rt.state.prompt_form.id == "pr-001");
    rt.update(|s, _| s.prompt_form.name = rune::TextEdit::new("Review against the spec"));
    rt.frame(1.0 / 60.0);
    rt.update(|s, _| s.prompt_form.global = true);
    rt.frame(1.0 / 60.0);
    click(&mut rt, "prompt-form-save");
    pump_until(&mut rt, 5.0, "moved to the global library", |rt| rt.state.prompts_global.len() == 1 && rt.state.view().is_some_and(|v| v.prompts.is_empty()));
    assert_eq!(rt.state.prompts_global[0].name, "Review against the spec");
    assert!(loom_core::store::read_json::<Vec<Prompt>>(&home.join("prompts.json")).unwrap()[0].name == "Review against the spec");

    // In the picker: delete.
    pump_until(&mut rt, 5.0, "the row", |rt| has(rt, "picker-delete:g-001"));
    click(&mut rt, "picker-delete:g-001");
    pump_until(&mut rt, 5.0, "deleted", |rt| rt.state.prompts_global.is_empty());
    key(&mut rt, Key::Escape, Mods::default());

    // In Settings > Prompts: add, edit, delete.
    key(&mut rt, Key::Command(','), Mods { cmd: true, ..Mods::default() });
    assert_eq!(rt.state.screen, Screen::Settings);
    rt.update(|s, _| s.settings_tab = SettingsTab::Prompts);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "settings-prompts") && has(&rt, "settings-prompt-new"));
    click(&mut rt, "settings-prompt-new");
    pump_until(&mut rt, 5.0, "the settings form", |rt| has(rt, "prompt-form-name"));
    click(&mut rt, "prompt-form-name");
    type_text(&mut rt, "Run the cart tests");
    click(&mut rt, "prompt-form-body");
    type_text(&mut rt, "pnpm vitest run cart");
    click(&mut rt, "prompt-form-save");
    pump_until(&mut rt, 5.0, "added in settings", |rt| has(rt, "settings-prompt:pr-001"));
    assert!(text_under(&rt, "settings-prompts-project").contains("Run the cart tests"));
    click(&mut rt, "settings-prompt-edit:pr-001");
    pump_until(&mut rt, 5.0, "the edit form", |rt| rt.state.prompt_form.id == "pr-001" && has(rt, "prompt-form-body"));
    click(&mut rt, "prompt-form-body");
    type_text(&mut rt, " --repeat 20");
    click(&mut rt, "prompt-form-save");
    pump_until(&mut rt, 5.0, "edited in settings", |rt| rt.state.view().is_some_and(|v| v.prompts.first().is_some_and(|p| p.body.ends_with("--repeat 20"))));
    click(&mut rt, "settings-prompt-delete:pr-001");
    pump_until(&mut rt, 5.0, "deleted in settings", |rt| rt.state.view().is_some_and(|v| v.prompts.is_empty()) && !has(rt, "settings-prompt:pr-001"));
    assert!(calls(&f).is_empty(), "managing prompts sends nothing");
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn the_context_tab_lists_todos_and_the_review_page_refuses_the_merge_until_the_blocker_is_checked() {
    let f = Fake::new("q4-guard-ui", build_rules());
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "Please build it");
    pump_until(&mut rt, 20.0, "ready", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state == ThreadState::ReadyForReview));

    // The Context tab: add a blocking todo and a plain one by hand.
    rt.update(|s, _| {
        s.inspector.set_open(true);
        s.tab = OverviewTab::Context;
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "todos") && has(&rt, "todos-empty"));
    click(&mut rt, "todo-input");
    type_text(&mut rt, "Add a regression test");
    click(&mut rt, "todo-blocks");
    click(&mut rt, "todo-add");
    pump_until(&mut rt, 5.0, "the first todo", |rt| has(rt, "todo:1"));
    click(&mut rt, "todo-input");
    type_text(&mut rt, "Update the changelog");
    enter(&mut rt);
    pump_until(&mut rt, 5.0, "the second todo", |rt| has(rt, "todo:2"));
    assert_eq!(text_under(&rt, "todos-count"), "2 open · 1 blocks merge");
    assert!(text_under(&rt, "todo:1:blocks").contains("Blocks merge") && text_under(&rt, "todo:2:blocks").contains("Doesn't block"));
    assert!(inside(&rt, "context", "todo-list"), "the todos live in the Context tab");

    // Review: the merge is refused, the blocker named, its checkbox right there.
    rt.update(|s, _| s.tab = OverviewTab::Threads);
    click(&mut rt, "thread-card:t-0001");
    pump_until(&mut rt, 5.0, "the thread", |rt| has(rt, "thread-review"));
    click(&mut rt, "thread-review");
    pump_until(&mut rt, 10.0, "the review page", |rt| has(rt, "review-merge") && has(rt, "review-diff"));
    assert!(has(&rt, "review-todo-blockers"));
    // The banner's sentence gives the count; the blocker is named once, by its row below.
    assert_eq!(text_under(&rt, "review-todo-refusal"), "Merge refused: 1 blocking todo is unchecked. Check it off to merge.");
    assert_eq!(text_under(&rt, "review-todo-blockers").matches("Add a regression test").count(), 1, "{}", text_under(&rt, "review-todo-blockers"));
    assert!(has(&rt, "review-todo:1:done") && !has(&rt, "review-todo:2"), "only the blocker is listed");
    let merge_disabled = |rt: &Runtime<UiState>| rt.elements().iter().any(|e| e.key.as_deref() == Some("review-merge") && !e.focusable);
    assert!(merge_disabled(&rt), "the Merge button is held");
    let base_before = git(&f.repo, &["rev-parse", "main"]);
    // Pressing it anyway does nothing; and the hub refuses a Merge command on its own.
    click(&mut rt, "review-merge");
    rt.state.send(Command::Merge { slug: "demo".into(), tid: "t-0001".into() });
    pump_until(&mut rt, 5.0, "the hub's refusal", |rt| rt.state.toasts.iter().any(|t| t.text.starts_with("Merge refused") && t.text.contains("\"Add a regression test\"")));
    assert_eq!(git(&f.repo, &["rev-parse", "main"]), base_before, "base untouched");
    assert_eq!(rt.state.thread("t-0001").unwrap().state, ThreadState::ReadyForReview);

    // Check the last blocker off right there: the same Merge button comes alive and merges.
    click(&mut rt, "review-todo:1:done");
    pump_until(&mut rt, 5.0, "unblocked", |rt| !has(rt, "review-todo-blockers") && !merge_disabled(rt));
    assert_eq!(rt.state.screen, Screen::Review, "without leaving the page");
    click(&mut rt, "review-merge");
    pump_until(&mut rt, 15.0, "merged", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state == ThreadState::Resolved));
    assert!(f.repo.join("a.txt").exists());
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn make_todo_on_a_diff_comment_moves_it_to_the_todo_list_with_its_reference() {
    let f = Fake::new("q4-maketodo", build_rules());
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "Please build it");
    pump_until(&mut rt, 20.0, "ready", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state == ThreadState::ReadyForReview));
    rt.state.send(Command::AddComment { slug: "demo".into(), tid: "t-0001".into(), path: "a.txt".into(), side: "new".into(), line: 2, end_line: 3, line_text: "two".into(), text: "Explain why two comes after one.".into() });
    click(&mut rt, "thread-card:t-0001");
    pump_until(&mut rt, 5.0, "the thread", |rt| has(rt, "thread-review"));
    click(&mut rt, "thread-review");
    pump_until(&mut rt, 10.0, "the comment", |rt| has(rt, "comment:1:todo"));
    click(&mut rt, "comment:1:todo");
    pump_until(&mut rt, 5.0, "the comment became a todo", |rt| !has(rt, "comment:1") && rt.state.view().is_some_and(|v| v.todos.len() == 1));
    assert!(rt.state.toasts.iter().any(|t| t.text == "The comment on a.txt:2-3 is now a todo."));
    let todo = rt.state.view().unwrap().todos[0].clone();
    assert_eq!(todo.text, "Explain why two comes after one.");
    assert_eq!(todo.source.as_ref().unwrap().reference(), "a.txt:2-3");
    // It shows in the Context tab with its reference, and can be flagged to block the merge.
    key(&mut rt, Key::Escape, Mods::default());
    rt.update(|s, _| {
        s.open_thread = None;
        s.inspector.set_open(true);
        s.tab = OverviewTab::Context;
    });
    rt.frame(1.0 / 60.0);
    pump_until(&mut rt, 5.0, "the todo row", |rt| has(rt, "todo:1:ref"));
    assert_eq!(text_under(&rt, "todo:1:ref"), "a.txt:2-3 · t-0001");
    click(&mut rt, "todo:1:blocks");
    pump_until(&mut rt, 5.0, "flagged", |rt| rt.state.view().is_some_and(|v| v.todos[0].blocks_merge));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn the_coordinators_suggested_todos_are_a_card_and_become_todos_only_when_accepted() {
    let rules = json!([
        coord("before merging", "Here is what I would check.", json!([{"type": "suggest_todos", "todos": [
            {"text": "Add a regression test", "blocks_merge": true},
            {"text": "Update the changelog"},
            {"text": "Ask design about the empty state"}
        ]}])),
    ]);
    let f = Fake::new("q4-suggest-ui", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "What should we do before merging?");
    pump_until(&mut rt, 20.0, "the card", |rt| rt.state.view().is_some_and(|v| v.conv.iter().any(|e| e.kind == "todo_suggestions")));
    let n = rt.state.view().unwrap().conv.iter().find(|e| e.kind == "todo_suggestions").unwrap().n;
    pump_until(&mut rt, 5.0, "the card on screen", |rt| has(rt, &format!("todosug:{n}:accept:0")));
    assert!(text_under(&rt, &format!("entry:{n}")).contains("Suggested todos"));
    assert!(text_under(&rt, &format!("todosug:{n}:item:0")).contains("Blocks merge"));
    assert!(rt.state.view().unwrap().todos.is_empty(), "nothing exists before accepting");

    click(&mut rt, &format!("todosug:{n}:accept:1"));
    pump_until(&mut rt, 5.0, "one accepted", |rt| rt.state.view().is_some_and(|v| v.todos.len() == 1));
    assert_eq!(rt.state.view().unwrap().todos[0].text, "Update the changelog");
    pump_until(&mut rt, 5.0, "marked added", |rt| text_under(rt, &format!("todosug:{n}:item:1")).contains("Added"));
    click(&mut rt, &format!("todosug:{n}:dismiss"));
    pump_until(&mut rt, 5.0, "dismissed", |rt| rt.state.view().is_some_and(|v| v.conv.iter().any(|e| e.n == n && e.status == "dismissed")));
    assert!(!has(&rt, &format!("todosug:{n}:accept:0")), "a dismissed card offers nothing");
    std::thread::sleep(std::time::Duration::from_millis(100));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.view().unwrap().todos.len(), 1, "only the accepted item became a todo");
    loom_app::bridge::shutdown(&mut rt.state);
}

// ---- Q5: project icons and the notification path -------------------------------------------

/// The drawn icon under `ancestor`, by its name (the canvas is labelled, hidden from AT).
fn icon_under(rt: &Runtime<UiState>, ancestor: &str) -> Option<String> {
    let els = rt.elements();
    let a = els.iter().find(|e| e.key.as_deref() == Some(ancestor))?;
    let prefix = a.path.clone();
    els.iter().filter(|e| e.path.starts_with(&prefix)).filter_map(|e| e.label.clone()).find(|l| l.starts_with("Letter-mark, ") || l.starts_with("Dither tile, "))
}

fn open_settings(rt: &mut Runtime<UiState>) {
    click(rt, "settings-open");
    pump_until(rt, 5.0, "settings", |rt| rt.state.screen == Screen::Settings && has(rt, "settings-icon"));
}

#[test]
fn the_icon_picker_sets_a_project_icon_shown_in_the_sidebar_and_overview_and_kept_across_a_relaunch() {
    let f = Fake::new("q5-icons", json!([]));
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    // Never chosen: the default letter-mark for its own name, in the sidebar row and the Overview.
    assert_eq!(rt.state.project().unwrap().icon, "");
    assert_eq!(icon_under(&rt, "project-icon:demo").as_deref(), Some("Letter-mark, indigo"));
    assert!(inside(&rt, "project:demo", "project-icon:demo"), "the icon sits in the project's own row");
    assert_eq!(icon_under(&rt, "overview-icon").as_deref(), Some("Letter-mark, indigo"));
    let row_h = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("project:demo")).unwrap().rect[3];

    open_settings(&mut rt);
    // Every built-in icon is offered, with a spoken name, the current one checked.
    for i in loom_core::icons::ICONS {
        let e = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(&format!("settings-icon:{}", i.id))).unwrap_or_else(|| panic!("no choice for {}", i.id));
        assert_eq!(e.label.as_deref(), Some(i.name));
        assert_eq!(e.role, "radio");
    }
    assert!(text_under(&rt, "settings-icon-current").contains("Letter-mark, indigo"));

    // A colored letter-mark.
    click(&mut rt, "settings-icon:letter-teal");
    pump_until(&mut rt, 5.0, "teal stored", |rt| rt.state.project().is_some_and(|p| p.icon == "letter-teal") && f.home.join("projects/demo/project.json").exists() && std::fs::read_to_string(f.home.join("projects/demo/project.json")).unwrap().contains("\"letter-teal\""));
    assert!(text_under(&rt, "settings-icon-current").contains("Letter-mark, teal"));
    // Settings is a full-window page: go back to see the sidebar and the Overview, then return.
    click(&mut rt, "settings-back");
    pump_until(&mut rt, 5.0, "main screen", |rt| rt.state.screen == Screen::Main && has(rt, "overview-icon"));
    assert_eq!(icon_under(&rt, "project-icon:demo").as_deref(), Some("Letter-mark, teal"));
    assert_eq!(icon_under(&rt, "overview-icon").as_deref(), Some("Letter-mark, teal"));
    open_settings(&mut rt);

    // A dither tile.
    click(&mut rt, "settings-icon:tile-twill");
    pump_until(&mut rt, 5.0, "twill stored", |rt| rt.state.project().is_some_and(|p| p.icon == "tile-twill") && std::fs::read_to_string(f.home.join("projects/demo/project.json")).unwrap().contains("\"tile-twill\""));
    assert!(text_under(&rt, "settings-icon-current").contains("Dither tile, twill"));
    click(&mut rt, "settings-back");
    pump_until(&mut rt, 5.0, "main screen", |rt| rt.state.screen == Screen::Main && has(rt, "overview-icon"));
    assert_eq!(icon_under(&rt, "project-icon:demo").as_deref(), Some("Dither tile, twill"));
    assert_eq!(icon_under(&rt, "overview-icon").as_deref(), Some("Dither tile, twill"));
    let ov = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("overview-icon")).unwrap();
    assert_eq!(ov.label.as_deref(), Some("Demo icon: Dither tile, twill"));
    let row_after = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("project:demo")).unwrap().rect[3];
    assert_eq!(row_h, row_after, "the icon never changes the row's height");
    loom_app::bridge::shutdown(&mut rt.state);
    drop(rt);

    // Relaunch: the choice is still there, read back from project.json.
    let mut rt = f.boot();
    pump_until(&mut rt, 10.0, "the project after relaunch", |rt| has(rt, "project-icon:demo"));
    assert_eq!(rt.state.projects.iter().find(|p| p.slug == "demo").unwrap().icon, "tile-twill");
    assert_eq!(icon_under(&rt, "project-icon:demo").as_deref(), Some("Dither tile, twill"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn send_test_notification_posts_one_labelled_test_whatever_the_focus_or_says_it_cannot() {
    use loom_app::notify::{Recorder, TEST_TITLE};
    use std::sync::Arc;
    let f = Fake::new("q5-notify", json!([]));
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    open_settings(&mut rt);

    // This test binary is not the bundled app: the real path says so in place and posts nothing.
    reveal(&mut rt, "settings-notify-test");
    assert!(!has(&rt, "settings-notify-result"));
    click(&mut rt, "settings-notify-test");
    pump_until(&mut rt, 2.0, "the result", |rt| has(rt, "settings-notify-result"));
    assert!(text_under(&rt, "settings-notify-result").starts_with("Notifications are not available in this build."), "{}", text_under(&rt, "settings-notify-result"));

    // Unavailable through the seam: the same words, nothing recorded.
    let off = Arc::new(Recorder::new(false));
    rt.state.poster = off.clone();
    rt.state.notify_test = None;
    click(&mut rt, "settings-notify-test");
    pump_until(&mut rt, 2.0, "the result", |rt| has(rt, "settings-notify-result"));
    assert!(text_under(&rt, "settings-notify-result").contains("Only the bundled Loom.app can post them"));
    assert!(off.posted().is_empty());

    // Available, with Loom in front: the test still posts, exactly once, clearly labelled.
    let on = Arc::new(Recorder::new(true));
    assert!(on.focused);
    rt.state.poster = on.clone();
    click(&mut rt, "settings-notify-test");
    pump_until(&mut rt, 2.0, "sent", |rt| text_under(rt, "settings-notify-result").starts_with("Sent."));
    let posted = on.posted();
    assert_eq!(posted.len(), 1);
    assert_eq!(posted[0].title, TEST_TITLE);
    assert!(posted[0].body.starts_with("This is only a test."));
    assert!(text_under(&rt, "settings-notify-result").contains("choose Allow"));

    // A real notification keeps today's rule: skipped while Loom is in front, posted when not.
    let slug = rt.state.current.clone().unwrap();
    loom_app::bridge::notify(&mut rt.state, &slug, "thread_parked", "Fix tests", "Parked on a usage limit.");
    assert_eq!(on.posted().len(), 1, "nothing while focused");
    let away = Arc::new(Recorder { focused: false, ..Recorder::new(true) });
    rt.state.poster = away.clone();
    loom_app::bridge::notify(&mut rt.state, &slug, "thread_parked", "Fix tests", "Parked on a usage limit.");
    loom_app::bridge::notify(&mut rt.state, &slug, "thread_turn", "Fix tests", "Did a turn.");
    let p = away.posted();
    assert_eq!(p.len(), 1, "a park posts; an ordinary turn does not by default");
    assert_eq!((p[0].title.as_str(), p[0].body.as_str()), ("Fix tests", "Parked on a usage limit."));
    loom_app::bridge::shutdown(&mut rt.state);
}
