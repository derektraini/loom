//! L2 routing: answered in place, new thread, existing thread, several threads, suggestions,
//! and the safety contracts around dispatch (amendment A1) and failure (amendment A4).

mod common;
use common::*;
use loom_core::hub::{Command, Route, SendMode};
use loom_core::model::StateKind::*;
use serde_json::json;

#[test]
fn a_quick_question_is_answered_in_place_with_no_thread() {
    let mut h = H::new("quick", json!([coord("2+2", "4", json!([]))]));
    h.send("What is 2+2?");
    h.wait("the answer", 10.0, |h| h.conv_has("coordinator", "4"));
    let conv = h.conv();
    assert_eq!(conv.iter().map(|e| e.kind()).collect::<Vec<_>>(), ["user", "coordinator"]);
    assert!(h.threads().is_empty(), "a quick question starts no thread");
    // The coordinator ran isolated and structured: read-only tools, no user settings, and the
    // `loom_respond` extension that carries the schema.
    let call = &h.calls()[0];
    let argv: Vec<&str> = call["argv"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
    assert_eq!((call["provider"].as_str(), call["structured"].as_bool()), (Some("pi"), Some(true)));
    assert!(argv.windows(2).any(|w| w[0] == "--extension" && w[1].ends_with("loom-coordinator.mjs")), "{argv:?}");
    assert!(argv.contains(&"--no-session") && argv.contains(&"--no-context-files"), "{argv:?}");
    assert!(argv.windows(2).any(|w| w[0] == "--model" && w[1] == "anthropic/claude-haiku-5-5"), "{argv:?}");
    assert_eq!(call["env"]["LOOM_ROLE"], "coordinator");
    let prompt = call["prompt"].as_str().unwrap();
    assert!(prompt.contains("<event type=\"user_message\">") && prompt.contains("What is 2+2?"));
    // Usage truth: one coordinator row with the turn's own token counts.
    h.wait("usage row", 5.0, |h| h.usage().len() == 1);
    let u = &h.usage()[0];
    assert_eq!((u.scope.as_str(), u.input, u.output, u.cache_read, u.cache_write), ("coordinator", 100, 20, 1000, 50));
    assert_eq!(u.cost_usd, Some(0.001));
    // The turn journal records the prompt and what was executed.
    let journal = h.home.join("projects/demo/coordinator/turns/00001.json");
    h.wait("turn journal completed", 5.0, |_| std::fs::read_to_string(&journal).is_ok_and(|s| s.contains("\"state\": \"done\"")));
}

#[test]
fn new_work_becomes_a_thread_with_its_own_worktree_and_branch() {
    let mut h = H::new("newwork", json!([coord("flaky login", "Started **Fix flaky login**.", json!([start("Fix flaky login", "do the work: fix the flaky login test")])), quiet_reports(), thread_rule("do the work", work_script("fix.txt", "Fixed the login test"))]));
    h.send("The flaky login test needs fixing");
    h.wait("thread ready for review", 20.0, |h| h.state("t-0001") == Some(ReadyForReview));
    // The turn's outcome line follows the state change in the same turn end.
    h.wait("the outcome line", 5.0, |h| h.conv().iter().any(|e| e.kind() == "outcome"));
    let t = h.thread("t-0001").unwrap();
    assert_eq!(t.title, "Fix flaky login");
    assert_eq!(t.branch(), Some("loom/demo/t-0001-fix-flaky-login"));
    assert!(t.base_oid().is_some(), "the base was pinned to a commit");
    assert_eq!((t.git.ahead, t.git.dirty), (1, false));
    assert_eq!(t.last_report, "Fixed the login test");
    // The commit is on the thread's branch in its own worktree, not in the main checkout.
    let wt = std::path::PathBuf::from(&t.cwd);
    assert!(wt.join("fix.txt").exists() && !h.repo.join("fix.txt").exists());
    assert_eq!(git(&wt, &["rev-parse", "--abbrev-ref", "HEAD"]), "loom/demo/t-0001-fix-flaky-login");
    assert_eq!(git(&h.repo, &["rev-parse", "--abbrev-ref", "HEAD"]), "main");
    // The conversation shows the reply, a card for the thread, and the turn's outcome line.
    let kinds: Vec<String> = h.conv().iter().map(|e| e.kind().clone()).collect();
    assert_eq!(kinds, ["user", "coordinator", "thread_card", "outcome"]);
    assert_eq!(h.conv()[2].thread(), Some("t-0001"));
    let outcome = &h.conv()[3];
    assert_eq!((outcome.thread(), outcome.status().as_str(), outcome.title().as_str()), (Some("t-0001"), "ready", "Fix flaky login"));
    assert!(outcome.text().starts_with("+1 commit · "), "{}", outcome.text());
    // The worker got the brief, the report contract and its environment.
    let call = &h.thread_calls("t-0001")[0];
    assert_eq!(call["env"]["LOOM_ROLE"], "thread");
    assert_eq!(std::path::Path::new(call["env"]["LOOM_OUTBOX"].as_str().unwrap()), h.store.outbox_dir("demo", "t-0001"));
    assert_eq!(std::fs::canonicalize(call["cwd"].as_str().unwrap()).unwrap(), std::fs::canonicalize(&wt).unwrap());
    let brief = std::fs::read_to_string(h.home.join("projects/demo/threads/t-0001/brief.md")).unwrap();
    assert!(brief.contains("loom-report") && brief.contains("Never push") && brief.contains("Test goal"));
    // It is told which repository a code suggestion runs in, so its Start cards get one.
    assert!(brief.contains("code work runs in `demo`") && brief.contains("\"repo\":\"demo\" and \"kind\":\"code\""), "{brief}");
    // The report came back to the coordinator as one batched event.
    h.wait("report turn", 10.0, |h| h.coordinator_prompts().iter().any(|p| p.contains("<event type=\"thread_reports\">") && p.contains("Fixed the login test")));
    // The transcript is the thread view's source of truth.
    let tr = h.transcript("t-0001");
    assert_eq!(tr[0].kind(), "user");
    assert_eq!(tr[0].status(), "sent");
    assert!(tr.iter().any(|i| i.kind() == "report" && i.status() == "done"));
    assert!(!tr.iter().any(|i| i.text().contains("loom-report")), "the report block is stripped from shown text");
}

#[test]
fn a_follow_up_goes_to_the_existing_thread_and_resumes_the_same_session() {
    let rules = json!([
        // A report quotes the message it answers, so it must not match the rule for that message.
        quiet_reports(),
        // Rules match the whole prompt (history included), so the later message's rule goes first.
        coord("also add", "Sent to **Fix flaky login**.", json!([{"type": "send_to_thread", "thread": "t-0001", "message": "also add a newline test"}])),
        coord("flaky login", "Started.", json!([start("Fix flaky login", "do the work")])),
        thread_rule("also add", work_script("more.txt", "Added the newline test")),
        thread_rule("do the work", work_script("fix.txt", "Fixed")),
    ]);
    // No idle grace: the process is closed after each turn, so the follow-up must respawn.
    let mut h = H::with_config("followup", rules, |c| c.idle_grace_secs = 0);
    h.send("fix the flaky login test");
    h.wait("first turn", 20.0, |h| h.state("t-0001") == Some(ReadyForReview) && h.thread("t-0001").unwrap().turns == 1);
    h.wait("process closed after the turn", 10.0, |h| h.thread_calls("t-0001").len() == 1);
    std::thread::sleep(std::time::Duration::from_millis(120));
    // As if an older Loom wrote the brief: the resumed session must get today's rules.
    let brief = h.store.thread_dir("demo", "t-0001").join("brief.md");
    std::fs::write(&brief, "You are a worker thread.").unwrap();
    h.send("also add a trailing newline test");
    h.wait("second turn", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2 && t.state.kind() == ReadyForReview));
    assert_eq!(h.threads().len(), 1, "the follow-up reused the thread");
    assert!(std::fs::read_to_string(&brief).unwrap().contains(loom_core::steps::PI_BRIEF));
    // The report says which turn the coordinator asked for, so it can tell a second stop from a first.
    let marker = "\nThis turn answered your message to it";
    h.wait("second report", 10.0, |h| h.coordinator_prompts().iter().any(|p| p.contains(&format!("Added the newline test{marker}: also add a newline test"))));
    assert!(!h.coordinator_prompts().iter().any(|p| p.contains(&format!("Fixed{marker}"))));
    let calls = h.thread_calls("t-0001");
    assert_eq!(calls.len(), 2);
    let sid = h.thread("t-0001").unwrap().native_session_id;
    let argv = |i: usize| -> Vec<String> { calls[i]["argv"].as_array().unwrap().iter().filter_map(|v| v.as_str().map(str::to_owned)).collect() };
    // pi reopens the same session with the same `--session-id` (it opens it, or creates it).
    assert!(argv(0).windows(2).any(|w| w[0] == "--session-id" && w[1] == sid));
    assert!(argv(1).windows(2).any(|w| w[0] == "--session-id" && w[1] == sid), "{:?}", argv(1));
    assert_eq!((calls[0]["resume"].as_bool(), calls[1]["resume"].as_bool()), (Some(false), Some(true)), "the second process continued the session");
    assert_eq!(h.thread("t-0001").unwrap().git.ahead, 2);
    // Usage truth across the respawn: the CLI reports a cumulative cost, and each turn is billed
    // its own delta.
    let thread_rows: Vec<_> = h.usage().into_iter().filter(|r| r.scope == "thread").collect();
    assert_eq!(thread_rows.len(), 2);
    let per = thread_rows[0].cost_usd.unwrap();
    assert!(per > 0.0);
    for r in &thread_rows {
        assert!((r.cost_usd.unwrap() - per).abs() < 1e-9, "each turn costs its delta, not the running total: {:?}", r.cost_usd);
    }
    assert!((h.thread("t-0001").unwrap().cost_checkpoint_usd - 2.0 * per).abs() < 1e-9);
}

