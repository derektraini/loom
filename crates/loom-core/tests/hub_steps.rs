//! A thread's task list: the agent's `TodoWrite` calls (the tool Loom's pi worker extension
//! registers) become the thread's steps, shown at a glance while it works and kept after.

mod common;
use common::*;
use loom_core::hub::UiEvent;
use loom_core::model::StateKind::*;
use serde_json::json;

fn glances(h: &H) -> Vec<(String, usize, usize, Option<String>)> {
    h.events
        .iter()
        .filter_map(|e| if let UiEvent::Activity { items, .. } = e { Some(items) } else { None })
        .flatten()
        .filter_map(|a| a.steps.as_ref().map(|g| (a.tid.clone(), g.done, g.total, g.step.clone())))
        .collect()
}

#[test]
fn the_agents_task_list_becomes_the_threads_steps() {
    // TodoWrite sends the whole list each time.
    let list = |a: &str, b: &str, c: &str| json!({"tool": "TodoWrite", "input": {"todos": [
        {"content": "Create a.txt containing 1", "activeForm": "Creating a.txt", "status": a},
        {"content": "Create b.txt containing 2", "activeForm": "Creating b.txt", "status": b},
        {"content": "Create c.txt containing 3", "activeForm": "Creating c.txt", "status": c}
    ]}, "result": "Task list saved"});
    let rules = json!([
        coord("three files", "Started.", json!([start("Three files", "make three files")])),
        quiet_reports(),
        thread_rule("make three files", json!([
            list("pending", "pending", "pending"),
            list("in_progress", "pending", "pending"),
            {"fs": {"write": "a.txt", "content": "1\n"}},
            {"tool": "Read", "input": {"file_path": "a.txt"}, "result": "1"},
            list("completed", "in_progress", "pending"),
            {"sleep_ms": 1500},
            list("completed", "completed", "in_progress"),
            list("completed", "completed", "completed"),
            {"report": {"status": "done", "summary": "Made three files"}}
        ])),
    ]);
    let mut h = H::new("steps", rules);
    h.send("three files please");

    // While it works: "1 of 3" and the running step, in its running words.
    h.wait("the glance mid-turn", 20.0, |h| glances(h).iter().any(|(t, d, n, s)| t == "t-0001" && *d == 1 && *n == 3 && s.as_deref() == Some("Creating b.txt")));
    h.wait("done", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));

    // Kept on the thread after the turn, every step completed, in the order the agent wrote them.
    let steps = h.thread("t-0001").unwrap().steps.unwrap();
    assert_eq!(steps.progress(), (3, 3));
    assert_eq!(steps.steps.iter().map(|s| s.content.as_str()).collect::<Vec<_>>(), ["Create a.txt containing 1", "Create b.txt containing 2", "Create c.txt containing 3"]);
    // The task-list calls are not tool rows in the transcript; the file write is the work.
    assert!(h.transcript("t-0001").iter().all(|i| !(i.kind() == "tool" && loom_core::steps::is_list_tool(&i.tool()))), "{:?}", h.transcript("t-0001").iter().map(|i| (i.kind(), i.tool())).collect::<Vec<_>>());
    // The read carries the step that was running when it started, for its activity-rail label.
    let tools: Vec<_> = h.transcript("t-0001").into_iter().filter(|i| i.kind() == "tool").map(|i| (i.tool(), i.step())).collect();
    assert!(!tools.is_empty() && tools.iter().all(|(_, s)| s == "Creating a.txt"), "{tools:?}");
    // The thread's CLI was given the task tools (pi: bundled in Loom's worker extension), and its
    // brief asks for a list.
    let call = &h.thread_calls("t-0001")[0];
    let argv: Vec<&str> = call["argv"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
    assert!(argv.windows(2).any(|w| w[0] == "--extension" && w[1].ends_with("loom-worker.mjs")), "{argv:?}");
    let brief = std::fs::read_to_string(h.store.thread_dir("demo", "t-0001").join("brief.md")).unwrap();
    assert!(brief.contains("with `TodoWrite`") && !brief.contains("select:TodoWrite"), "{brief}");
}

#[test]
fn pi_threads_record_steps_from_bundled_task_tools() {
    use loom_core::hub::{Command, ProjectEdit};
    use loom_core::model::AgentChoice;

    // TodoWrite sends the whole list, so each step change is one call.
    let write = |one: &str, two: &str| json!({"tool": "TodoWrite", "input": {"todos": [
        {"content": "Step one", "activeForm": "Doing one", "status": one},
        {"content": "Step two", "activeForm": "Doing two", "status": two}
    ]}, "result": "Task list saved"});
    let rules = json!([
        coord("pi steps", "Started.", json!([start("Pi steps", "do pi steps")])),
        quiet_reports(),
        thread_rule("do pi steps", json!([
            write("in_progress", "pending"), write("completed", "in_progress"), write("completed", "completed"),
            {"report": {"status": "done", "summary": "Pi steps done"}}
        ])),
    ]);
    let mut h = H::new("pi-steps", rules);
    let pi = AgentChoice { provider: "pi".into(), model: "haiku".into(), effort: "low".into() };
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Threads(pi) });
    h.wait("pi threads", 5.0, |h| h.project().threads.as_ref().is_some_and(|t| t.provider == "pi"));
    h.send("pi steps");
    h.wait("done", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1));
    let steps = h.thread("t-0001").unwrap().steps.expect("pi thread keeps task steps");
    assert_eq!(steps.progress(), (2, 2));
    let brief = std::fs::read_to_string(h.store.thread_dir("demo", "t-0001").join("brief.md")).unwrap();
    assert!(brief.contains("with `TodoWrite`") && !brief.contains("ToolSearch"), "{brief}");
}
