//! UX review PR B, driven: Done is not Merged on Review (F1), typing is never lost (F3), and every
//! press answers on its own frame (F5): a sent message, Review, Merge, a permission card and a
//! thread opened cold.

mod common;
use common::*;
use loom_app::bridge::{Boot, initial_state};
use loom_app::state::{Screen, UiState};
use loom_core::hub::{Command, SendMode};
use loom_core::model::{StateKind, ThreadState};
use rune::{App, Env, Runtime};
use serde_json::json;

#[cfg(test)]
fn boot_scene(name: &str) -> Runtime<UiState> {
    let f = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == name).expect("named scene").1;
    let mut rt = App::new(loom_app::spec())
        .init(move || {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            f(&mut s);
            s
        })
        .headless_runtime((1280.0, 800.0), Env::new(true, 2.0));
    rt.frame(0.0);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    rt
}

fn merge_live(rt: &Runtime<UiState>) -> bool {
    rt.elements().iter().any(|e| e.key.as_deref() == Some("review-merge") && e.focusable)
}

fn local_entries(rt: &Runtime<UiState>) -> Vec<String> {
    rt.state.view().map(|v| v.conv.iter().filter(|e| loom_app::state::is_local_entry(e)).map(|e| e.text().to_owned()).collect()).unwrap_or_default()
}

// ---- F1: Done is not Merged ------------------------------------------------------------------