#[test]
fn the_thread_composer_bypasses_the_coordinator() {
    let mut h = H::new("direct", json!([coord("start", "ok", json!([start("Task", "first job")])), quiet_reports(), thread_rule("first job", work_script("a.txt", "A done")), thread_rule("direct message", work_script("b.txt", "B done"))]));
    h.send("start it");
    h.wait("first turn", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1));
    h.settle();
    let before = h.coordinator_prompts().len();
    h.send_thread("t-0001", "direct message to the thread");
    h.wait("second turn", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 2));
    // Same live process (within the idle grace), and no coordinator turn carried the user's text.
    assert_eq!(h.thread_calls("t-0001").len(), 1, "an idle process inside its grace period is reused");
    h.settle();
    let prompts = h.coordinator_prompts();
    assert!(!prompts[before..].iter().any(|p| p.contains("<event type=\"user_message\">") && p.contains("direct message to the thread")));
    assert!(!h.conv_has("user", "direct message"), "thread messages are not conversation entries");
}

#[test]
fn several_tasks_become_several_threads_and_the_cap_queues_the_rest() {
    // The workers hold until `release` exists, so none can finish and free a slot early.
    let release = std::env::temp_dir().join(format!("loom-release-cap-{}", std::process::id()));
    let _ = std::fs::remove_file(&release);
    let held = json!([{"wait_for": release}, {"report": {"status": "done", "summary": "done"}}]);
    let rules = json!([coord("three tasks", "Started three.", json!([start("Task A", "job a"), start("Task B", "job b"), start("Task C", "job c")])), quiet_reports(), thread_rule("job", held)]);
    let mut h = H::new("cap", rules);
    h.send("here are three tasks");
    h.wait("three threads exist", 10.0, |h| h.threads().len() == 3);
    h.wait("two working, one queued", 10.0, |h| {
        let s: Vec<_> = h.threads().iter().map(|t| t.state.kind()).collect();
        s.iter().filter(|x| **x == Working).count() == 2 && s.iter().filter(|x| **x == Queued).count() == 1
    });
    let workers = |h: &H| h.calls().iter().filter(|c| c["role"] == "thread").count();
    // A thread is Working before its process has recorded its start.
    h.wait("two worker processes started", 10.0, |h| workers(h) >= 2);
    assert_eq!(h.state("t-0003"), Some(Queued), "the third thread waits for a slot");
    assert_eq!(workers(&h), 2, "only two worker processes exist");
    assert_eq!(h.transcript("t-0003")[0].status(), "pending");
    std::fs::write(&release, "").unwrap();
    h.wait("the queued thread ran after a slot freed", 30.0, |h| h.threads().iter().all(|t| t.turns == 1));
    std::fs::remove_file(&release).unwrap();
    // Distinct worktrees and branches, no cross-talk.
    let cwds: std::collections::HashSet<String> = h.threads().iter().map(|t| t.cwd.clone()).collect();
    let branches: std::collections::HashSet<String> = h.threads().iter().filter_map(|t| t.branch().map(str::to_owned)).collect();
    assert_eq!((cwds.len(), branches.len()), (3, 3));
}

#[test]
fn a_coordinator_set_setting_that_raises_the_cap_starts_the_queued_threads() {
    let hold = json!([{"text": "holding"}, {"sleep_ms": 600000}]);
    let raise = json!([{"type": "set_setting", "key": "max_parallel_threads", "value": 4}]);
    let rules = json!([coord("four tasks", "Started four.", json!([start("Task A", "job a"), start("Task B", "job b"), start("Task C", "job c"), start("Task D", "job d")])), coord("run all four", "Raised.", raise), quiet_reports(), thread_rule("job", hold)]);
    let mut h = H::new("cap-coord", rules);
    h.send("here are four tasks");
    h.wait("two working, two queued", 10.0, |h| {
        let s: Vec<_> = h.threads().iter().map(|t| t.state.kind()).collect();
        s.len() == 4 && s.iter().filter(|x| **x == Working).count() == 2 && s.iter().filter(|x| **x == Queued).count() == 2
    });
    h.send("run all four at once");
    h.wait("the setting applied", 10.0, |h| h.eff().max_parallel_threads == 4);
    h.wait("all four working", 10.0, |h| h.threads().iter().all(|t| t.state.kind() == Working));
    for t in h.threads() {
        h.cmd(Command::StopThread { slug: "demo".into(), tid: t.id.clone() });
    }
    h.wait("stopped", 20.0, |h| h.threads().iter().all(|t| t.state.kind() != Working));
}

#[test]
fn require_go_ahead_turns_starts_into_suggestions_and_start_all_runs_them() {
    let rules = json!([coord("two things", "Here is my plan.", json!([start("One", "job one"), start("Two", "job two")])), quiet_reports(), thread_rule("job", work_script("x.txt", "ok"))]);
    let mut h = H::new("goahead", rules);
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: loom_core::hub::ProjectEdit::RequireGoAhead(true) });
    h.wait("setting saved", 5.0, |h| h.project().require_go_ahead == Some(true));
    h.send("do these two things");
    h.wait("two suggestion cards", 10.0, |h| h.conv().iter().filter(|e| e.kind() == "suggestions").count() == 2);
    assert!(h.threads().is_empty(), "nothing starts without the go-ahead");
    for e in h.conv().iter().filter(|e| e.kind() == "suggestions") {
        h.cmd(Command::StartSuggestion { slug: "demo".into(), entry: e.n, index: None });
    }
    h.wait("both started", 20.0, |h| h.threads().len() == 2 && h.threads().iter().all(|t| t.turns == 1));
    assert!(h.conv().iter().filter(|e| e.kind() == "suggestions").all(|e| e.status() == "started" && e.items()[0].started.is_some()));
    assert!(h.threads().iter().all(|t| t.origin == loom_core::model::ThreadOrigin::Suggestion));
    // Starting again is a no-op: an item starts once.
    let n = h.conv().iter().find(|e| e.kind() == "suggestions").unwrap().n;
    h.cmd(Command::StartSuggestion { slug: "demo".into(), entry: n, index: Some(0) });
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(h.threads().len(), 2);
}

