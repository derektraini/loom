//! Phase 3 lane B (Q4) hub behaviour, against the fake CLI: the prompt library, the project's
//! todo list, the merge guard that blocking todos hold, "make todo" from a diff comment, and
//! the coordinator's suggested todos.

mod common;
use common::*;
use loom_core::hub::{Command, UiEvent};
use loom_core::model::ThreadState::*;
use loom_core::prompts::Prompt;
use loom_core::todos::{Todo, TodoPatch};
use serde_json::json;

fn prompt(name: &str, body: &str) -> Prompt {
    Prompt { id: String::new(), name: name.into(), body: body.into(), description: String::new() }
}

fn todos(h: &H) -> Vec<Todo> {
    h.store.todos("demo")
}

fn comments_on(h: &H, tid: &str) -> Vec<loom_core::comments::DiffComment> {
    loom_core::store::read_json(&h.store.thread_dir("demo", tid).join("comments.json")).unwrap_or_default()
}

// ---- prompts ---------------------------------------------------------------------------------

#[test]
fn prompts_are_saved_edited_and_deleted_globally_and_per_project_and_survive_a_restart() {
    let mut h = H::new("q4-prompts", json!([]));
    h.cmd(Command::SavePrompt { slug: None, prompt: Prompt { description: " Ask for a review\nof the tests ".into(), ..prompt("Review the tests", "Read the tests and list the gaps.") } });
    h.cmd(Command::SavePrompt { slug: Some("demo".into()), prompt: prompt("Changelog", "Write a changelog entry.") });
    h.cmd(Command::SavePrompt { slug: Some("demo".into()), prompt: prompt("Explain", "Explain the failure.") });
    // Nothing to save without a name or a body: refused, and said so.
    h.cmd(Command::SavePrompt { slug: None, prompt: prompt("", "body only") });
    h.wait("three prompts on disk", 5.0, |h| h.store.prompts(None).len() == 1 && h.store.prompts(Some("demo")).len() == 2);
    h.wait("the refusal", 5.0, |h| h.toasts().iter().any(|t| t == "A prompt needs a name and a body."));
    assert!(h.home.join("prompts.json").exists(), "global prompts live in the home");
    assert!(h.store.project_dir("demo").join("prompts.json").exists(), "project prompts live with the project");
    let g = h.store.prompts(None);
    assert_eq!((g[0].id.as_str(), g[0].name.as_str(), g[0].description.as_str()), ("g-001", "Review the tests", "Ask for a review of the tests"));
    let ids: Vec<String> = h.store.prompts(Some("demo")).into_iter().map(|p| p.id).collect();
    assert_eq!(ids, ["pr-001", "pr-002"]);
    // The UI is told, per scope.
    h.wait("the event the UI is sent", 5.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::Prompts { slug: None, items } if items.len() == 1)));
    h.wait("the event the UI is sent", 5.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::Prompts { slug: Some(s), items } if s == "demo" && items.len() == 2)));

    // Edit keeps the id; delete removes only that prompt.
    h.cmd(Command::SavePrompt { slug: Some("demo".into()), prompt: Prompt { id: "pr-001".into(), ..prompt("Changelog entry", "Write a changelog entry for this change.") } });
    h.cmd(Command::DeletePrompt { slug: Some("demo".into()), id: "pr-002".into() });
    h.wait("edited and deleted", 5.0, |h| {
        let p = h.store.prompts(Some("demo"));
        p.len() == 1 && p[0].id == "pr-001" && p[0].name == "Changelog entry"
    });
    // A new prompt never reuses a deleted id.
    h.cmd(Command::SavePrompt { slug: Some("demo".into()), prompt: prompt("Again", "again") });
    h.wait("a fresh id", 5.0, |h| h.store.prompts(Some("demo")).iter().any(|p| p.id == "pr-002" && p.name == "Again"));

    h.restart();
    h.cmd(Command::OpenProject { slug: "demo".into() });
    h.wait("both lists after a restart", 10.0, |h| {
        h.events.iter().any(|e| matches!(e, UiEvent::Prompts { slug: None, items } if items.len() == 1 && items[0].name == "Review the tests"))
            && h.events.iter().any(|e| matches!(e, UiEvent::Prompts { slug: Some(_), items } if items.len() == 2 && items[0].name == "Changelog entry"))
    });
    // Prompts never reach the CLI by themselves.
    assert!(h.calls().is_empty(), "saving prompts sent nothing: {:?}", h.calls());
}