#[test]
fn a_thread_marked_done_without_landing_says_so_and_keeps_merge() {
    let mut rt = boot_scene("review-marked-done");
    assert_eq!(text_under(&rt, "review-merge").trim(), "Merge locally");
    assert!(merge_live(&rt), "a done thread that never landed can still be merged");
    assert_eq!(text_under(&rt, "review-state").trim(), "Done · unmerged");

    // Its branch reaches the base (outside Loom): now it is Merged, and the button says so.
    rt.update(|s, _| {
        let t = s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0001").unwrap();
        t.git.landed = true;
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(text_under(&rt, "review-merge").trim(), "Merged");
    assert!(!merge_live(&rt));
    assert_eq!(text_under(&rt, "review-state").trim(), "Merged");

    // A pull request merged on GitHub is merged too, even before the base has it.
    rt.update(|s, _| {
        let t = s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0001").unwrap();
        t.git.landed = false;
        t.pr = Some(serde_json::from_value(json!({"number": 7, "url": "https://example.invalid/pr/7", "state": "merged"})).unwrap());
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(text_under(&rt, "review-merge").trim(), "Merged");
}

#[test]
fn review_stays_reachable_for_a_done_code_thread() {
    let mut rt = boot_scene("thread-open");
    // Marked done with commits that never landed: Review stays the strip's filled button.
    rt.update(|s, _| {
        let t = s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0001").unwrap();
        t.state = ThreadState::from_old(StateKind::Resolved, "Marked done");
        t.git.ahead = 2;
        t.git.landed = false;
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "thread-review"), "Review shows for a done thread whose work did not land");

    // Landed: Review leaves the strip, and the thread menu still has it.
    rt.update(|s, _| {
        let t = s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0001").unwrap();
        t.git.landed = true;
        t.state = ThreadState::from_old(t.state.kind(), "Merged");
    });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "thread-review"));
    click(&mut rt, "thread-menu");
    pump_until(&mut rt, 2.0, "the thread menu", |rt| has(rt, "thread-menu-review"));
    click(&mut rt, "thread-menu-review");
    // Review answers on this frame: its header and Back, before any diff.
    assert_eq!(rt.state.screen, Screen::Review);
    assert!(has(&rt, "review-back") && has(&rt, "review-loading"), "the Review page shows at once");
}

// ---- F3: no lost typing ----------------------------------------------------------------------

#[test]
fn send_again_sends_the_unfinished_message_and_then_goes() {
    let mut rt = boot_scene("conv-send-again");
    let n = rt.state.view().unwrap().conv.last().unwrap().n;
    let key = format!("entry:{n}:send-again");
    assert!(has(&rt, &key));
    click(&mut rt, &key);
    // Sent at once as a normal message, drawn on this frame; Send again is gone.
    assert_eq!(local_entries(&rt), vec!["Split the checkout total fix into its own pull request.".to_owned()]);
    assert!(!has(&rt, &key), "a later message with the same words hides Send again");
    assert!(rt.state.draft.text.is_empty(), "the composer is untouched");

    // A line with nothing to send again offers nothing.
    rt.update(|s, _| {
        let v = s.view_mut().unwrap();
        let e = v.conv.iter_mut().find(|e| e.n == n).unwrap();
        if let loom_core::model::ConvBody::System { interrupted, .. } = &mut e.body {
            *interrupted = None;
        }
    });
    rt.frame(1.0 / 60.0);
    assert!(!loom_app::view::conversation::send_again_offered(&rt.state.view().unwrap().conv, rt.state.view().unwrap().conv.iter().position(|e| e.n == n).unwrap()));
}

#[test]
fn a_thread_draft_survives_switching_threads() {
    let mut rt = boot_scene("thread-open");
    rt.update(|s, _| {
        s.open_thread("t-0001");
        s.thread_draft = rune::TextEdit::new("first thread words");
        // Reopening the same thread keeps it.
        s.open_thread("t-0001");
    });
    assert_eq!(rt.state.thread_draft.text, "first thread words");
    rt.update(|s, _| s.open_thread("t-0002"));
    assert!(rt.state.thread_draft.text.is_empty(), "another thread starts with its own (empty) draft");
    rt.update(|s, _| {
        s.thread_draft = rune::TextEdit::new("second thread words");
        s.open_thread = None;
    });
    // Back on the coordinator and into the first thread again: its words are back.
    rt.update(|s, _| s.open_thread("t-0001"));
    assert_eq!(rt.state.thread_draft.text, "first thread words");
    let drafts = rt.state.drafts();
    let slug = rt.state.current.clone().unwrap();
    assert_eq!(drafts.threads[&slug]["t-0001"], "first thread words");
    assert_eq!(drafts.threads[&slug]["t-0002"], "second thread words");
}

#[test]
fn a_sent_message_shows_at_once_and_a_refused_one_comes_back() {
    let f = Fake::new("truth-send", json!([coord("hello there", "Hi.", json!([])), quiet_reports()]));
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    click(&mut rt, "composer-input");
    type_text(&mut rt, "hello there");
    enter(&mut rt);
    // Frame 1: the composer is empty and the message is on screen, once. It is marked as sending,
    // unless the hub's copy came in with this same frame.
    assert!(rt.state.draft.text.is_empty());
    let sent: Vec<_> = rt.state.view().unwrap().conv.iter().filter(|e| e.text() == "hello there").cloned().collect();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(has(&rt, &format!("entry:{}", sent[0].n)));
    assert_eq!(has(&rt, &format!("entry:{}:sending", sent[0].n)), loom_app::state::is_local_entry(&sent[0]));
    // The hub's copy replaces it: one bubble, never two.
    pump_until(&mut rt, 10.0, "the hub's copy", |rt| local_entries(rt).is_empty() && rt.state.view().unwrap().conv.iter().any(|e| matches!(e.body, loom_core::model::ConvBody::User { .. }) && e.text() == "hello there"));
    assert_eq!(rt.state.view().unwrap().conv.iter().filter(|e| matches!(e.body, loom_core::model::ConvBody::User { .. }) && e.text() == "hello there").count(), 1);

    // A paused project refuses messages: the words go back into the composer.
    let slug = rt.state.current.clone().unwrap();
    rt.update(move |s, _| s.send(Command::Pause { slug: slug.clone() }));
    pump_until(&mut rt, 10.0, "paused", |rt| rt.state.project().is_some_and(|p| p.status == loom_core::model::ProjectStatus::Paused));
    rt.update(|s, _| {
        s.draft = rune::TextEdit::new("please do not lose me");
        s.submit(SendMode::Steer);
    });
    assert_eq!(local_entries(&rt), vec!["please do not lose me".to_owned()]);
    pump_until(&mut rt, 10.0, "the draft restored", |rt| rt.state.draft.text == "please do not lose me" && local_entries(rt).is_empty());
    assert!(!rt.state.view().unwrap().conv.iter().any(|e| e.text() == "please do not lose me"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn unsent_drafts_come_back_after_a_restart() {
    let f = Fake::new("truth-drafts", json!([
        coord("two threads", "Started two.", json!([
            {"type": "start_thread", "title": "First", "prompt": "first work", "kind": "research"},
            {"type": "start_thread", "title": "Second", "prompt": "second work", "kind": "research"}
        ])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "work"}, "script": [{"report": {"status": "done", "summary": "ok"}}]},
    ]));
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    send_message(&mut rt, "start two threads");
    pump_until(&mut rt, 20.0, "two threads", |rt| rt.state.thread("t-0002").is_some());
    rt.update(|s, _| {
        s.open_thread("t-0001");
        s.thread_draft = rune::TextEdit::new("for the first thread");
        s.open_thread("t-0002");
        s.thread_draft = rune::TextEdit::new("for the second thread");
        s.open_thread = None;
        s.draft = rune::TextEdit::new("for the coordinator");
    });
    loom_app::bridge::shutdown(&mut rt.state);
    drop(rt);

    let mut rt = f.boot();
    pump_until(&mut rt, 10.0, "the coordinator draft back", |rt| rt.state.draft.text == "for the coordinator" && rt.state.current.is_some());
    pump_until(&mut rt, 10.0, "threads listed", |rt| rt.state.thread("t-0002").is_some());
    rt.update(|s, _| s.open_thread("t-0001"));
    assert_eq!(rt.state.thread_draft.text, "for the first thread");
    rt.update(|s, _| s.open_thread("t-0002"));
    assert_eq!(rt.state.thread_draft.text, "for the second thread");
    loom_app::bridge::shutdown(&mut rt.state);
}

// ---- F5: an answer on the frame of every press -----------------------------------------------

#[test]
fn a_thread_opened_cold_says_it_is_loading() {
    let mut rt = boot_scene("thread-loading");
    assert!(has(&rt, "thread-header") && has(&rt, "thread-loading"));
    rt.update(|s, _| {
        let slug = s.current.clone().unwrap();
        s.apply(loom_core::hub::UiEvent::Transcript { slug, tid: "t-0001".into(), items: Vec::new() });
    });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "thread-loading"), "an empty transcript that arrived is not loading");
}

#[test]
fn review_merge_and_a_permission_answer_each_show_on_their_own_frame() {
    let rules = json!([
        coord("flaky login", "Started.", json!([{"type": "start_thread", "title": "Fix flaky login", "prompt": "do the work", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "do the work"}, "script": [
            {"tool": "Bash", "input": {"command": "touch fix.txt"}, "ask_permission": true, "result": "ok"},
            {"fs": {"write": "fix.txt", "content": "ok\n"}},
            {"git_commit": "fix"},
            {"report": {"status": "done", "summary": "Fixed it"}}
        ]},
    ]);
    let f = Fake::new("truth-press", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "The flaky login test needs fixing");
    pump_until(&mut rt, 20.0, "the thread", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::WaitingOnYou));
    rt.update(|s, _| s.open_thread("t-0001"));
    pump_until(&mut rt, 10.0, "the permission card", |rt| rt.elements().iter().any(|e| e.key.as_deref().is_some_and(|k| k.starts_with("perm:") && k.ends_with(":allow"))));
    let allow = rt.elements().into_iter().filter_map(|e| e.key).find(|k| k.starts_with("perm:") && k.ends_with(":allow")).unwrap();
    let req = allow.trim_start_matches("perm:").trim_end_matches(":allow").to_owned();
    click(&mut rt, &allow);
    assert!(!has(&rt, &allow) && has(&rt, &format!("perm:{req}:pending")), "the card settles on the frame of the press");
    pump_until(&mut rt, 20.0, "ready for review", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::ReadyForReview));

    // Review: the header, Back and the loading line on the frame of the press.
    pump_until(&mut rt, 5.0, "Review in the strip", |rt| has(rt, "thread-review"));
    click(&mut rt, "thread-review");
    assert!(has(&rt, "review-back") && has(&rt, "review-loading"), "never a blank window");
    pump_until(&mut rt, 10.0, "the diff", |rt| has(rt, "review-merge") && has(rt, "review-diff"));

    // Merge: "Merging…" and locked on the frame of the press.
    click(&mut rt, "review-merge");
    assert_eq!(text_under(&rt, "review-merge").trim(), "Merging…");
    assert!(!merge_live(&rt), "a second press cannot merge again");
    pump_until(&mut rt, 15.0, "merged", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::Resolved));
    pump_until(&mut rt, 5.0, "the button says Merged", |rt| text_under(rt, "review-merge").trim() == "Merged");
    loom_app::bridge::shutdown(&mut rt.state);
}

// ---- Review fixes: refusals and timeouts put back exactly what they should ---------------------

fn local_items(rt: &Runtime<UiState>, tid: &str) -> Vec<String> {
    rt.state.view().and_then(|v| v.transcripts.get(tid)).map(|xs| xs.iter().filter(|i| loom_app::state::is_local_item(i)).map(|i| i.text().to_owned()).collect()).unwrap_or_default()
}

fn toast(rt: &mut Runtime<UiState>, text: &str) {
    let text = text.to_owned();
    rt.update(move |s, _| {
        s.apply(loom_core::hub::UiEvent::Toast(text));
    });
    rt.frame(1.0 / 60.0);
}

#[test]
fn a_not_sent_refusal_puts_the_thread_message_back_in_its_composer() {
    let mut rt = boot_scene("thread-open");
    rt.update(|s, _| {
        s.open_thread("t-0001");
        s.thread_draft = rune::TextEdit::new("keep these words");
        s.submit_thread(SendMode::Steer);
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(local_items(&rt, "t-0001"), vec!["keep these words".to_owned()]);
    rt.update(|s, _| s.thread_draft = rune::TextEdit::new("typed since"));
    toast(&mut rt, "Not sent. This thread is read-only here.");
    assert!(local_items(&rt, "t-0001").is_empty(), "the bubble goes");
    assert_eq!(rt.state.thread_draft.text, "keep these words\ntyped since", "the words come back before what was typed since");
    assert!(rt.state.pending_sends.is_empty());
}

#[test]
fn a_message_the_hub_never_answers_comes_back_after_a_while() {
    // A scene has no hub, so nothing ever writes or refuses the message.
    let mut rt = boot_scene("conversation");
    rt.update(|s, _| {
        s.draft = rune::TextEdit::new("first words");
        s.submit(SendMode::Steer);
        s.draft = rune::TextEdit::new("second words");
        s.submit(SendMode::Steer);
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(local_entries(&rt), vec!["first words".to_owned(), "second words".to_owned()]);
    // An unrelated toast does not take one back.
    toast(&mut rt, "Merge command copied");
    assert_eq!(local_entries(&rt).len(), 2);
    rt.update(|s, _| s.draft = rune::TextEdit::new("typed since"));
    rt.frame(loom_app::state::SEND_SETTLE_SECS + 1.0);
    assert!(local_entries(&rt).is_empty(), "no bubble stays on Sending\u{2026}");
    assert_eq!(rt.state.draft.text, "first words\nsecond words\ntyped since");
    assert!(rt.state.pending_sends.is_empty());
}

#[test]
fn an_unrelated_toast_leaves_a_pressed_card_and_merge_locked() {
    let mut rt = boot_scene("permission-sending");
    assert!(has(&rt, "perm:req-1:pending"));
    toast(&mut rt, "Merge command copied");
    toast(&mut rt, "That question is no longer open.");
    assert!(has(&rt, "perm:req-1:pending"), "a toast about something else does not unlock the card");
    // The hub never answers: after a while the card is live again.
    rt.frame(loom_app::state::MERGE_PRESS_SECS + 1.0);
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "perm:req-1:pending"));

    let mut rt = boot_scene("review-merge-pressed");
    assert_eq!(text_under(&rt, "review-merge").trim(), "Merging\u{2026}");
    toast(&mut rt, "Saved.");
    toast(&mut rt, "Not sent. This thread is read-only here.");
    assert_eq!(text_under(&rt, "review-merge").trim(), "Merging\u{2026}", "an unrelated toast keeps Merge locked");
    // No redraw is needed: the press times out on its own wake.
    rt.frame(loom_app::state::MERGE_PRESS_SECS + 1.0);
    assert!(rt.state.merge_press.is_none());
    assert_ne!(text_under(&rt, "review-merge").trim(), "Merging\u{2026}");

    // A toast that refuses the merge unlocks it at once.
    let mut rt = boot_scene("review-merge-pressed");
    toast(&mut rt, "The thread has uncommitted changes; ask it to commit first.");
    assert_ne!(text_under(&rt, "review-merge").trim(), "Merging\u{2026}");
}

#[test]
fn a_merge_pressed_in_one_project_does_not_lock_the_same_thread_id_in_another() {
    let mut rt = boot_scene("review-merge-pressed");
    let slug = rt.state.current.clone().unwrap();
    assert!(rt.state.merge_pending(&slug, "t-0001"));
    assert!(!rt.state.merge_pending("another-project", "t-0001"));
    // The press belongs to another project: this project's t-0001 keeps Merge.
    rt.update(|s, _| s.merge_press.as_mut().unwrap().slug = "another-project".into());
    rt.frame(1.0 / 60.0);
    assert_ne!(text_under(&rt, "review-merge").trim(), "Merging\u{2026}");
    // Another project's thread list does not answer this project's press.
    rt.update(|s, _| s.merge_press.as_mut().unwrap().slug = s.current.clone().unwrap());
    rt.update(|s, _| {
        s.apply(loom_core::hub::UiEvent::Threads { slug: "another-project".into(), threads: Vec::new() });
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(text_under(&rt, "review-merge").trim(), "Merging\u{2026}");
}

#[test]
fn the_strip_and_review_agree_on_a_squash_merged_done_thread() {
    let mut rt = boot_scene("review-marked-done");
    // Squash-merged on GitHub: the branch's commits never reach the base, but its pull request is merged.
    rt.update(|s, _| {
        let t = s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0001").unwrap();
        t.git.ahead = 2;
        t.git.landed = false;
        t.pr = Some(serde_json::from_value(json!({"number": 7, "url": "https://example.invalid/pr/7", "state": "merged"})).unwrap());
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(text_under(&rt, "review-merge").trim(), "Merged");
    assert!(loom_app::view::review::merged(rt.state.thread("t-0001").unwrap()));
    rt.update(|s, _| {
        s.screen = Screen::Main;
        s.open_thread("t-0001");
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "thread-header"));
    assert!(!has(&rt, "thread-review"), "the strip does not offer Review for work that is merged");
}

#[test]
fn a_permission_answered_in_the_queue_or_the_thread_settles_both_cards() {
    // In the queue (thread closed in centre): answering settles the queue card and opening the
    // thread shows the settled pending state there too.
    let mut rt = boot_scene("permission");
    rt.update(|s, _| s.open_thread = None);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "needs-perm:req-1:allow") && !has(&rt, "perm:req-1:allow"), "queue card is live while thread is closed");
    click(&mut rt, "needs-perm:req-1:allow");
    assert!(!has(&rt, "needs-perm:req-1:allow") && !has(&rt, "needs-perm:req-1:deny") && has(&rt, "needs-perm:req-1:pending"), "the queue card settles");
    assert_eq!(rt.state.answering("req-1"), Some("Allow once"));
    assert_eq!(text_under(&rt, "needs-perm:req-1:pending").trim(), "Sending your answer: Allow once");
    rt.update(|s, _| s.open_thread("t-0002"));
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "perm:req-1:allow") && has(&rt, "perm:req-1:pending"), "the thread card is settled too");

    // In the thread (thread open in centre): the rail card collapses to Viewing (no duplicate
    // buttons), and answering in the thread settles both cards on the same frame.
    let mut rt = boot_scene("permission");
    assert!(has(&rt, "perm:req-1:allow") && has(&rt, "needs-ask:t-0002:viewing") && !has(&rt, "needs-perm:req-1:allow"));
    click(&mut rt, "perm:req-1:allow");
    assert!(!has(&rt, "perm:req-1:allow") && has(&rt, "perm:req-1:pending") && has(&rt, "needs-perm:req-1:pending"), "both cards settle");
}

#[test]
fn a_decision_picked_in_the_queue_settles_both_cards_until_the_hub_answers_or_refuses() {
    use loom_core::hub::UiEvent;
    let answers = |rt: &Runtime<UiState>| rt.elements().into_iter().filter_map(|e| e.key).filter(|k| k.starts_with("needs-answer:t-0003:") && !k.ends_with(":destructive")).collect::<Vec<_>>();
    // The card's content swaps through a short transition: let it finish before looking.
    let settle = |rt: &mut Runtime<UiState>| (0..30).for_each(|_| {
        rt.frame(1.0 / 60.0);
    });
    let mut rt = boot_scene("decision");
    rt.update(|s, _| s.open_thread = None);
    rt.frame(1.0 / 60.0);
    let live = answers(&rt);
    assert_eq!(live.len(), 2, "two live answers: {live:?}");
    click(&mut rt, &live[1]);
    settle(&mut rt);
    let after = answers(&rt);
    assert_eq!(after.len(), 1, "the answers are gone: {after:?}");
    assert!(after[0].ends_with(":pending"), "{after:?}");
    assert_eq!(text_under(&rt, &after[0]).trim(), "Sending your answer: All 31 locales");
    // A second press has nothing to land on, and the thread's own card is settled the same frame.
    rt.update(|s, _| s.open_thread("t-0003"));
    settle(&mut rt);
    let pending = rt.elements().into_iter().filter_map(|e| e.key).filter(|k| k.starts_with("decision:t-0003:") && k.ends_with(":pending")).count();
    assert_eq!(pending, 1, "the thread card settles too");
    assert!(!rt.elements().into_iter().filter_map(|e| e.key).any(|k| k.starts_with("decision:t-0003:") && !k.ends_with(":pending") && k.matches(':').count() == 3), "no live option rows");

    // The hub refuses (the question is no longer open): the card is live again.
    rt.update(|s, _| s.open_thread = None);
    rt.update(|s, _| {
        let _ = s.apply(UiEvent::Toast("That question is no longer open.".into()));
    });
    settle(&mut rt);
    assert_eq!(answers(&rt).len(), 2, "a refused pick puts the answers back");

    // Nothing answers it for 20 s: it is live again too.
    let first = answers(&rt)[0].clone();
    click(&mut rt, &first);
    settle(&mut rt);
    assert_eq!(answers(&rt).len(), 1);
    rt.update(|s, _| {
        s.clock += 25.0;
        s.expire_presses();
    });
    settle(&mut rt);
    assert_eq!(answers(&rt).len(), 2, "an unanswered pick goes back after the press timeout");
}

#[test]
fn a_failed_thread_offers_the_fix_for_what_stopped_it_beside_resume() {
    let rt = boot_scene("failed-fixes");
    assert!(has(&rt, "needs-fix:setup-log:t-0001"), "a failed setup offers its log");
    assert_eq!(text_under(&rt, "needs-resume:t-0001").trim(), "Re-run setup", "a failed setup runs again");
}

#[test]
fn review_screen_keeps_rail_permission_buttons_and_open_failed_keeps_error_body() {
    // Under Review, the centre shows the diff (not the live perm: card), so the right-rail ask
    // card must keep its Permission buttons instead of collapsing to Viewing.
    let mut rt = boot_scene("permission");
    rt.update(|s, _| {
        s.screen = Screen::Review;
        s.review = Some(loom_app::state::Review { tid: "t-0002".into(), ..Default::default() });
    });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "perm:req-1:allow"), "Review shows the diff, not the transcript perm card");
    assert!(!has(&rt, "needs-ask:t-0002:viewing"), "rail card must not collapse under Review");
    assert!(has(&rt, "needs-perm:req-1:allow") && has(&rt, "needs-perm:req-1:deny"), "rail keeps Permission buttons under Review");
    click(&mut rt, "needs-perm:req-1:allow");
    assert!(!has(&rt, "needs-perm:req-1:allow") && has(&rt, "needs-perm:req-1:pending"), "Permission button under Review settles cleanly");

    // An open Failed thread in the centre keeps its failure body in the rail (never says
    // 'Viewing · waiting for your answer').
    let mut rt = boot_scene("permission");
    rt.update(|s, _| {
        let v = s.view_mut().unwrap();
        v.transcripts.get_mut("t-0002").unwrap().clear();
        let t = v.threads.iter_mut().find(|t| t.id == "t-0002").unwrap();
        t.state = ThreadState::Failed { why: "cargo test exited with code 101".into(), retry: None };
    });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "needs-ask:t-0002:viewing"), "Failed thread must not collapse to waiting-for-answer text");
    assert!(text_under(&rt, "needs-ask:t-0002").contains("cargo test exited with code 101"), "Failed thread keeps its error summary");
}