#[test]
fn a_thread_report_can_never_start_more_threads_by_itself() {
    // The report-turn guard: a runaway coordinator that answers every report with start_thread.
    let rules = json!([
        coord("kick off", "Started.", json!([start("First", "job first")])),
        {"when": {"role": "coordinator", "event": "thread_reports"}, "envelope": {"say": "More work!", "actions": [start("Follow-up", "job follow-up"), start("Another", "job another")]}},
        thread_rule("job", work_script("x.txt", "ok")),
    ]);
    let mut h = H::new("guard", rules);
    h.send("kick off");
    h.wait("the report turn ran", 20.0, |h| h.conv_has("coordinator", "More work!"));
    h.settle();
    assert_eq!(h.threads().len(), 1, "report turns cannot spawn threads");
    let sug: Vec<_> = h.conv().into_iter().filter(|e| e.kind() == "suggestions").collect();
    assert_eq!(sug.len(), 2);
    assert!(sug[0].text().contains("go-ahead"));
    // Both cards come from the same report turn, so neither replaces the other.
    assert!(sug.iter().all(|e| e.status() == "open"), "{:?}", sug.iter().map(|e| e.status()).collect::<Vec<_>>());
}

#[test]
fn a_newer_exchange_replaces_older_open_suggestions_which_stay_startable() {
    let rules = json!([
        coord("first idea", "One idea.", json!([{"type": "suggest_threads", "items": [{"title": "Old", "prompt": "job old"}]}])),
        coord("second idea", "Another idea.", json!([{"type": "suggest_threads", "items": [{"title": "New", "prompt": "job new"}]}])),
        quiet_reports(),
        thread_rule("job", work_script("x.txt", "ok")),
    ]);
    let mut h = H::new("replace", rules);
    h.send("first idea");
    h.wait("first card", 10.0, |h| h.conv().iter().any(|e| e.kind() == "suggestions"));
    h.settle();
    h.send("second idea");
    h.wait("second card", 10.0, |h| h.conv().iter().filter(|e| e.kind() == "suggestions").count() == 2);
    let sug: Vec<_> = h.conv().into_iter().filter(|e| e.kind() == "suggestions").collect();
    assert_eq!((sug[0].status().as_str(), sug[1].status().as_str()), ("replaced", "open"));
    // The status is saved, so a restart keeps it.
    let saved: Vec<_> = h.store.conversation("demo").into_iter().filter(|e| e.kind() == "suggestions").collect();
    assert_eq!(saved[0].status(), "replaced");
    // A replaced card still starts.
    h.cmd(Command::StartSuggestion { slug: "demo".into(), entry: sug[0].n, index: Some(0) });
    h.wait("old idea started", 20.0, |h| h.threads().iter().any(|t| t.title == "Old"));
}

/// A thread script that ends its turn with `suggest` as the report's `suggest_threads`.
fn suggesting_script(suggest: serde_json::Value) -> serde_json::Value {
    json!([{"text": "Done; two follow-ups would help."}, {"report": {"status": "done", "summary": "Finished the first job", "suggest_threads": suggest}}])
}

#[test]
fn a_thread_report_offers_a_start_card_and_only_a_press_starts_it() {
    let rules = json!([
        coord("kick off", "Started.", json!([start("First", "job first")])),
        quiet_reports(),
        thread_rule("job first", suggesting_script(json!([{"title": "Follow-up", "prompt": "job follow-up: tidy the docs", "repo": "demo", "base": "main", "effort": "low"}]))),
        thread_rule("job", work_script("x.txt", "ok")),
    ]);
    let mut h = H::new("report-suggest", rules);
    h.send("kick off");
    h.wait("the card", 20.0, |h| h.conv().iter().any(|e| e.kind() == "suggestions"));
    h.settle();
    assert_eq!(h.threads().len(), 1, "a report's suggestion starts nothing by itself");
    let sug: Vec<_> = h.conv().into_iter().filter(|e| e.kind() == "suggestions").collect();
    assert_eq!(sug.len(), 1);
    // The card names the thread that suggested it by title, never by id.
    assert_eq!((sug[0].status().as_str(), sug[0].text(), sug[0].thread()), ("open", "Suggested by First", Some("t-0001")));
    assert!(!sug[0].text().contains("t-0001"));
    assert_eq!((sug[0].items()[0].title.as_str(), sug[0].items()[0].repo.as_deref()), ("Follow-up", Some("demo")));
    // The coordinator learns the card is already shown, so it does not suggest the work again.
    h.wait("the report turn", 10.0, |h| h.calls().iter().any(|c| c["prompt"].as_str().is_some_and(|p| p.contains("It suggested 1 thread; a Start card is shown"))));
    // The press starts it, with the suggested title, prompt, repo and base.
    h.cmd(Command::StartSuggestion { slug: "demo".into(), entry: sug[0].n, index: Some(0) });
    h.wait("follow-up done", 20.0, |h| h.threads().len() == 2 && h.state("t-0002") == Some(ReadyForReview));
    let t = h.thread("t-0002").unwrap();
    assert_eq!((t.title.as_str(), t.repo(), t.base(), t.origin.as_str()), ("Follow-up", Some("demo"), Some("main"), "suggestion"));
    assert!(sent_texts(&h.thread_calls("t-0002")).iter().any(|m| m.contains("job follow-up: tidy the docs")));
    let card = h.conv().into_iter().find(|e| e.n == sug[0].n).unwrap();
    assert_eq!((card.status().as_str(), card.items()[0].started.as_deref()), ("started", Some("t-0002")));
    // A report without the field (the follow-up's own) adds no card.
    h.settle();
    assert_eq!(h.conv().iter().filter(|e| e.kind() == "suggestions").count(), 1);
}

#[test]
fn report_suggestions_get_the_coordinator_checks() {
    let mut items = vec![
        json!({"title": "Unknown repo", "prompt": "job a", "repo": "nope"}),
        json!({"title": "  ", "prompt": "job b"}),
        json!({"title": "No prompt", "prompt": ""}),
    ];
    items.extend((0..9).map(|i| json!({"title": format!("Extra {i}"), "prompt": format!("job extra {i}")})));
    let rules = json!([coord("kick off", "Started.", json!([start("First", "job first")])), quiet_reports(), thread_rule("job first", suggesting_script(json!(items)))]);
    let mut h = H::new("report-suggest-checks", rules);
    h.send("kick off");
    h.wait("the card", 20.0, |h| h.conv().iter().any(|e| e.kind() == "suggestions"));
    h.settle();
    let card = h.conv().into_iter().find(|e| e.kind() == "suggestions").unwrap();
    // Empty titles and prompts are dropped, an unknown repo falls back to the project's only
    // repository (a thread suggests code work), and 8 is the cap.
    assert_eq!(card.items().len(), 8);
    assert_eq!((card.items()[0].title.as_str(), card.items()[0].repo.as_deref(), card.items()[0].kind.as_deref()), ("Unknown repo", Some("demo"), Some("code")));
    assert_eq!(card.items()[7].title, "Extra 6");
    assert_eq!(h.threads().len(), 1);
}