// ---- todos -----------------------------------------------------------------------------------

#[test]
fn todos_are_added_checked_flagged_edited_and_deleted_and_survive_a_restart() {
    let mut h = H::new("q4-todos", json!([]));
    h.cmd(Command::AddTodo { slug: "demo".into(), text: "  Update the\nchangelog ".into(), blocks_merge: false });
    h.cmd(Command::AddTodo { slug: "demo".into(), text: "Add a regression test".into(), blocks_merge: true });
    h.cmd(Command::AddTodo { slug: "demo".into(), text: "   ".into(), blocks_merge: false });
    h.wait("two todos", 5.0, |h| todos(h).len() == 2);
    assert!(h.store.project_dir("demo").join("todos.json").exists());
    let t = todos(&h);
    assert_eq!((t[0].id, t[0].text.as_str(), t[0].blocks_merge, t[0].done), (1, "Update the changelog", false, false));
    assert_eq!((t[1].id, t[1].blocks_merge, t[1].created), (2, true, T0));

    h.cmd(Command::UpdateTodo { slug: "demo".into(), id: 1, patch: TodoPatch { done: Some(true), ..TodoPatch::default() } });
    h.cmd(Command::UpdateTodo { slug: "demo".into(), id: 1, patch: TodoPatch { blocks_merge: Some(true), text: Some("Update CHANGELOG.md".into()), ..TodoPatch::default() } });
    h.cmd(Command::UpdateTodo { slug: "demo".into(), id: 2, patch: TodoPatch { blocks_merge: Some(false), ..TodoPatch::default() } });
    h.wait("checked, flagged, edited", 5.0, |h| {
        let t = todos(h);
        t[0].done && t[0].blocks_merge && t[0].text == "Update CHANGELOG.md" && !t[1].blocks_merge
    });
    h.cmd(Command::AddTodo { slug: "demo".into(), text: "Third".into(), blocks_merge: false });
    h.cmd(Command::DeleteTodo { slug: "demo".into(), id: 2 });
    h.wait("deleted", 5.0, |h| todos(h).iter().map(|t| t.id).collect::<Vec<_>>() == [1, 3]);
    h.wait("the event the UI is sent", 5.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::Todos { items, .. } if items.len() == 2 && items[1].text == "Third")));

    h.restart();
    h.cmd(Command::OpenProject { slug: "demo".into() });
    h.wait("the list after a restart", 10.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::Todos { items, .. } if items.iter().map(|t| t.id).collect::<Vec<_>>() == [1, 3] && items[0].done)));
}

// ---- the merge guard -------------------------------------------------------------------------

fn merge_rules() -> serde_json::Value {
    json!([
        coord("build", "Started.", json!([start("Add file", "job add")])),
        quiet_reports(),
        thread_rule("job add", work_script("new.txt", "Added new.txt")),
    ])
}