#[test]
fn thread_code_suggestions_start_as_code_threads_and_research_stays_research() {
    // A checkout path instead of the name, the way a thread writes the folder it works in.
    let repo_path = "/Users/someone/Developer/demo";
    let items = json!([
        {"title": "Code, no repo", "prompt": "job code: fix it", "repo": null, "kind": "code"},
        {"title": "Research", "prompt": "job research: read up", "repo": "demo", "kind": "research"},
        {"title": "Path repo", "prompt": "job path: fix more", "repo": repo_path},
        {"title": "Kind left out", "prompt": "job bare: fix again", "repo": null}
    ]);
    let rules = json!([coord("kick off", "Started.", json!([start("First", "job first")])), quiet_reports(), thread_rule("job first", suggesting_script(items)), thread_rule("job", work_script("x.txt", "ok"))]);
    let mut h = H::new("report-suggest-kinds", rules);
    h.send("kick off");
    h.wait("the card", 20.0, |h| h.conv().iter().any(|e| e.kind() == "suggestions"));
    h.settle();
    let card = h.conv().into_iter().find(|e| e.kind() == "suggestions").unwrap();
    // The card shows where each runs before the press.
    let items = card.items();
    let wheres: Vec<_> = items.iter().map(|i| (i.repo.as_deref(), i.kind.as_deref())).collect();
    assert_eq!(wheres, vec![(Some("demo"), Some("code")), (None, Some("research")), (Some("demo"), Some("code")), (Some("demo"), Some("code"))]);
    h.cmd(Command::StartSuggestion { slug: "demo".into(), entry: card.n, index: None });
    h.wait("all four started", 20.0, |h| h.threads().len() == 5);
    let by_title = |title: &str| h.threads().into_iter().find(|t| t.title == title).unwrap();
    for title in ["Code, no repo", "Path repo", "Kind left out"] {
        let t = by_title(title);
        assert_eq!((t.kind().as_str(), t.repo(), t.origin.as_str()), ("code", Some("demo"), "suggestion"), "{title}");
        assert!(t.branch().is_some_and(|b| b.starts_with("loom/demo/")), "{title} gets a Loom branch: {:?}", t.branch());
    }
    let r = by_title("Research");
    assert_eq!((r.kind().as_str(), r.repo(), r.branch()), ("research", None, None));
}

#[test]
fn the_same_action_is_never_dispatched_twice() {
    let rules = json!([coord("flaky login", "Started.", json!([start("Fix flaky login", "do the work")])), quiet_reports(), thread_rule("do the work", work_script("f.txt", "ok"))]);
    let mut h = H::new("idem", rules);
    // The ledger already holds this message's first action (as if it had been dispatched before).
    std::fs::write(h.home.join("projects/demo/dispatch.jsonl"), "{\"key\":\"m-1/0/0\",\"action\":\"start_thread\",\"state\":\"done\",\"detail\":\"started t-0001\",\"ts\":1}\n").unwrap();
    h.send("fix the flaky login test");
    h.wait("the reply", 10.0, |h| h.conv_has("coordinator", "Started."));
    h.settle();
    assert!(h.threads().is_empty(), "a key already in the ledger is skipped");
    let turn: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(h.home.join("projects/demo/coordinator/turns/00001.json")).unwrap()).unwrap();
    assert!(turn["executed"][0]["result"].as_str().unwrap().contains("already dispatched"));
}

#[test]
fn invalid_actions_become_notes_not_crashes() {
    let rules = json!([coord("bad", "Trying.", json!([
        {"type": "start_thread", "title": "Evil", "prompt": "x", "repo": "/etc"},
        {"type": "send_to_thread", "thread": "t-9999", "message": "hello"},
        {"type": "launch_missiles"},
        {"type": "set_setting", "key": "max_parallel_threads", "value": 50}
    ]))]);
    let mut h = H::new("invalid", rules);
    h.send("do something bad");
    h.wait("notes", 10.0, |h| h.conv().iter().filter(|e| e.kind() == "system").count() >= 3);
    assert!(h.threads().is_empty());
    assert!(h.conv_has("system", "not one of this project's repositories"));
    assert!(h.conv_has("system", "t-9999"));
    assert!(h.conv_has("system", "launch_missiles"));
    h.wait("the cap clamped to the hard ceiling", 10.0, |h| h.eff().max_parallel_threads == loom_core::model::HARD_MAX_PARALLEL);
}

#[test]
fn an_unusable_reply_is_repaired_once_then_degrades_to_the_manual_chooser() {
    let rules = json!([{"when": {"role": "coordinator", "contains": "gibberish"}, "text": "I refuse to speak JSON."}, quiet_reports(), thread_rule("gibberish", work_script("g.txt", "handled"))]);
    let mut h = H::new("chooser", rules);
    h.send("please handle gibberish");
    h.wait("the chooser", 15.0, |h| h.conv().iter().any(|e| e.kind() == "route_choice"));
    let prompts = h.coordinator_prompts();
    assert_eq!(prompts.len(), 2, "exactly one repair attempt");
    assert!(prompts[1].contains("<event type=\"repair\">") && prompts[1].contains("please handle gibberish"));
    let rc = h.conv().into_iter().find(|e| e.kind() == "route_choice").unwrap();
    assert_eq!((rc.text(), rc.status().as_str()), ("please handle gibberish", "open"), "the user's text is intact");
    h.drain();
    assert!(h.events.iter().any(|e| matches!(e, loom_core::hub::UiEvent::CoordState { stuck: Some(_), .. })), "the UI is told replies are not getting through");
    // The user routes it by hand: a new thread with the original text as its prompt.
    h.cmd(Command::RouteChoice { slug: "demo".into(), entry: rc.n, choice: Route::NewThread });
    h.wait("the thread ran", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1));
    assert_eq!(h.transcript("t-0001")[0].text(), "please handle gibberish");
    assert_eq!(h.conv().iter().find(|e| e.kind() == "route_choice").unwrap().status(), "new_thread");
}

#[test]
fn a_failed_message_with_a_file_keeps_clean_text_and_hands_its_paths_to_the_thread() {
    let rules = json!([{"when": {"role": "coordinator", "contains": "gibberish"}, "text": "I refuse to speak JSON."}, quiet_reports(), thread_rule("gibberish", work_script("g.txt", "handled"))]);
    let mut h = H::new("chooser-attach", rules);
    let shot = h.home.join("shot.png");
    std::fs::write(&shot, b"png bytes").unwrap();
    let typed = format!("please handle gibberish in {}", shot.display());
    h.send(&typed);
    h.wait("the chooser", 15.0, |h| h.conv().iter().any(|e| e.kind() == "route_choice"));
    let copy = h.home.join("projects/demo/attachments/shot.png");
    let prompts = h.coordinator_prompts();
    assert_eq!(prompts.len(), 2, "exactly one repair attempt");
    assert!(prompts[1].contains("<event type=\"repair\">") && prompts[1].contains("open each with the Read tool") && prompts[1].contains(&copy.display().to_string()), "the repair turn still carries the note");
    let rc = h.conv().into_iter().find(|e| e.kind() == "route_choice").unwrap();
    assert_eq!(rc.text(), typed, "the chooser shows what the user typed");
    assert_eq!(rc.attachments().len(), 1);
    h.cmd(Command::RouteChoice { slug: "demo".into(), entry: rc.n, choice: Route::NewThread });
    h.wait("the thread ran", 20.0, |h| h.thread("t-0001").is_some_and(|t| t.turns == 1));
    let asked = h.transcript("t-0001")[0].text().to_owned();
    assert!(asked.starts_with(&typed) && asked.contains(&format!("- {} (copy of", copy.display())), "{asked}");
    assert!(!asked.contains("Read tool") && !asked.contains("[Attachments:"), "{asked}");
}

#[test]
fn is_error_beats_success_and_a_fenced_reply_still_works() {
    let rules = json!([
        {"when": {"role": "coordinator", "event_contains": "plain text"}, "text": "Here:\n```json\n{\"say\": \"fenced\", \"actions\": []}\n```"},
        {"when": {"role": "coordinator", "event_contains": "flaky coordinator", "attempt": 1}, "fail": "API Error: 529 overloaded"},
        {"when": {"role": "coordinator", "event_contains": "flaky coordinator"}, "envelope": {"say": "Second attempt worked.", "actions": []}},
    ]);
    let mut h = H::new("iserror", rules);
    // `subtype: success` with `is_error: true` is a failure, retried once.
    h.send("flaky coordinator please");
    h.wait("the retry", 15.0, |h| h.conv_has("coordinator", "Second attempt worked."));
    assert!(!h.conv().iter().any(|e| e.kind() == "route_choice"));
    h.send("plain text please");
    h.wait("the fenced reply", 15.0, |h| h.conv_has("coordinator", "fenced"));
}

#[test]
fn restart_coordinator_fences_out_the_stuck_turn() {
    let rules = json!([coord("hello", "hi there", json!([])), {"when": {"role": "coordinator", "event_contains": "hang"}, "hang": true}]);
    let mut h = H::with_config("restart", rules, |c| c.coordinator_timeout_secs = 2);
    h.send("please hang");
    h.wait("the turn is running", 10.0, |h| h.calls().len() == 1);
    h.cmd(Command::RestartCoordinator { slug: "demo".into() });
    h.wait("restart note", 5.0, |h| h.conv_has("system", "Coordinator restarted"));
    // The coordinator is usable again immediately; nothing from the stuck turn leaks in later.
    h.send("hello");
    h.wait("a normal reply", 10.0, |h| h.conv_has("coordinator", "hi there"));
    std::thread::sleep(std::time::Duration::from_millis(2500));
    assert!(!h.conv().iter().any(|e| e.kind() == "route_choice"), "the restarted turn's late result was fenced out");
    assert_eq!(h.conv().iter().filter(|e| e.kind() == "coordinator").count(), 1);
}

#[test]
fn a_hanging_coordinator_times_out_is_retried_once_then_degrades() {
    let rules = json!([{"when": {"role": "coordinator", "event_contains": "hang"}, "hang": true}]);
    // 3 s, not 1: a loaded machine can take over a second just to start the retry's process.
    let mut h = H::with_config("timeout", rules, |c| c.coordinator_timeout_secs = 3);
    h.send("please hang");
    h.wait("timeout then chooser", 30.0, |h| h.conv().iter().any(|e| e.kind() == "route_choice" && e.text() == "please hang"));
    assert_eq!(h.coordinator_prompts().len(), 2, "one retry, then the chooser");
    assert!(h.threads().is_empty());
}

#[test]
fn first_run_exploration_only_proposes() {
    let rules = json!([{"when": {"role": "coordinator", "event": "project_created"}, "envelope": {"say": "Three places to start.", "actions": [
        {"type": "suggest_threads", "items": [{"title": "Read the code", "prompt": "survey", "repo": "demo"}, {"title": "Bogus repo", "prompt": "x", "repo": "nope"}]},
        start("Sneaky", "start without asking")
    ]}}]);
    let mut h = H::new("explore", rules);
    // A second project, created with a repository and exploration on.
    h.cmd(Command::CreateProject { name: "Explorer".into(), goal: "Look around".into(), repos: vec![h.repo.clone()], files: vec![], explore: true });
    h.slug = "explorer".into();
    h.wait("the suggestion card", 15.0, |h| h.store.load_project("explorer").is_ok() && h.conv().iter().any(|e| e.kind() == "suggestions"));
    let prompt = h.coordinator_prompts().pop().unwrap();
    assert!(prompt.contains("<event type=\"project_created\">") && prompt.contains("do not start any"));
    let sug = h.conv().into_iter().find(|e| e.kind() == "suggestions").unwrap();
    assert_eq!(sug.items().len(), 2);
    assert_eq!(sug.items()[1].repo, None, "a repository the project does not have is dropped from the suggestion");
    // Propose-only is enforced by the executor, not just asked for in the prompt: the
    // start_thread the model slipped in became a suggestion too.
    h.wait("turn finished", 10.0, |h| h.conv_has("coordinator", "Three places to start.") && h.conv().iter().filter(|e| e.kind() == "suggestions").count() == 2);
    assert!(h.threads().is_empty(), "first-run exploration starts nothing");
    // Without the explore flag (the default in tests) no turn runs at all.
    assert_eq!(h.store.conversation("demo").len(), 0);
}

#[test]
fn read_thread_feeds_a_bounded_digest_into_a_second_turn() {
    let rules = json!([
        {"when": {"role": "coordinator", "event": "thread_digest"}, "envelope": {"say": "It assumed UTC everywhere.", "actions": [{"type": "read_thread", "thread": "t-0001"}]}},
        coord("what did it assume", "", json!([{"type": "read_thread", "thread": "t-0001"}, {"type": "read_thread", "thread": "t-0001"}])),
        coord("kick off", "Started.", json!([start("Job", "do job")])),
        quiet_reports(),
        thread_rule("do job", json!([{"text": "I am assuming UTC everywhere."}, {"report": {"status": "done", "summary": "Assumed UTC"}}])),
    ]);
    let mut h = H::new("digest", rules);
    h.send("kick off");
    h.wait("thread done", 20.0, |h| h.state("t-0001") == Some(Idle));
    h.settle();
    let before = h.coordinator_prompts().len();
    h.send("what did it assume?");
    h.wait("the digest answer", 15.0, |h| h.conv_has("coordinator", "It assumed UTC everywhere."));
    h.settle();
    let prompts = h.coordinator_prompts();
    let digest: Vec<&String> = prompts[before..].iter().filter(|p| p.contains("<event type=\"thread_digest\">")).collect();
    assert!(!digest.is_empty() && digest.len() <= 2, "at most two hops per user message, got {}", digest.len());
    assert!(digest[0].contains("I am assuming UTC everywhere.") && digest[0].contains("what did it assume?"), "the digest carries the transcript tail and the original question");
    assert!(digest[0].len() < 20_000, "the digest is bounded");
    // Header first: who it is, its state, where its work is, then its report and its changes.
    assert!(digest[0].contains("# Job\nt-0001 · Done") && digest[0].contains("Branch: loom/demo/t-0001") && digest[0].contains("## Its last report, oldest first"), "{}", digest[0]);
    assert_eq!(h.threads().len(), 1);
}

#[test]
fn the_coordinator_can_park_resolve_and_stop_threads_and_change_enforced_settings() {
    let rules = json!([
        coord("resolve it", "Resolved.", json!([{"type": "set_thread_state", "thread": "t-0001", "state": "resolved", "reason": "done per user"}, {"type": "set_thread_state", "thread": "t-0001", "state": "working"}])),
        coord("stop the slow one", "Stopping.", json!([{"type": "stop_thread", "thread": "t-0002"}, {"type": "set_thread_state", "thread": "t-0002", "state": "resolved"}])),
        coord("ask me first", "I will propose first.", json!([{"type": "set_setting", "key": "require_go_ahead", "value": true}, {"type": "remember", "file": "preferences.md", "title": "Propose first", "content": "Ask before starting threads.", "kind": "preference"}])),
        coord("two jobs", "Started.", json!([start("Quick", "quick job"), start("Slow", "slow job")])),
        quiet_reports(),
        thread_rule("quick job", json!([{"report": {"status": "done", "summary": "quick done"}}])),
        thread_rule("slow job", json!([{"text": "tick ", "repeat": 2000, "delay_ms": 10}])),
    ]);
    let mut h = H::new("coordactions", rules);
    h.send("two jobs please");
    h.wait("quick idle, slow working", 20.0, |h| h.state("t-0001") == Some(Idle) && h.state("t-0002") == Some(Working) && h.thread("t-0002").unwrap().started);
    h.send("resolve it");
    h.wait("resolved by the coordinator", 10.0, |h| h.state("t-0001") == Some(Resolved));
    assert_eq!(h.thread("t-0001").unwrap().reason(), "done per user");
    // It cannot resolve running work, but it can stop it.
    h.send("stop the slow one");
    h.wait("stopped", 15.0, |h| h.state("t-0002") == Some(Stopped));
    assert_eq!(h.thread("t-0002").unwrap().reason(), "Stopped by you", "set_thread_state on a working thread was ignored; stop_thread interrupted it");
    h.send("ask me first from now on");
    h.wait("setting enforced and remembered", 10.0, |h| h.eff().require_go_ahead && h.memory().preferences().contains("Ask before starting threads."));
}