#[test]
fn an_unchecked_blocking_todo_refuses_the_merge_by_name_and_checking_it_lets_the_same_merge_through() {
    let mut h = H::new("q4-guard", merge_rules());
    h.send("build the file");
    h.wait("ready for review", 30.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let base_before = git(&h.repo, &["rev-parse", "main"]);
    h.cmd(Command::AddTodo { slug: "demo".into(), text: "Add a regression test".into(), blocks_merge: true });
    h.cmd(Command::AddTodo { slug: "demo".into(), text: "Update the changelog".into(), blocks_merge: false });
    h.wait("two todos", 5.0, |h| todos(h).len() == 2);

    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("the refusal", 10.0, |h| h.toasts().iter().any(|t| t.starts_with("Merge refused")));
    let refusal = h.toasts().into_iter().find(|t| t.starts_with("Merge refused")).unwrap();
    assert_eq!(refusal, "Merge refused: 1 blocking todo is unchecked: \"Add a regression test\". Check it off to merge.", "names the blocker, and only it");
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(h.state("t-0001"), Some(ReadyForReview), "the merge never started");
    assert_eq!(git(&h.repo, &["rev-parse", "main"]), base_before, "the base branch is untouched");
    assert!(!h.repo.join("new.txt").exists());

    // Check the last blocker off (the non-blocking one stays open): the same merge goes through.
    h.cmd(Command::UpdateTodo { slug: "demo".into(), id: 1, patch: TodoPatch { done: Some(true), ..TodoPatch::default() } });
    h.wait("checked", 5.0, |h| todos(h)[0].done);
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("merged", 15.0, |h| h.state("t-0001") == Some(Resolved));
    assert!(h.repo.join("new.txt").exists(), "the work is on main");
    assert_ne!(git(&h.repo, &["rev-parse", "main"]), base_before);
    assert_eq!(h.toasts().iter().filter(|t| t.starts_with("Merge refused")).count(), 1);
}

#[test]
fn a_non_blocking_unchecked_todo_refuses_nothing() {
    let mut h = H::new("q4-nonblock", merge_rules());
    h.send("build the file");
    h.wait("ready for review", 30.0, |h| h.state("t-0001") == Some(ReadyForReview));
    h.cmd(Command::AddTodo { slug: "demo".into(), text: "Nice to have".into(), blocks_merge: false });
    // A blocking todo that is already checked refuses nothing either.
    h.cmd(Command::AddTodo { slug: "demo".into(), text: "Done already".into(), blocks_merge: true });
    h.cmd(Command::UpdateTodo { slug: "demo".into(), id: 2, patch: TodoPatch { done: Some(true), ..TodoPatch::default() } });
    h.wait("todos", 5.0, |h| todos(h).len() == 2 && todos(h)[1].done);
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("merged", 15.0, |h| h.state("t-0001") == Some(Resolved));
    assert!(h.repo.join("new.txt").exists());
    assert!(!h.toasts().iter().any(|t| t.starts_with("Merge refused")));
}

// ---- make todo from a diff comment -----------------------------------------------------------

#[test]
fn a_diff_comment_becomes_a_todo_that_keeps_its_file_and_line_reference() {
    let mut h = H::new("q4-comment", merge_rules());
    h.send("build the file");
    h.wait("ready for review", 30.0, |h| h.state("t-0001") == Some(ReadyForReview));
    let add = |path: &str, side: &str, line: u32, end_line: u32, text: &str| Command::AddComment { slug: "demo".into(), tid: "t-0001".into(), path: path.into(), side: side.into(), line, end_line, line_text: "ok".into(), text: text.into() };
    h.cmd(add("new.txt", "new", 1, 1, "Explain why this file exists."));
    h.cmd(add("src/a.rs", "new", 12, 15, "Split this function."));
    h.cmd(add("README.md", "old", 1, 1, "Keep the greeting."));
    h.cmd(add("README.md", "old", 3, 5, "These lines were useful."));
    h.wait("four comments", 5.0, |h| comments_on(h, "t-0001").len() == 4);

    h.cmd(Command::TodoFromComment { slug: "demo".into(), tid: "t-0001".into(), comment: 1, blocks_merge: true });
    h.cmd(Command::TodoFromComment { slug: "demo".into(), tid: "t-0001".into(), comment: 2, blocks_merge: false });
    h.cmd(Command::TodoFromComment { slug: "demo".into(), tid: "t-0001".into(), comment: 3, blocks_merge: false });
    h.cmd(Command::TodoFromComment { slug: "demo".into(), tid: "t-0001".into(), comment: 4, blocks_merge: false });
    h.wait("four todos", 5.0, |h| todos(h).len() == 4);
    let t = todos(&h);
    let refs: Vec<String> = t.iter().map(|t| t.source.as_ref().unwrap().reference()).collect();
    assert_eq!(refs, ["new.txt:1", "src/a.rs:12-15", "README.md:1 (removed line)", "README.md:3-5 (removed lines)"]);
    assert_eq!((t[0].text.as_str(), t[0].blocks_merge), ("Explain why this file exists.", true));
    let src = t[0].source.as_ref().unwrap();
    assert_eq!((src.thread.as_str(), src.comment, src.line_text.as_str()), ("t-0001", 1, "ok"));
    // The comment became the todo: it left the thread's comments (so it is not also sent).
    h.wait("the comments are gone", 5.0, |h| comments_on(h, "t-0001").is_empty());
    assert!(h.toasts().iter().any(|t| t == "The comment on new.txt:1 is now a todo that blocks the merge."));
    // The converted blocker guards the merge like any other.
    h.cmd(Command::Merge { slug: "demo".into(), tid: "t-0001".into() });
    h.wait("refused", 10.0, |h| h.toasts().iter().any(|t| t.contains("\"Explain why this file exists.\"")));
    // Survives a restart with its reference.
    h.restart();
    h.wait("project back", 10.0, |h| h.thread("t-0001").is_some());
    assert_eq!(todos(&h)[1].source.as_ref().unwrap().reference(), "src/a.rs:12-15");
}

// ---- the coordinator's suggested todos -------------------------------------------------------

#[test]
fn suggested_todos_are_only_a_card_until_accepted_one_by_one_or_all() {
    let rules = json!([
        coord("before merging", "Here is what I would check first.", json!([{"type": "suggest_todos", "todos": [
            {"text": "Add a regression test", "blocks_merge": true},
            {"text": "Update the changelog"},
            {"text": "Ask design about the empty state", "blocks_merge": false}
        ]}])),
        coord("second card", "Two more.", json!([{"type": "suggest_todos", "todos": [{"text": "One"}, {"text": "Two", "blocks_merge": true}]}])),
    ]);
    let mut h = H::new("q4-suggest", rules);
    h.send("what should we do before merging?");
    h.wait("the card", 15.0, |h| h.conv().iter().any(|e| e.kind == "todo_suggestions"));
    h.settle();
    let card = h.conv().into_iter().find(|e| e.kind == "todo_suggestions").unwrap();
    assert_eq!((card.status.as_str(), card.items.len()), ("open", 3));
    assert_eq!((card.items[0].title.as_str(), card.items[0].blocks_merge, card.items[1].blocks_merge), ("Add a regression test", true, false));
    assert!(todos(&h).is_empty(), "a suggestion is not a todo");
    assert!(!h.store.project_dir("demo").join("todos.json").exists());
    // The dispatch log records the card, not an addition.
    let dispatch = std::fs::read_to_string(h.store.project_dir("demo").join("dispatch.jsonl")).unwrap_or_default();
    assert!(dispatch.contains("todo suggestion(s) shown"), "{dispatch}");

    // Accept one: exactly that todo exists, with its flag.
    h.cmd(Command::AcceptTodos { slug: "demo".into(), entry: card.n, index: Some(0) });
    h.wait("one accepted", 5.0, |h| todos(h).len() == 1);
    assert_eq!((todos(&h)[0].text.as_str(), todos(&h)[0].blocks_merge), ("Add a regression test", true));
    // Accepting it again adds nothing.
    h.cmd(Command::AcceptTodos { slug: "demo".into(), entry: card.n, index: Some(0) });
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert_eq!(todos(&h).len(), 1);
    let card = h.conv().into_iter().find(|e| e.n == card.n).unwrap();
    assert_eq!((card.status.as_str(), card.items[0].started.as_deref(), card.items[1].started.as_deref()), ("open", Some("todo-1"), None));
    // Accept the rest: the remaining two, and the card is done.
    h.cmd(Command::AcceptTodos { slug: "demo".into(), entry: card.n, index: None });
    h.wait("all accepted", 5.0, |h| todos(h).len() == 3);
    h.wait("card accepted", 5.0, |h| h.conv().iter().any(|e| e.n == card.n && e.status == "accepted"));
    assert_eq!(todos(&h).iter().map(|t| t.text.as_str()).collect::<Vec<_>>(), ["Add a regression test", "Update the changelog", "Ask design about the empty state"]);

    // A dismissed card adds nothing, and cannot be accepted afterwards.
    h.send("a second card please");
    h.wait("the second card", 15.0, |h| h.conv().iter().filter(|e| e.kind == "todo_suggestions").count() == 2);
    let second = h.conv().into_iter().filter(|e| e.kind == "todo_suggestions").nth(1).unwrap();
    h.cmd(Command::DismissTodos { slug: "demo".into(), entry: second.n });
    h.wait("dismissed", 5.0, |h| h.conv().iter().any(|e| e.n == second.n && e.status == "dismissed"));
    h.cmd(Command::AcceptTodos { slug: "demo".into(), entry: second.n, index: None });
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert_eq!(todos(&h).len(), 3, "a dismissed suggestion never becomes a todo");
}