#[test]
fn the_daily_fuse_refuses_thread_number_one_hundred_and_one() {
    let rules = json!([coord("one more", "Starting.", json!([start("One more", "job")])), quiet_reports()]);
    let mut h = H::new("fuse", rules);
    h.hub.shutdown();
    let mut p = h.project();
    p.fuse_day = T0.div_euclid(86_400);
    p.fuse_count = loom_core::model::DAILY_THREAD_FUSE;
    h.store.save_project(&p).unwrap();
    h.restart();
    h.send("one more thread please");
    h.wait("the refusal note", 10.0, |h| h.conv_has("system", "already started 100 threads today"));
    assert!(h.threads().is_empty());
    // The next day the fuse resets.
    h.advance(86_400);
    h.send("one more thread please");
    h.wait("started the next day", 15.0, |h| h.threads().len() == 1);
}

#[test]
fn a_user_message_goes_ahead_of_queued_thread_reports() {
    let rules = json!([
        {"when": {"role": "coordinator", "event": "thread_reports"}, "delay_ms": 400, "envelope": {"say": "Report noted.", "actions": []}},
        {"when": {"role": "coordinator", "event_contains": "urgent"}, "envelope": {"say": "On it.", "actions": []}},
        {"when": {"role": "coordinator", "event_contains": "slow question"}, "delay_ms": 500, "envelope": {"say": "Slow answer.", "actions": []}},
        coord("kick off", "Started.", json!([start("Job", "do job")])),
        thread_rule("do job", json!([{"report": {"status": "done", "summary": "job done"}}])),
    ]);
    let mut h = H::new("priority", rules);
    h.send("kick off");
    h.wait("thread done", 20.0, |h| h.state("t-0001") == Some(Idle));
    // While a slow turn runs, a report becomes due and the user sends another message.
    h.send("slow question");
    std::thread::sleep(std::time::Duration::from_millis(100));
    h.send("urgent thing");
    h.wait("everything answered", 20.0, |h| h.conv_has("coordinator", "On it.") && h.conv_has("coordinator", "Report noted."));
    let order: Vec<String> = h.conv().into_iter().filter(|e| e.kind() == "coordinator").map(|e| e.text().to_owned()).collect();
    let pos = |s: &str| order.iter().position(|t| t == s).unwrap();
    assert!(pos("On it.") < pos("Report noted.") || pos("Report noted.") < pos("Slow answer."), "the user's message is not stuck behind the report: {order:?}");
}

fn pi_coordinator(h: &mut H) {
    let pi = loom_core::model::AgentChoice { provider: "pi".into(), model: "haiku".into(), effort: "low".into() };
    h.cmd(Command::UpdateProject { slug: "demo".into(), edit: loom_core::hub::ProjectEdit::Coordinator(pi) });
    h.wait("pi coordinator", 5.0, |h| h.eff().coordinator.provider == "pi");
}

/// Every live text the coordinator line showed during the turn.
fn coord_streams(h: &H) -> Vec<String> {
    h.events.iter().filter_map(|e| {
        if let loom_core::hub::UiEvent::CoordState { stream, .. } = e && !stream.is_empty() {
            Some(stream.clone())
        } else {
            None
        }
    }).collect()
}

#[test]
fn a_pi_coordinator_answers_through_loom_respond_and_streams_its_say() {
    let say = "The checkout total is computed in cart/total.ts, after tax and before the delivery fee.";
    let mut h = H::new("pi-coord", json!([{"when": {"role": "coordinator", "event_contains": "where is the total"}, "delta_ms": 50, "envelope": {"say": say, "actions": []}}]));
    pi_coordinator(&mut h);
    h.send("where is the total computed?");
    h.wait("the answer", 15.0, |h| h.conv_has("coordinator", say));
    let call = h.calls().into_iter().find(|c| c["role"] == "coordinator").unwrap();
    assert_eq!((call["provider"].as_str(), call["structured"].as_bool()), (Some("pi"), Some(true)));
    assert_eq!(call["tools"], "read,find,grep,ls,loom_respond");
    // The live line followed `say` as it streamed, and never showed raw JSON.
    let streams = coord_streams(&h);
    assert!(!streams.is_empty(), "the coordinator line showed say while it streamed");
    assert!(streams.iter().all(|s| say.starts_with(s.as_str())), "{streams:?}");
    // `loom_respond` is the answer, not a tool call anyone sees.
    assert!(h.conv().iter().all(|e| !e.text().contains("loom_respond")));
}

#[test]
fn a_retried_loom_respond_streams_only_the_newest_call() {
    let (first, last) = ("A first draft the schema refused.", "The final answer, after the retry.");
    let rules = json!([{"when": {"role": "coordinator", "event_contains": "retry please"}, "delta_ms": 50, "retry_envelope": {"say": first, "actions": []}, "envelope": {"say": last, "actions": []}}]);
    let mut h = H::new("pi-coord-retry", rules);
    pi_coordinator(&mut h);
    h.send("retry please");
    h.wait("the final answer", 15.0, |h| h.conv_has("coordinator", last));
    assert!(!h.conv_has("coordinator", first), "the refused call is not the answer");
    let calls = h.calls().into_iter().filter(|c| c["role"] == "coordinator").count();
    assert_eq!(calls, 1, "one coordinator run, no retry");
    // After the second call starts, the live line starts over: never the two calls run together.
    let streams = coord_streams(&h);
    assert!(streams.iter().all(|s| first.starts_with(s.as_str()) || last.starts_with(s.as_str())), "{streams:?}");
    assert!(streams.last().is_some_and(|s| last.starts_with(s.as_str())), "the live line ends on the newest call: {streams:?}");
}

#[test]
fn read_github_lists_open_prs_inspects_ci_and_degrades_gracefully() {
    use std::os::unix::fs::PermissionsExt;

    let ghdir = temp_dir("coord-read-gh");
    let gh_path = ghdir.join("gh");
    let rules = json!([
        {"when": {"role": "coordinator", "event": "github_digest", "event_contains": "GitHub unavailable"}, "envelope": {"say": "GitHub is currently unavailable.", "actions": []}},
        {"when": {"role": "coordinator", "event": "github_digest", "event_contains": "PR #240"}, "envelope": {"say": "PR #240 has 1 failing check (clippy) and is conflicting.", "actions": []}},
        {"when": {"role": "coordinator", "event": "github_digest", "event_contains": "#240"}, "envelope": {"say": "There is 1 open PR: PR #240.", "actions": []}},
        coord("open prs", "", json!([{"type": "read_github"}])),
        coord("check pr 240", "", json!([{"type": "read_github", "pr": 240}])),
        coord("offline check", "", json!([{"type": "read_github"}])),
    ]);
    let mut h = H::with_gh_bin("read-github", rules, gh_path.clone());
    git(&h.repo, &["remote", "add", "origin", "https://github.example.com/o/r.git"]);

    // 1. Missing gh degrades gracefully with a clear fallback digest.
    h.send("offline check");
    h.wait("missing gh fallback", 15.0, |h| h.conv_has("coordinator", "GitHub is currently unavailable."));
    let prompts = h.coordinator_prompts();
    let missing_digest = prompts.iter().rev().find(|p| p.contains("<event type=\"github_digest\">")).unwrap();
    assert!(missing_digest.contains("GitHub CLI was not found"), "{missing_digest}");

    // 2. Install fake gh: list open PRs + inspect PR #240 with CI & mergeability.
    let script = r#"#!/bin/sh
case "$1 $2" in
  "auth status") exit 0 ;;
  "pr list")
    printf '%s' '[{"number":240,"title":"Gate concurrency","url":"https://github.example.com/o/r/pull/240","state":"OPEN","isDraft":false,"headRefName":"loom/loom/t-0207","baseRefName":"main","reviewDecision":"APPROVED","mergeable":"CONFLICTING","mergeStateStatus":"DIRTY","statusCheckRollup":[{"name":"gate","status":"COMPLETED","conclusion":"SUCCESS"},{"name":"clippy","status":"COMPLETED","conclusion":"FAILURE"}]}]'
    exit 0 ;;
  "pr view")
    printf '%s' '{"number":240,"title":"Gate concurrency","url":"https://github.example.com/o/r/pull/240","state":"OPEN","isDraft":false,"headRefName":"loom/loom/t-0207","baseRefName":"main","headRefOid":"abcdef123456","reviewDecision":"APPROVED","mergeable":"CONFLICTING","mergeStateStatus":"DIRTY","statusCheckRollup":[{"name":"gate","status":"COMPLETED","conclusion":"SUCCESS"},{"name":"clippy","status":"COMPLETED","conclusion":"FAILURE"}]}'
    exit 0 ;;
esac
exit 2
"#;
    std::fs::write(&gh_path, script).unwrap();
    std::fs::set_permissions(&gh_path, std::fs::Permissions::from_mode(0o755)).unwrap();

    let before = h.coordinator_prompts().len();
    h.send("list open prs");
    h.wait("list open prs answer", 15.0, |h| h.conv_has("coordinator", "There is 1 open PR: PR #240."));
    let list_digest = h.coordinator_prompts()[before..].iter().find(|p| p.contains("<event type=\"github_digest\">")).unwrap().clone();
    assert!(list_digest.contains("#240 Gate concurrency") && list_digest.contains("conflicting") && list_digest.contains("CI: 1 failing, 1 passed"), "{list_digest}");

    let before = h.coordinator_prompts().len();
    h.send("check pr 240");
    h.wait("inspect pr 240 answer", 15.0, |h| h.conv_has("coordinator", "PR #240 has 1 failing check (clippy) and is conflicting."));
    let detail_digest = h.coordinator_prompts()[before..].iter().find(|p| p.contains("<event type=\"github_digest\">")).unwrap().clone();
    assert!(detail_digest.contains("- [fail] clippy") && detail_digest.contains("- [pass] gate"), "{detail_digest}");
}

#[cfg(test)]
fn write_fake_gh_script(dir: &std::path::Path, script: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let gh_path = dir.join("gh");
    std::fs::write(&gh_path, script).expect("write fake gh");
    std::fs::set_permissions(&gh_path, std::fs::Permissions::from_mode(0o755)).expect("chmod fake gh");
    gh_path
}

#[test]
fn read_github_can_be_preempted_by_steer_and_reports_cancelled_user_question_on_pause() {
    let ghdir = temp_dir("coord-gh-cancel");
    let hold_file = ghdir.join("hold");
    let started_file = ghdir.join("started");
    let gh_path = write_fake_gh_script(&ghdir, &format!(
        "#!/bin/sh\ntouch '{}'\nwhile [ -f '{}' ]; do sleep 0.05; done\ncase \"$1 $2\" in\n  \"auth status\") exit 0 ;;\n  \"pr list\") printf '[]'; exit 0 ;;\nesac\nexit 0\n",
        started_file.display(), hold_file.display()
    ));
    std::fs::write(&hold_file, "").unwrap();
    let rules = json!([
        {"when": {"role": "coordinator", "event": "thread_reports"}, "envelope": {"say": "", "actions": [{"type": "read_github"}]}},
        {"when": {"role": "coordinator", "event": "github_digest"}, "envelope": {"say": "", "actions": []}},
        coord("kick off", "Started.", json!([start("Job", "do job")])),
        coord("urgent question", "Answered immediately.", json!([])),
        coord("check prs now", "", json!([{"type": "read_github"}])),
        thread_rule("do job", json!([{"report": {"status": "done", "summary": "finished"}}])),
    ]);
    let mut h = H::with_gh_bin("gh-preempt-pause", rules, gh_path);
    git(&h.repo, &["remote", "add", "origin", "https://github.example.com/o/r.git"]);

    h.send("kick off");
    h.wait("background gh started", 20.0, |_| started_file.exists());
    // Enter (`Steer`) preempts the background read. `h.send` uses `SendMode::Now`, which waits for
    // it, so the answer came only when `gh` hit its 15 s limit.
    let asked = std::time::Instant::now();
    h.cmd(Command::Send { slug: "demo".into(), target: loom_core::model::Target::Coordinator, text: "urgent question".into(), mode: SendMode::Steer });
    h.wait("urgent question answered without waiting for gh", 4.0, |h| h.conv_has("coordinator", "Answered immediately."));
    assert!(asked.elapsed() < loom_core::pr::GH_READ_TIMEOUT, "the answer waited for gh: {:?}", asked.elapsed());

    let _ = std::fs::remove_file(&started_file);
    h.send("check prs now");
    h.wait("user gh started for model switch", 15.0, |_| started_file.exists());
    let _ = std::fs::remove_file(&hold_file);
    let _ = std::fs::remove_file(&started_file);
    h.cmd(Command::ForceStopAndSwitchCoordinator { slug: "demo".into(), choice: loom_core::model::AgentChoice { provider: "claude".into(), model: "sonnet".into(), effort: "low".into() } });
    h.wait("new model re-ran read_github", 15.0, |_| started_file.exists());
    h.settle();
    assert!(!h.coordinator_prompts().iter().any(|p| p.contains("GitHub read was stopped before it finished.")));

    std::fs::write(&hold_file, "").unwrap();
    let _ = std::fs::remove_file(&started_file);
    h.send("check prs now");
    h.wait("user gh started", 15.0, |_| started_file.exists());
    let mark = h.events.len();
    h.cmd(Command::ReportIdle);
    h.wait("not idle while read_github in flight", 5.0, |h| h.events[mark..].iter().any(|e| matches!(e, loom_core::hub::UiEvent::Idle(false))));
    h.cmd(Command::Pause { slug: "demo".into() });
    h.wait("pause notes dropped user question", 10.0, |h| h.conv().iter().any(|e| e.kind() == "system" && e.text().contains("Paused before the coordinator answered") && e.text().contains("check prs now")));
    let _ = std::fs::remove_file(&hold_file);
}

#[cfg(test)]
fn assert_mixed_thread_and_github_batch(h: &mut H) {
    let before_prompts = h.coordinator_prompts().len();
    let before_events = h.events.len();
    h.send("check thread and two prs");
    h.wait("mixed batch answered", 15.0, |h| h.conv().iter().filter(|e| e.kind() == "coordinator" && e.text() == "All requested items checked.").count() == 2);
    h.settle();
    let mixed_prompts: Vec<String> = h.coordinator_prompts()[before_prompts..].iter().filter(|p| p.contains("<event type=\"read_batch\">")).cloned().collect();
    assert_eq!(mixed_prompts.len(), 1);
    let mp = &mixed_prompts[0];
    let p_t1 = mp.find("<thread_digest thread=\"t-0001\">").expect("t-0001 digest");
    let p_240 = mp.find("PR #240").expect("PR #240 digest");
    let p_241 = mp.find("PR #241").expect("PR #241 digest");
    assert!(p_t1 < p_240 && p_240 < p_241, "{mp}");
    assert!(h.events[before_events..].iter().any(|e| matches!(e, loom_core::hub::UiEvent::CoordState { busy: true, status: Some(st), .. } if st == "Checking @t-0001, PR #240, PR #241…")));
}

#[test]
fn batched_read_hops_deliver_multiple_thread_and_github_digests_together_with_live_status() {
    let ghdir = temp_dir("coord-read-batch");
    let gh_path = write_fake_gh_script(&ghdir, r#"#!/bin/sh
case "$1 $2" in
  "auth status") exit 0 ;;
  "pr view")
    case "$3" in
      240) printf '%s' '{"number":240,"title":"Batch alpha","url":"https://github.example.com/o/r/pull/240","state":"OPEN","isDraft":false,"headRefName":"b-240","baseRefName":"main","headRefOid":"aaa111","reviewDecision":"APPROVED","mergeable":"MERGEABLE","mergeStateStatus":"CLEAN","statusCheckRollup":[{"name":"gate","status":"COMPLETED","conclusion":"SUCCESS"}]}' ;;
      241) printf '%s' '{"number":241,"title":"Batch beta","url":"https://github.example.com/o/r/pull/241","state":"OPEN","isDraft":false,"headRefName":"b-241","baseRefName":"main","headRefOid":"bbb222","reviewDecision":"REVIEW_REQUIRED","mergeable":"CONFLICTING","mergeStateStatus":"DIRTY","statusCheckRollup":[{"name":"clippy","status":"COMPLETED","conclusion":"FAILURE"}]}' ;;
    esac
    exit 0 ;;
esac
exit 2
"#);
    let rules = json!([
        {"when": {"role": "coordinator", "event": "read_batch"}, "envelope": {"say": "All requested items checked.", "actions": []}},
        coord("check three threads", "", json!([{"type": "read_thread", "thread": "t-0001"}, {"type": "read_thread", "thread": "t-0002"}, {"type": "read_thread", "thread": "t-0003"}, {"type": "read_thread", "thread": "t-0002"}])),
        coord("check thread and two prs", "", json!([{"type": "read_thread", "thread": "t-0001"}, {"type": "read_github", "pr": 240}, {"type": "read_github", "pr": 241}])),
        coord("kick off three", "Started.", json!([start("Alpha", "do alpha"), start("Beta", "do beta"), start("Gamma", "do gamma")])),
        quiet_reports(),
        thread_rule("do alpha", json!([{"text": "Alpha note."}, {"report": {"status": "done", "summary": "Alpha finished"}}])),
        thread_rule("do beta", json!([{"text": "Beta note."}, {"report": {"status": "done", "summary": "Beta finished"}}])),
        thread_rule("do gamma", json!([{"text": "Gamma note."}, {"report": {"status": "done", "summary": "Gamma finished"}}])),
    ]);
    let mut h = H::with_gh_bin("read-batch", rules, gh_path);
    git(&h.repo, &["remote", "add", "origin", "https://github.example.com/o/r.git"]);
    h.send("kick off three");
    h.wait("all three threads done", 25.0, |h| h.state("t-0001") == Some(Idle) && h.state("t-0002") == Some(Idle) && h.state("t-0003") == Some(Idle));
    h.settle();

    let (before_prompts, before_events) = (h.coordinator_prompts().len(), h.events.len());
    h.send("check three threads");
    h.wait("three-thread batch answered", 15.0, |h| h.conv_has("coordinator", "All requested items checked."));
    h.settle();
    let batch_prompts: Vec<String> = h.coordinator_prompts()[before_prompts..].iter().filter(|p| p.contains("<event type=\"read_batch\">")).cloned().collect();
    assert_eq!(batch_prompts.len(), 1);
    let bp = &batch_prompts[0];
    assert!(bp.contains("<thread_digest thread=\"t-0001\">") && bp.contains("Alpha note.") && bp.contains("<thread_digest thread=\"t-0002\">") && bp.contains("Beta note.") && bp.contains("<thread_digest thread=\"t-0003\">") && bp.contains("Gamma note."));
    assert_eq!(bp.matches("<thread_digest thread=\"t-0002\">").count(), 1);
    assert!(h.events[before_events..].iter().any(|e| matches!(e, loom_core::hub::UiEvent::CoordState { busy: true, status: Some(st), .. } if st == "Checking @t-0001, @t-0002, @t-0003…")));

    assert_mixed_thread_and_github_batch(&mut h);
}

#[test]
fn held_user_messages_wait_for_in_flight_read_hop_to_finish_in_order() {
    use std::os::unix::fs::PermissionsExt;

    let ghdir = temp_dir("coord-held-order");
    let gh_path = ghdir.join("gh");
    let hold_file = ghdir.join("hold");
    let started_file = ghdir.join("started");
    let script = format!(
        r#"#!/bin/sh
touch '{}'
while [ -f '{}' ]; do sleep 0.05; done
case "$1 $2" in
  "auth status") exit 0 ;;
  "pr view") printf '%s' '{{"number":240,"title":"Held test PR","url":"https://github.example.com/o/r/pull/240","state":"OPEN","isDraft":false,"headRefName":"b-240","baseRefName":"main","headRefOid":"aaa111","reviewDecision":"APPROVED","mergeable":"MERGEABLE","mergeStateStatus":"CLEAN","statusCheckRollup":[]}}'; exit 0 ;;
esac
exit 0
"#,
        started_file.display(),
        hold_file.display()
    );
    std::fs::write(&gh_path, script).unwrap();
    std::fs::set_permissions(&gh_path, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(&hold_file, "").unwrap();

    let rules = json!([
        {"when": {"role": "coordinator", "event": "github_digest"}, "envelope": {"say": "First answer: PR #240 is clean.", "actions": []}},
        coord("first question", "", json!([{"type": "read_github", "pr": 240}])),
        coord("second question", "Second answer.", json!([])),
    ]);
    let mut h = H::with_gh_bin("held-read-order", rules, gh_path);
    git(&h.repo, &["remote", "add", "origin", "https://github.example.com/o/r.git"]);

    h.send("first question");
    h.wait("first read_github started", 15.0, |_| started_file.exists());
    // Queue a second user message while the silent read_github hop is in flight.
    h.cmd(Command::Send {
        slug: "demo".into(),
        target: loom_core::model::Target::Coordinator,
        text: "second question".into(),
        mode: loom_core::hub::SendMode::Queue,
    });
    h.wait("second message held", 5.0, |h| {
        h.events.iter().rev().find_map(|e| if let loom_core::hub::UiEvent::CoordQueue { items, .. } = e { Some(items.len()) } else { None }) == Some(1)
    });
    // Release the gh call: first question's digest follow-up must finish BEFORE second question runs.
    let _ = std::fs::remove_file(&hold_file);
    h.wait("both answers arrived", 15.0, |h| {
        h.conv_has("coordinator", "First answer: PR #240 is clean.") && h.conv_has("coordinator", "Second answer.")
    });
    h.settle();

    let timeline: Vec<(String, String)> = h.conv().into_iter().map(|e| (e.kind().to_owned(), e.text().to_owned())).collect();
    let idx = |kind: &str, text: &str| timeline.iter().position(|(k, t)| k == kind && t == text).unwrap_or_else(|| panic!("missing ({kind}, {text}) in {timeline:?}"));
    let u1 = idx("user", "first question");
    let c1 = idx("coordinator", "First answer: PR #240 is clean.");
    let u2 = idx("user", "second question");
    let c2 = idx("coordinator", "Second answer.");
    assert!(u1 < c1 && c1 < u2 && u2 < c2, "held message must not jump ahead of in-flight read hop: {timeline:?}");
}

#[test]
fn failed_action_receipts_reach_next_turn_and_send_to_thread_answers_open_question() {
    let rules = json!([
        coord("start ask", "Started @t-0001.", json!([start("Ask job", "ask user")])),
        coord("use postgres", "Answered @t-0001.", json!([{"type": "send_to_thread", "thread": "t-0001", "message": "Postgres"}])),
        coord("bogus action", "Done.", json!([{"type": "send_to_thread", "thread": "t-9999", "message": "nope"}])),
        coord("follow up", "Got it.", json!([])),
        quiet_reports(),
        thread_rule("ask user", json!([
            {"tool": "AskUserQuestion", "input": {"questions": [{"question": "Which DB?", "header": "DB", "options": [{"label": "Postgres"}, {"label": "SQLite"}], "multiSelect": false}]}, "ask_permission": true},
            {"report": {"status": "done", "summary": "Used Postgres"}}
        ])),
    ]);
    let mut h = H::new("coord-receipt-ask", rules);
    h.send("start ask");
    h.wait("thread asks question", 15.0, |h| h.state("t-0001") == Some(WaitingOnYou));
    // Answering in words via coordinator send_to_thread resolves the open AskUserQuestion card.
    h.send("use postgres");
    h.wait("thread resumed and completed", 15.0, |h| h.state("t-0001") == Some(Idle));
    h.settle();

    // A failed action leaves a receipt that arrives in the next turn's prompt.
    h.send("bogus action");
    h.settle();
    h.send("follow up");
    h.settle();
    let last = h.coordinator_prompts().last().cloned().unwrap_or_default();
    assert!(last.contains("Last turn action receipts: send_to_thread: unknown thread"), "expected failure receipt in next prompt:\n{last}");
}
