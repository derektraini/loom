//! Phase 4 (design critique fixes) driven tests: the real app, headless. R1: one live
//! permission card and its queue card track one request; the fitted strip never cuts a word at
//! 1280 or at 900. R3: the
//! thinking sentence is said once (the strip) through a real run; the card is a dispatch record
//! while the rail carries live state; the sidebar's goal wraps to two lines in rows of one height.
//! R4: the send control carries the Enter rule in both composers; one Revert control opens its
//! menu from its trigger; the prompt picker is attached to the composer that summoned it; an
//! icon-only control shows its label after a short delay, then at once along a row. R5:
//! Settings has one save model (blur, Enter, leaving the page; Escape restores; "Saved" beside
//! the field), and the Overview rail groups by the seven display states.

mod common;
use common::*;
use loom_app::bridge::{Boot, initial_state};
use loom_app::state::UiState;
use loom_core::model::{ConvBody, DisplayState, StateKind, ThreadState};
use rune::{App, Env, Runtime};
use serde_json::json;

#[cfg(test)]
fn scene(name: &'static str, size: (f32, f32)) -> Runtime<UiState> {
    let mut rt = App::new(loom_app::spec())
        .chrome(loom_app::chrome())
        .init(move || {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == name).expect("named scene").1)(&mut s);
            s
        })
        .headless_runtime(size, Env::new(false, 2.0));
    rt.frame(0.0);
    for _ in 0..12 {
        if !rt.frame(0.0) {
            break;
        }
    }
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    rt
}

fn keys(rt: &Runtime<UiState>, prefix: &str) -> Vec<String> {
    rt.elements().into_iter().filter_map(|e| e.key).filter(|k| k.starts_with(prefix)).collect()
}

#[test]
fn the_queue_card_and_the_live_card_track_one_request() {
    let rules = json!([
        coord("tests", "Started **Fix tests**.", json!([{"type": "start_thread", "title": "Fix tests", "prompt": "do the work", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "do the work"}, "script": [
            {"tool": "Bash", "input": {"command": "touch one.txt"}, "ask_permission": true, "result": "ok"},
            {"tool": "Bash", "input": {"command": "touch two.txt"}, "ask_permission": true, "result": "ok"},
            {"report": {"status": "done", "summary": "Both files"}}
        ]},
    ]);
    let f = Fake::new("r1-mirror", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "The tests need fixing");

    // First request: a card in the queue, the thread's own live card not on screen.
    let queued = |rt: &Runtime<UiState>| -> Vec<String> { keys(rt, "needs-perm:").into_iter().filter(|k| k.ends_with(":allow")).map(|k| k.trim_start_matches("needs-perm:").trim_end_matches(":allow").to_owned()).collect() };
    pump_until(&mut rt, 20.0, "the first card", |rt| !queued(rt).is_empty());
    let req1 = queued(&rt)[0].clone();
    assert!(keys(&rt, "perm:").is_empty() && keys(&rt, "cperm:").is_empty(), "the thread is closed: no live card in the thread");
    assert!(text_under(&rt, "needs-ask:t-0001").contains("Run command?"));

    // The queue's Open button opens the thread: now there is exactly one live card there, for the same request.
    click(&mut rt, "needs-open:t-0001");
    pump_until(&mut rt, 5.0, "the live card", |rt| has(rt, &format!("perm:{req1}:allow")));
    assert_eq!(keys(&rt, "perm:").iter().filter(|k| k.ends_with(":allow")).count(), 1);
    assert!(has(&rt, "needs-ask:t-0001"), "the queue card stays while the request is open");
    assert!(text_under(&rt, "needs-ask:t-0001").contains("Viewing · waiting for your answer"), "open Needs-you card collapses to a quiet Viewing indicator");
    assert!(queued(&rt).is_empty(), "duplicate Permission buttons are suppressed in the rail while open in the centre");

    // Answer in the thread: its buttons go on the press, then card and queue card close in the same update.
    click(&mut rt, &format!("perm:{req1}:allow"));
    pump_until(&mut rt, 5.0, "the card closes", |rt| has(rt, &format!("perm:{req1}:receipt")));
    assert!(!queued(&rt).contains(&req1), "the queue card closes with the live card");
    // Answered, it folds to one receipt line; a press opens the record and a second folds it.
    pump_until(&mut rt, 5.0, "the receipt", |rt| has(rt, &format!("perm:{req1}:receipt")));
    assert_eq!(text_under(&rt, &format!("perm:{req1}:done")), "Allowed once");
    assert_eq!(text_under(&rt, &format!("perm:{req1}:what")), "touch one.txt");
    assert!(!has(&rt, &format!("perm:{req1}:detail")), "the folded receipt hides the request's detail");
    click(&mut rt, &format!("perm:{req1}:receipt"));
    pump_until(&mut rt, 5.0, "the record opens", |rt| has(rt, &format!("perm:{req1}:detail")));
    click(&mut rt, &format!("perm:{req1}:receipt"));
    pump_until(&mut rt, 5.0, "the record folds", |rt| !has(rt, &format!("perm:{req1}:detail")));

    // A second request: while the thread stays open, the live card appears in the centre pane and
    // the right-rail card stays collapsed to the quiet Viewing indicator (no duplicate buttons).
    let live_perms = |rt: &Runtime<UiState>| -> Vec<String> {
        keys(rt, "perm:")
            .into_iter()
            .filter(|k| k.ends_with(":allow"))
            .map(|k| k.trim_start_matches("perm:").trim_end_matches(":allow").to_owned())
            .collect()
    };
    pump_until(&mut rt, 20.0, "the second live card", |rt| live_perms(rt).iter().any(|r| *r != req1));
    let req2 = live_perms(&rt).into_iter().find(|r| *r != req1).unwrap();
    assert_ne!(req1, req2);
    assert!(has(&rt, "needs-ask:t-0001:viewing") && queued(&rt).is_empty(), "open thread keeps rail card collapsed without duplicate Permission buttons");
    click(&mut rt, &format!("perm:{req2}:deny"));
    pump_until(&mut rt, 5.0, "both gone", |rt| !has(rt, "needs-ask:t-0001") && !has(rt, &format!("perm:{req2}:allow")));
    pump_until(&mut rt, 20.0, "the thread settles", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() != StateKind::WaitingOnYou));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn option_f_surfaces_render_cleanly_at_both_widths_and_a_hidden_queue_promotes_its_badge() {
    for size in [loom_app::SIZE, (900.0, 600.0)] {
        let mut rt = scene("strip-crowded", size);
        let narrow = rt.state.queue.narrow.get();
        assert!(!has(&rt, "strip"), "{size:?}: global bottom strip must be removed");
        assert!(!has(&rt, "banner-waiting"), "{size:?}: the queue replaces the waiting banner on the main screen");
        assert!(has(&rt, "coordinator-status"), "{size:?}: inline coordinator status present");
        assert!(has(&rt, "composer-scope"), "{size:?}: the composer's dot scope present");

        // The dot scope sits along the composer's floor, never overlapping the top typing row.
        let bar = el(&rt, "composer-scope");
        let composer = el(&rt, "composer");
        assert!((bar.rect[1] + bar.rect[3] - (composer.rect[1] + composer.rect[3])).abs() <= 2.0, "{size:?}: dot scope on the composer floor");
        assert!((bar.rect[2] - composer.rect[2]).abs() <= 2.0, "{size:?}: dot scope runs the composer's full width");

        if narrow {
            // No room to dock: the queue floats from the badge, which is the toggle.
            assert!(has(&rt, "needs-badge") && !has(&rt, "needs-you"), "{size:?}: badge, no docked queue");
            assert!(text_under(&rt, "needs-badge").contains("Needs you"), "{size:?}: {}", text_under(&rt, "needs-badge"));
            click(&mut rt, "needs-badge");
            pump_until(&mut rt, 2.0, "floating queue", |rt| has(rt, "needs-float") && has(rt, "needs-you"));
            // Option A: Coordinator mounts no board and In progress unfolds directly in the rail.
            assert!(!has(&rt, "board"), "{size:?}: Coordinator conversation mounts no board");
            assert!(!has(&rt, "needs-progress-folded") && has(&rt, "needs-line:t-0002"), "{size:?}: In progress unfolds directly");
            click(&mut rt, "needs-badge");
            pump_until(&mut rt, 2.0, "floating queue closed", |rt| !has(rt, "needs-float"));
        } else {
            assert!(!has(&rt, "board"), "{size:?}: Coordinator conversation mounts no board");
            assert!(!has(&rt, "needs-progress-folded") && has(&rt, "needs-line:t-0002"), "{size:?}: In progress unfolds directly");
            assert!(!has(&rt, "needs-badge"), "{size:?}: badge hidden while the queue is open");

            // Hiding the queue promotes a compact live badge beside the toggle.
            click(&mut rt, "needs-toggle");
            pump_until(&mut rt, 2.0, "hidden queue badge", |rt| has(rt, "needs-badge"));
            assert!(text_under(&rt, "needs-badge").contains("Needs you"), "{size:?}: {}", text_under(&rt, "needs-badge"));
            click(&mut rt, "needs-badge");
            pump_until(&mut rt, 2.0, "queue reopened via badge", |rt| !has(rt, "needs-badge") && rt.state.inspector.is_open());
        }

        // Full-window surfaces (Settings, Review) still surface banner-waiting and jump straight to the waiting thread.
        click(&mut rt, "settings-open");
        pump_until(&mut rt, 2.0, "waiting banner on settings", |rt| rt.state.screen == loom_app::state::Screen::Settings && has(rt, "banner-waiting"));
        click(&mut rt, "banner-waiting-open");
        pump_until(&mut rt, 2.0, "jumped back to waiting thread", |rt| rt.state.screen == loom_app::state::Screen::Main && rt.state.open_thread.as_deref() == Some("t-0003"));
    }
}

// ---- R2: text integrity ------------------------------------------------------------------

/// Consecutive tool calls fold into one summary row. Pressing it shows each call; pressing it
/// again folds them back.
#[test]
fn a_run_of_tool_calls_is_one_row_that_expands() {
    let mut rt = scene("thread-tool-runs", loom_app::SIZE);
    assert_eq!(el(&rt, "run:3").label.as_deref(), Some("Ran sed, ls, head, echo, cat, grep · 6 calls · done"));
    assert_eq!(text_under(&rt, "run:15:mark"), "running");
    // Failures are worded, never colour alone: the run says how many calls failed, the line
    // carries the edit's line counts, and the test results sit beside it.
    assert_eq!(text_under(&rt, "run:10:mark"), "1 call failed");
    assert_eq!(el(&rt, "run:10").label.as_deref(), Some("Edited src/dither.rs +6 −2 · Ran cargo 4 of 12 failed · Read 1 file · Searched 1 pattern · 4 calls · 1 call failed"));
    assert_eq!(text_under(&rt, "run:10:tag:0"), "4 of 12 failed");
    // Each opened call reads as its own sentence.
    assert_eq!(el(&rt, "item:13").label.as_deref(), Some("Ran cargo test -p loom-app dither, 4 of 12 failed"));
    assert_eq!(el(&rt, "item:12").label.as_deref(), Some("Edited crates/loom-app/src/dither.rs, +6 −2"));
    // Folded by default; the scene opens the second run.
    assert!(!has(&rt, "item:3") && !has(&rt, "item:8"), "folded runs hide their calls");
    assert!(has(&rt, "item:10") && has(&rt, "item:13"), "an open run shows its calls");
    click(&mut rt, "run:3");
    pump_until(&mut rt, 2.0, "the calls of run 3", |rt| has(rt, "item:3") && has(rt, "item:8"));
    // The thread keeps its end in view as the run opens, which can carry the run's own row out
    // of sight: bring it back before pressing it again.
    reveal(&mut rt, "run:3");
    click(&mut rt, "run:3");
    pump_until(&mut rt, 2.0, "run 3 folded again", |rt| !has(rt, "item:3"));
}

#[cfg(test)]
fn el(rt: &Runtime<UiState>, key: &str) -> rune::ElementInfo {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key) && !e.exiting).unwrap_or_else(|| panic!("no element {key}"))
}

#[cfg(test)]
/// The content byte drawn at a point just inside the text's left and right edges.
fn ends(rt: &Runtime<UiState>, key: &str) -> (usize, usize) {
    let e = el(rt, key);
    let [x, y, w, h] = e.rect;
    let (l, r) = (x + e.inset[0], x + w - e.inset[2]);
    let mid = y + h / 2.0;
    (rt.text_offset_at(key, l + 1.0, mid).expect("left edge text offset"), rt.text_offset_at(key, r - 1.0, mid).expect("right edge text offset"))
}

#[test]
fn middle_mode_keeps_the_head_and_the_tail() {
    use loom_app::scenes::phase4::{DEEP_FILE, LONG_BRANCH};
    let rt = scene("long-values", loom_app::SIZE);
    // The Details branch row: cut in the middle, whole value as tooltip, head + tail kept.
    for (key, full) in [("thread-meta-place", LONG_BRANCH.to_owned()), ("item:9:detail", DEEP_FILE.to_owned())] {
        let e = el(&rt, key);
        assert_eq!(e.text.as_deref(), Some(full.as_str()), "{key}: the whole value is the content");
        assert!(e.text_cut, "{key}: cut at 1280");
        // The tooltip is the whole value; for a tool row, the path as the CLI reported it.
        let whole = if key == "item:9:detail" { format!("{}/{full}", loom_app::scenes::T1_CWD) } else { full.clone() };
        assert_eq!(e.help.as_deref(), Some(whole.as_str()), "{key}: the whole value is the tooltip");
        let (head, tail) = ends(&rt, key);
        assert!(head <= 1, "{key}: the head is kept (drawn from byte {head})");
        assert!(tail + 2 >= full.len(), "{key}: the tail is kept (drawn to byte {tail} of {})", full.len());
    }
    // The composer's pill says Thread, and the path title's tooltip ends with the id; the model
    // and its effort are the composer's model line, which gives way first and keeps the whole line
    // as its tooltip when it is cut. The page draws no id badge.
    assert_eq!(text_under(&rt, "thread-composer-target"), "Thread");
    assert!(!has(&rt, "thread-meta-id"), "no id badge");
    assert!(el(&rt, "thread-title").help.as_deref().is_some_and(|h| h.ends_with(" · t-0001")), "the path title's tooltip holds the id: {:?}", el(&rt, "thread-title").help);
    let effort = rt.state.thread("t-0001").unwrap().effort.clone();
    let model = el(&rt, "thread-composer-model");
    assert_eq!(text_under(&rt, "thread-composer-model"), "Claude Opus 5.5", "pi's model id shown by its name");
    assert!(model.help.as_deref().is_some_and(|h| h.starts_with("Claude Opus 5.5")), "model trigger tooltip keeps the full name: {model:?}");
    assert_eq!(text_under(&rt, "thread-composer-effort"), loom_app::view::model_deck::effort_short(&effort));
    // A path outside every root: the home folder is "~", and the file name survives the cut.
    let outside = el(&rt, "item:10:detail");
    assert!(outside.text.as_deref().unwrap().starts_with("~/Library/Application Support/"));
    let (_, tail) = ends(&rt, "item:10:detail");
    assert!(tail + 2 >= outside.text.unwrap().len(), "conversion-2026.csv stays readable");
}

#[test]
fn end_mode_has_the_full_text_in_its_tooltip() {
    use loom_app::scenes::phase4::LONG_GOAL;
    let rt = scene("long-values", loom_app::SIZE);
    // Adaptive 2-Line Status-First sidebar: checkout-redesign has active threads so line 2 shows
    // clean live status + secondary badge with full status tooltip, while the static goal lives in the row tooltip.
    let row = el(&rt, "project:checkout-redesign");
    assert_eq!(row.help.as_deref(), Some(LONG_GOAL), "static goal lives in the project row tooltip");
    let status = el(&rt, "project:checkout-redesign:status");
    assert_eq!(status.text.as_deref(), Some("Waiting on you"));
    assert!(status.help.is_some(), "full status lives in the status tooltip");
    assert_eq!(el(&rt, "project:checkout-redesign:secondary").text.as_deref(), Some("+1 ready"));
    // A project with a long name is cut at the end with the whole name as tooltip.
    let long_name = rt.state.projects[0].name.clone();
    let long_label = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("label") && e.rect[1] >= row.rect[1] && e.rect[1] < row.rect[1] + row.rect[3]).unwrap();
    assert!(long_label.text_cut, "the long name does not fit its sidebar row");
    assert_eq!(long_label.help.as_deref(), Some(long_name.as_str()), "end mode: the whole name is the tooltip");
    let [x, y, w, h] = long_label.rect;
    let em = long_label.text_style.as_ref().unwrap().size;
    let tail = rt.text_offset_at(&long_label.path, x + w - long_label.inset[2] - 1.5 * em, y + h / 2.0).unwrap();
    assert!(tail < long_label.text.as_deref().unwrap_or("").len(), "the end is what is cut ({tail})");
    // A project with no threads shows its short goal on line 2 with no truncation tooltip.
    let short = el(&rt, "project:billing-audit:goal");
    assert!(!short.text_cut && short.help.is_none(), "no tooltip on a value that fits");
}

#[test]
fn wrap_mode_occupies_two_lines() {
    use loom_app::scenes::phase4::LONG_TITLE;
    let mut rt = scene("long-values", loom_app::SIZE);
    let lines = |rt: &Runtime<UiState>, key: &str| {
        let t = el(rt, key);
        (t.rect[3] / t.text_style.as_ref().unwrap().line_height).round() as usize
    };
    let card = "needs-title:t-0001";
    let id = rt.state.view().unwrap().threads[0].id.clone();
    // The 90-character title wraps to two lines on its queue card and fits there whole.
    assert_eq!(el(&rt, card).text.as_deref(), Some(LONG_TITLE));
    assert_eq!(lines(&rt, card), 2, "the long title takes two lines");
    // In the toolbar path it is one line, cut at the end; its tooltip is the whole title and the id.
    let path = el(&rt, "thread-title");
    assert_eq!(lines(&rt, "thread-title"), 1, "the path title is one line");
    assert!(path.text_cut && path.help == Some(format!("{LONG_TITLE} · {id}")), "the path cuts the title and keeps it, with the id, on hover: {path:?}");
    // Longer still: two lines, then the ellipsis, with the whole title as tooltip.
    let longer = format!("{LONG_TITLE}, and the second rounding bug that shows up only in the Swiss franc price table");
    rt.update(|s, _| s.view_mut().unwrap().threads[0].title = longer.clone());
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(lines(&rt, card), 2, "never more than two lines");
    let t = el(&rt, card);
    assert!(t.text_cut, "past two lines it is cut");
    assert_eq!(t.help.as_deref(), Some(longer.as_str()));
    // A short title: one line. The card has no tooltip; the path title's tooltip says only what the
    // title does not: the id.
    rt.update(|s, _| s.view_mut().unwrap().threads[0].title = "Fix tests".into());
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(lines(&rt, card), 1);
    assert!(el(&rt, card).help.is_none());
    assert!(!el(&rt, "thread-title").text_cut, "a title that fits is not cut");
    assert_eq!(el(&rt, "thread-title").help, Some(format!("Fix tests · {id}")));
}

#[test]
fn context_chips_cut_the_path_and_never_the_remove_control() {
    let short = scene("new-project", loom_app::SIZE);
    let remove_w = el(&short, "np-repo:0-remove").rect[2];
    let rt = scene("long-values-dialog", loom_app::SIZE);
    let field = el(&rt, "np-name");
    for chip in ["np-repo:0", "np-file:0", "np-file:1"] {
        let c = el(&rt, chip);
        let path = el(&rt, &format!("{chip}:path"));
        let remove = el(&rt, &format!("{chip}-remove"));
        assert!((c.rect[0] - field.rect[0]).abs() < 0.5 && (c.rect[0] + c.rect[2] - field.rect[0] - field.rect[2]).abs() < 0.5, "{chip}: the row spans the fields' width ({:?} vs {:?})", c.rect, field.rect);
        assert!(remove.rect[2] >= 24.0 - 0.5, "{chip}: the remove control is a 24 pt target");
        assert!(path.text_cut, "{chip}: the long path is cut");
        assert!(path.help.is_some(), "{chip}: the whole path as tooltip");
        assert!((remove.rect[2] - remove_w).abs() < 0.5, "{chip}: the remove control keeps its size ({} vs {remove_w})", remove.rect[2]);
        assert!(remove.rect[0] >= path.rect[0] + path.rect[2] - 0.5 && remove.rect[0] + remove.rect[2] <= c.rect[0] + c.rect[2] + 0.5, "{chip}: remove sits whole inside the chip, after the path");
        let (head, tail) = ends(&rt, &format!("{chip}:path"));
        let len = path.text.as_ref().unwrap().len();
        assert!(head <= 1 && tail + 2 >= len, "{chip}: cut in the middle");
    }
    // Paths read relative to the chosen repository, or with the home folder as "~".
    assert!(text_under(&rt, "np-file:0:path").starts_with("docs/architecture/decisions/"));
    assert!(text_under(&rt, "np-file:1:path").starts_with("~/Library/Mobile Documents/"));
    assert!(text_under(&rt, "np-repo:0:path").starts_with("~/Developer/clients/"));
}

#[cfg(test)]
/// Generated counts: 0, 1, 2 and 100 of a thing, through every counted phrase on screen.
fn seed_counted_threads(rt: &mut Runtime<UiState>, template: &loom_core::model::ThreadMeta, n: usize) {
    let template = template.clone();
    rt.update(move |s, _| {
        let v = s.view_mut().expect("project view");
        v.threads.retain(|t| !matches!(t.state, ThreadState::WaitingOnYou(_) | ThreadState::Working | ThreadState::Queued { .. }));
        for i in 0..n {
            let mut t = template.clone();
            t.id = format!("t-9{i:03}");
            t.title = format!("Waiting thread {i}");
            v.threads.push(t);
            let mut w = template.clone();
            w.id = format!("t-8{i:03}");
            w.title = format!("Working thread {i}");
            w.state = ThreadState::Working;
            w.origin = loom_core::model::ThreadOrigin::Coordinator;
            v.threads.push(w);
        }
        v.activity.clear();
        v.busy = false;
        v.outcome = None;
    });
    for _ in 0..30 { rt.frame(1.0 / 60.0); }
    rt.settle_all();
    rt.frame(1.0 / 60.0);
}

#[test]
fn counted_phrases_read_right_at_0_1_2_and_100() {
    let mut rt = scene("queue", loom_app::SIZE);
    let template = rt.state.thread("t-0003").unwrap().clone();
    assert_eq!(template.state.kind(), StateKind::WaitingOnYou);
    let words = |n: usize, one: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") };

    for n in [0usize, 1, 2, 100] {
        seed_counted_threads(&mut rt, &template, n);
        let asks = keys(&rt, "needs-ask:").len();
        if n <= 2 {
            assert_eq!(asks, n, "one card for each waiting thread");
        } else {
            assert_eq!(text_under(&rt, "needs-count"), n.to_string());
            assert!((1..n).contains(&asks), "virtualized right rail mounts a bounded slice of {n} cards, got {asks}");
        }
        let in_progress = rt.state.view().unwrap().threads.iter().filter(|t| matches!(t.display_state(), DisplayState::Working | DisplayState::Queued | DisplayState::Merging | DisplayState::ParkedOnLimit { manual: false })).count();
        assert!(in_progress >= n, "{in_progress}");
        if in_progress == 0 {
            assert!(!has(&rt, "needs-progress"));
        } else {
            if !has(&rt, "needs-progress") { reveal(&mut rt, "needs-progress"); }
            assert!(!has(&rt, "needs-progress-folded"));
            assert_eq!(el(&rt, "needs-progress").label.as_deref(), Some(format!("In progress, {}", words(in_progress, "thread")).as_str()));
        }
        assert!(!has(&rt, "banner-waiting") && !has(&rt, "coordinator-status"));
        if n == 0 {
            assert!(!has(&rt, "needs-ask:t-9000"));
        } else {
            let coord = loom_app::strip::model(&rt.state).coordinator.unwrap_or_default();
            assert!(coord.contains(&format!("Coordinator is waiting on {}", words(n, "thread"))), "{n}: {coord}");
            rt.update(|s, _| { s.load_settings_drafts(); s.screen = loom_app::state::Screen::Settings; });
            rt.frame(1.0 / 60.0); rt.frame(1.0 / 60.0);
            assert!(text_under(&rt, "banner-waiting").contains(&format!("{n} waiting on you: question in Waiting thread 0")));
            rt.update(|s, _| s.screen = loom_app::state::Screen::Main);
            rt.frame(1.0 / 60.0); rt.frame(1.0 / 60.0);
        }
    }

    let mut rt = scene("thread-checkpoints", loom_app::SIZE);
    for (n, want) in [(0u32, "0 files changed"), (1, "1 file changed"), (2, "2 files changed"), (100, "100 files changed")] {
        rt.update(move |s, _| s.view_mut().unwrap().checkpoints.get_mut("t-0001").unwrap().items[1].files_changed = n);
        rt.frame(1.0 / 60.0); rt.frame(1.0 / 60.0);
        assert_eq!(text_under(&rt, "checkpoint:2:changed"), want);
    }
}

// ---- R3: say it once ----

#[test]
fn the_thinking_sentence_is_said_once_and_the_card_is_a_dispatch_record() {
    let mut rule = coord("tests", "Started **Fix tests**.", json!([{"type": "start_thread", "title": "Fix tests", "prompt": "Pin the clock and make the total test pass", "repo": "demo", "kind": "code"}]));
    // The coordinator thinks for a while before anything streams.
    rule["delay_ms"] = json!(600);
    let rules = json!([
        rule,
        quiet_reports(),
        {"when": {"role": "thread", "contains": "Pin the clock"}, "delay_ms": 1800, "script": [{"report": {"status": "done", "summary": "Pinned it"}}]},
    ]);
    let f = Fake::new("r3-once", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    let goal_before = text_under(&rt, "project:demo:goal");
    send_message(&mut rt, "The tests need fixing");

    // Thinking: the inline coordinator status above the composer says it once, and nothing else does.
    pump_until(&mut rt, 10.0, "coordinator thinking above composer", |rt| has(rt, "coordinator-status") && text_under(rt, "coordinator-status").contains("Thinking…"));
    assert!(!text_under(&rt, "coordinator-status").contains("Coordinator"), "status beside Coordinator pill must not repeat Coordinator");
    assert_eq!(screen_text(&rt).matches("Thinking…").count(), 1, "the status is on screen once");
    assert!(!has(&rt, "conv-stream"), "nothing has streamed: the conversation adds nothing");
    assert!(keys(&rt, "dither-field").is_empty(), "no second dither field (the composer carries its dot scope)");
    assert!(has(&rt, "composer-scope"));
    assert!(!has(&rt, "strip"));
    // The row's second line is the goal (here the first message, adopted as the goal), never
    // what is busy.
    let _ = goal_before;
    assert_eq!(text_under(&rt, "project:demo:goal"), "The tests need fixing", "the sidebar row keeps its second line on the goal");
    assert!(!text_under(&rt, "project:demo:goal").contains("thinking"));
    assert!(!inside(&rt, "project:demo", "status-mark"), "no busy mark on the row");

    // The card lands: the title (its tooltip holds the id) and what was asked; no state and no
    // id drawn, while the queue has it.
    pump_until(&mut rt, 20.0, "the thread card", |rt| has(rt, "thread-card:t-0001"));
    pump_until(&mut rt, 10.0, "the thread working", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::Working));
    rt.update(|s, _| s.inspector.set_open(true));
    // Option A: Coordinator has no board; In progress unfolds directly in the right rail.
    pump_until(&mut rt, 5.0, "the unfolded queue row", |rt| has(rt, "needs-line:t-0001") && !has(rt, "board") && !has(rt, "needs-progress-folded"));
    let card = text_under(&rt, "thread-card:t-0001");
    assert!(card.contains("Fix tests") && !card.contains("t-0001"), "{card}");
    assert_eq!(el(&rt, "thread-card:t-0001:title").help.as_deref(), Some("Fix tests · t-0001"));
    assert!(!text_under(&rt, "needs-line:t-0001").contains("t-0001"), "the queue row names it by title too");
    assert_eq!(text_under(&rt, "thread-card:t-0001:asked"), "Pin the clock and make the total test pass");
    for state in ["Working", "Queued", "Ready for review", "Waiting on you", "Parked on limit", "Merging", "Done", "Idle"] {
        assert!(!card.contains(state), "the card shows no state ({state}): {card}");
    }
    assert!(!card.contains("loom/"), "no branch line: {card}");
    let row = el(&rt, "needs-line:t-0001");
    assert!(row.label.as_deref().is_some_and(|l| l.starts_with("Fix tests, ")), "the queue row carries the live state: {:?}", row.label);
    assert_eq!(el(&rt, "needs-line:t-0001:title").help.as_deref(), Some("Fix tests · t-0001"), "the id is in the title tooltip");
    // The sidebar shows live thread progress ("1 working") without duplicating "thinking".
    let side = text_under(&rt, "project:demo");
    assert!(side.contains("1 working") && !side.contains("thinking"), "{side}");

    // One press still opens the thread.
    click(&mut rt, "thread-card:t-0001");
    pump_until(&mut rt, 5.0, "the thread opens", |rt| rt.state.open_thread.as_deref() == Some("t-0001"));
    pump_until(&mut rt, 20.0, "the thread settles", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() != StateKind::Working));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn the_sidebar_goal_wraps_to_two_lines_in_rows_of_one_height() {
    use loom_app::scenes::phase4::LONG_GOAL;
    let mut rt = scene("say-once", loom_app::SIZE);
    // Adaptive 2-Line Status-First sidebar: projects with threads show live status on line 2
    // and keep their static goal in the row tooltip; idle projects fall back to goal on line 2.
    assert!(!has(&rt, "project:search-ranking:goal"), "live status replaces goal on line 2");
    assert_eq!(el(&rt, "project:search-ranking").help.as_deref(), Some(LONG_GOAL));
    assert_eq!(text_under(&rt, "project:search-ranking:status"), "Ready for review · Synonym table");
    // Idle project without status falls back to its goal on line 2 and keeps static goal in row tooltip.
    assert_eq!(el(&rt, "project:design-system").help.as_deref(), Some("Tokens, type scale and the button family."));
    assert_eq!(text_under(&rt, "project:billing-audit:status"), "Done · 1 thread");
    // Paused is a word beside the name; idle goal stays on line 2.
    assert_eq!(text_under(&rt, "project:design-system:paused"), "Paused");
    assert_eq!(text_under(&rt, "project:design-system:goal"), "Tokens, type scale and the button family.");
    // The open project shows its most urgent live status on line 2 (Ready beats Working) and goal in tooltip.
    assert!(el(&rt, "project:checkout-redesign").help.as_deref().is_some_and(|g| g.starts_with("Ship the new checkout flow")));
    assert_eq!(text_under(&rt, "project:checkout-redesign:status"), "Ready for review · Fix flaky checkout total test");
    // Every project row has the same adaptive 2-line height (>= 54 pt, < 68 pt).
    let heights: Vec<f32> = rt.elements().into_iter().filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("project:") && k.matches(':').count() == 1)).map(|e| e.rect[3]).collect();
    assert_eq!(heights.len(), 4);
    assert!(heights.iter().all(|h| (*h - heights[0]).abs() < 0.5 && *h >= 54.0 && *h < 68.0), "{heights:?}");
    let row = el(&rt, "project:search-ranking");
    assert_eq!(row.role, "listitem");
    assert_eq!(row.label.as_deref(), Some(format!("Search ranking, {LONG_GOAL}, Ready for review · Synonym table").as_str()));
    assert_eq!(el(&rt, "project:design-system").description.as_deref(), Some("Paused"));
    click(&mut rt, "project:billing-audit");
    pump_until(&mut rt, 5.0, "selected", |rt| rt.state.current.as_deref() == Some("billing-audit"));
}

/// The tops of these project rows, in the order given.
fn row_tops(rt: &Runtime<UiState>, slugs: &[&str]) -> Vec<f32> {
    slugs.iter().map(|s| el(rt, &format!("project:{s}")).rect[1]).collect()
}

fn top_to_bottom(tops: &[f32]) -> bool {
    tops.windows(2).all(|w| w[0] < w[1])
}

fn settle(rt: &mut Runtime<UiState>) {
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
}

/// A short list: pinned projects on top, the rest by name; the row's Pin button and its menu pin
/// and unpin; Option-Cmd-F asks for the filter field, which narrows, opens and goes away again.
#[test]
fn a_short_project_list_pins_from_its_rows_and_filters_only_when_asked() {
    let mut rt = scene("sidebar-pinned", loom_app::SIZE);
    assert!(!has(&rt, "sidebar-filter"), "six projects need no filter field");
    assert!(inside(&rt, "sidebar-pinned-label", "sidebar-sort"), "Sort ends the first label");
    assert!(top_to_bottom(&row_tops(&rt, &["search-ranking", "billing-audit", "checkout-redesign", "design-system", "onboarding-emails", "kanji-notes"])));
    let (pinned_label, projects_label) = (el(&rt, "sidebar-pinned-label").rect[1], el(&rt, "sidebar-projects-label").rect[1]);
    assert!(pinned_label < el(&rt, "project:search-ranking").rect[1] && projects_label > el(&rt, "project:search-ranking").rect[1] && projects_label < el(&rt, "project:billing-audit").rect[1]);
    assert_eq!(el(&rt, "project:search-ranking").description.as_deref(), Some("Pinned, Unread"));

    // The Pin button under the pointer pins the row, and does not open it.
    let open = rt.state.current.clone();
    click(&mut rt, "project:design-system:pin");
    pump_until(&mut rt, 5.0, "pinned", |rt| rt.state.is_pinned("design-system"));
    assert_eq!(rt.state.current, open, "the Pin button does not open the project");
    settle(&mut rt);
    assert!(top_to_bottom(&row_tops(&rt, &["design-system", "search-ranking", "billing-audit"])), "pinned rows sort by name too");

    // The row's menu (a secondary press) unpins it.
    let (x, y) = rt.find("project:design-system").unwrap();
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    rt.frame(1.0 / 60.0);
    pump_until(&mut rt, 5.0, "the row menu", |rt| has(rt, "project-menu-pin"));
    assert_eq!(text_under(&rt, "project-menu-pin"), "Unpin project");
    click(&mut rt, "project-menu-pin");
    pump_until(&mut rt, 5.0, "unpinned", |rt| !rt.state.is_pinned("design-system") && rt.state.project_menu.is_none());

    // Option-Cmd-F shows the field even for a short list, with the caret in it.
    rt.key(rune::KeyEvent { key: rune::Key::Command('f'), mods: rune::Mods { cmd: true, alt: true, ..rune::Mods::default() } });
    pump_until(&mut rt, 5.0, "the filter field", |rt| has(rt, "sidebar-filter") && rt.state.project_filter.focused);
    type_text(&mut rt, "onb");
    pump_until(&mut rt, 5.0, "filtered by name", |rt| !has(rt, "project:billing-audit"));
    assert!(has(&rt, "project:onboarding-emails") && !has(&rt, "project:search-ranking"), "the filter narrows pinned rows too");
    // Return opens the top row; Escape empties the field, and a second Escape puts it away.
    enter(&mut rt);
    pump_until(&mut rt, 5.0, "the top row opened", |rt| rt.state.current.as_deref() == Some("onboarding-emails"));
    rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
    pump_until(&mut rt, 5.0, "emptied", |rt| rt.state.project_filter.text.is_empty() && has(rt, "project:billing-audit"));
    assert!(has(&rt, "sidebar-filter"), "the first Escape only empties the field");
    rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
    pump_until(&mut rt, 5.0, "put away", |rt| rt.state.sidebar_ui.filter_mode == loom_app::state::FilterVisibility::Auto && !has(rt, "sidebar-filter"));
}

/// A long list: the filter field shows above it with Sort beside it; a filter nothing matches says
/// so and offers the way back; a live order (Needs you first) moves rows only once the pointer
/// has left the sidebar.
#[test]
fn a_long_project_list_filters_above_itself_and_a_live_sort_waits_for_the_pointer() {
    use loom_core::model::ProjectSort;
    let mut rt = scene("sidebar-many", loom_app::SIZE);
    assert!(has(&rt, "sidebar-filter") && inside(&rt, "sidebar-filter-row", "sidebar-sort"));
    assert!(!inside(&rt, "sidebar-pinned-label", "sidebar-sort"), "one Sort button");
    assert_eq!((text_under(&rt, "sidebar-pinned-count"), text_under(&rt, "sidebar-projects-count")), ("2".to_owned(), "12".to_owned()));

    // A filter nothing matches: the words, and Clear filter.
    click(&mut rt, "sidebar-filter");
    type_text(&mut rt, "zebra");
    pump_until(&mut rt, 5.0, "no match", |rt| has(rt, "sidebar-filter-empty"));
    assert!(text_under(&rt, "sidebar-filter-empty").contains("No project name or status matches \u{201c}zebra\u{201d}."));
    click(&mut rt, "sidebar-filter-clear");
    pump_until(&mut rt, 5.0, "cleared", |rt| rt.state.project_filter.text.is_empty() && has(rt, "project:api-gateway"));
    assert!(has(&rt, "sidebar-filter"), "a long list keeps its field");

    // Needs you first, from the Sort menu: the pinned pair on top, then by urgency.
    click(&mut rt, "sidebar-sort");
    pump_until(&mut rt, 5.0, "the Sort menu", |rt| has(rt, "sidebar-sort:needs_you"));
    click(&mut rt, "sidebar-sort:needs_you");
    pump_until(&mut rt, 5.0, "sorted", |rt| rt.state.project_sort == ProjectSort::NeedsYou && rt.state.open_menu.is_none());
    settle(&mut rt);
    assert!(top_to_bottom(&row_tops(&rt, &["checkout-redesign", "webhook-sync", "audit-copy", "onboarding", "search-v2", "nightly", "q3-cleanup", "api-gateway"])));

    // Search v2 starts waiting on you while the pointer rests on the list: nothing moves...
    let (x, y) = rt.find("project:onboarding").unwrap();
    rt.pointer_move(x, y);
    settle(&mut rt);
    rt.update(|s: &mut UiState, _| {
        let t = &mut s.views.get_mut("search-v2").unwrap().threads[0];
        t.state = ThreadState::from_old(StateKind::WaitingOnYou, "Which index?");
    });
    settle(&mut rt);
    assert_eq!(text_under(&rt, "project:search-v2:status"), "Waiting on you · answer \"Which index?\" in Tokenize CJK queries");
    assert!(top_to_bottom(&row_tops(&rt, &["audit-copy", "onboarding", "search-v2"])), "no row moves under the pointer");
    // ...until the pointer leaves the sidebar.
    rt.pointer_move(900.0, 400.0);
    settle(&mut rt);
    assert!(top_to_bottom(&row_tops(&rt, &["webhook-sync", "search-v2", "audit-copy", "onboarding"])), "it moves up once the pointer is gone");
}

#[test]
fn sidebar_project_rows_show_the_most_urgent_live_status() {
    let rt = scene("sidebar-status", loom_app::SIZE);
    assert_eq!(text_under(&rt, "project:checkout-redesign:status"), "Waiting on you · allow Bash to run make test in Fix flaky test");
    assert_eq!(text_under(&rt, "project:webhook-sync:status"), "Failed · Retry dead-letter queue");
    assert_eq!(text_under(&rt, "project:audit-copy:status"), "No progress · Audit payment error copy · 25m");
    assert_eq!(text_under(&rt, "project:onboarding:status"), "Ready for review · Welcome email copy");
    assert_eq!(text_under(&rt, "project:search-v2:status"), "3 working");
    assert_eq!(text_under(&rt, "project:nightly:status"), "Parked on limit · resumes in 12m");
    assert_eq!(text_under(&rt, "project:q3-cleanup:status"), "Done · 5 threads");
    assert_eq!(text_under(&rt, "project:design-system:goal"), "Tokens, type scale and the button family.");
    assert!(!has(&rt, "project:design-system:status"));
    assert_eq!(text_under(&rt, "project:fresh-ideas:goal"), "No threads yet");
    // Top-aligned grid: every row's project label sits at the exact same y-offset inside its row.
    let offsets: Vec<f32> = ["checkout-redesign", "webhook-sync", "audit-copy", "onboarding", "search-v2", "nightly", "q3-cleanup", "design-system", "fresh-ideas"]
        .iter()
        .map(|slug| {
            let row = el(&rt, &format!("project:{slug}"));
            let lbl = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("label") && e.rect[1] >= row.rect[1] && e.rect[1] < row.rect[1] + row.rect[3]).unwrap();
            (lbl.rect[1] - row.rect[1]).round()
        })
        .collect();
    assert!(offsets.iter().all(|y| (*y - offsets[0]).abs() < 1.0), "names sit on a fixed vertical grid: {offsets:?}");
}

// ---- R4: interaction rules -------------------------------------------------------------------

/// The middle of a keyed element (for hovering).
fn centre(rt: &Runtime<UiState>, key: &str) -> (f32, f32) {
    let r = el(rt, key).rect;
    (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0)
}

fn frames(rt: &mut Runtime<UiState>, n: usize) {
    for _ in 0..n {
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn the_send_control_carries_the_enter_rule_in_both_composers() {
    let rules = json!([
        coord("long job", "Started **Long job**.", json!([{"type": "start_thread", "title": "Long job", "prompt": "do the long job", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "do the long job"}, "script": [{"text": "Starting.", "delay_ms": 5}, {"tool": "Bash", "input": {"command": "sleep 3"}, "run_ms": 1800, "result": "ok"}, {"report": {"status": "done", "summary": "Long job done"}}]},
        {"when": {"role": "coordinator", "event_contains": "slow question"}, "delay_ms": 1800, "envelope": {"say": "Slow answer.", "actions": []}},
        coord("held one", "Held answer.", json!([])),
    ]);
    let f = Fake::new("r4-send", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);

    // Idle: "Send", what Enter does in its tooltip, no hint paragraph, no Stop.
    let (label, tip) = send_control(&rt, "composer-send");
    assert_eq!((label.as_str(), tip.as_str()), ("Send", "Enter sends · Shift+Enter adds a line"));
    assert!(!has(&rt, "composer-hint") && !has(&rt, "composer-stop"));

    // Mid-turn: "Queue" with Stop beside it, both visible; the label holds with nothing typed.
    send_message(&mut rt, "slow question");
    pump_until(&mut rt, 10.0, "Queue mid-turn", |rt| has(rt, "composer-stop") && send_control(rt, "composer-send").0 == "Queue");
    assert_eq!(send_control(&rt, "composer-send").1, "Enter queues this behind the coordinator's turn · Cmd+Enter stops the turn and sends");
    assert!(rt.state.draft.text.is_empty(), "the label does not depend on a draft");
    let (stop, send) = (el(&rt, "composer-stop").rect, el(&rt, "composer-send").rect);
    assert!(stop[0] + stop[2] <= send[0] + 0.5 && (stop[1] - send[1]).abs() < 8.0, "Stop sits beside Queue: {stop:?} {send:?}");
    assert_eq!(el(&rt, "composer-stop").help.as_deref(), Some("Stop the coordinator's turn"));
    // Pressing the labelled button does what it says: the message is queued, not sent.
    click(&mut rt, "composer-input");
    type_text(&mut rt, "held one");
    click(&mut rt, "composer-send");
    pump_until(&mut rt, 5.0, "the queued row", |rt| keys(rt, "cqueue:").iter().any(|k| k.ends_with(":remove")));
    assert!(!rt.state.view().unwrap().conv.iter().any(|e| e.text() == "held one"), "queued, not in the conversation yet");
    // Stop ends the turn; the queued message goes next and the label is Send again.
    click(&mut rt, "composer-stop");
    pump_until(&mut rt, 15.0, "the held message answered", |rt| screen_text(rt).contains("Held answer."));
    pump_until(&mut rt, 10.0, "Send again", |rt| !rt.state.view().unwrap().busy && send_control(rt, "composer-send").0 == "Send");
    pump_until(&mut rt, 5.0, "Stop gone", |rt| !has(rt, "composer-stop"));

    // The thread composer: "Send" idle, "Queue" mid-turn with secondary "Steer", never a hint paragraph or an inline label.
    send_message(&mut rt, "A long job please");
    pump_until(&mut rt, 20.0, "the thread card", |rt| has(rt, "thread-card:t-0001"));
    click(&mut rt, "thread-card:t-0001");
    pump_until(&mut rt, 20.0, "Queue while the turn runs", |rt| has(rt, "thread-composer-send") && send_control(rt, "thread-composer-send").0 == "Queue");
    assert_eq!(send_control(&rt, "thread-composer-send").1, "Enter queues for after this turn · Cmd+Shift+Enter steers now · Cmd+Enter stops and sends");
    assert_eq!(send_control(&rt, "thread-composer-steer"), ("Steer".into(), "Steer the running turn (Cmd+Shift+Enter)".into()));
    assert!(!has(&rt, "thread-composer-hint") && !screen_text(&rt).contains("Goes straight to this thread"));
    pump_until(&mut rt, 20.0, "Send once idle", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() != StateKind::Working) && send_control(rt, "thread-composer-send").0 == "Send");
    assert!(!has(&rt, "thread-composer-steer"), "Steer hides once idle");
    assert_eq!(send_control(&rt, "thread-composer-send").1, "Enter sends to this thread · Shift+Enter adds a line");
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn the_revert_menu_opens_from_its_trigger_with_the_three_choices() {
    let mut rt = scene("thread-checkpoints", (1280.0, 800.0));
    // Four checkpoints after Start, four Revert controls; the Start row has none.
    assert_eq!(keys(&rt, "checkpoint:").iter().filter(|k| k.ends_with(":revert")).count(), 4);
    assert!(text_under(&rt, "checkpoint:1").contains("Start") && !has(&rt, "checkpoint:1:revert"));
    assert!(!has(&rt, "checkpoint:3:files"), "the reverts are behind the one control");

    // The menu enters with the house motion: partly faded and scaled just after the press.
    click(&mut rt, "checkpoint:3:revert");
    frames(&mut rt, 2);
    let surface = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("checkpoint-menu:3-menu")).expect("the menu surface");
    assert!(surface.opacity < 0.99 || surface.scale < 0.999, "an entrance, not a cut: {} {}", surface.opacity, surface.scale);
    frames(&mut rt, 30);
    for what in ["files", "chat", "both"] {
        assert!(has(&rt, &format!("checkpoint:3:{what}")), "{what}");
    }
    // Anchored to its trigger: just under it, right edges aligned.
    let (t, m) = (el(&rt, "checkpoint:3:revert").rect, el(&rt, "checkpoint-menu:3-menu").rect);
    assert!(m[1] >= t[1] + t[3] - 0.5 && m[1] - (t[1] + t[3]) < 12.0, "under its trigger: {t:?} {m:?}");
    assert!(((m[0] + m[2]) - (t[0] + t[2])).abs() < 1.0, "right edges meet: {t:?} {m:?}");
    // "Revert both" is undoable, so it uses neutral ink matching "Revert files" (never Waiting Amber).
    let both = rt.elements().into_iter().find(|e| e.path.contains("/checkpoint:3:both/") && e.text.as_deref() == Some("Revert both")).unwrap();
    let files = rt.elements().into_iter().find(|e| e.path.contains("/checkpoint:3:files/") && e.text.as_deref() == Some("Revert files")).unwrap();
    assert_eq!(both.text_color, files.text_color);
    let warn = loom_app::theme::kit(false).c.warning.icon;
    assert_ne!(both.text_color, Some(warn));

    // While the thread works, every option is disabled and says why.
    rt.update(|s, _| s.view_mut().unwrap().threads[0].state = ThreadState::Working);
    frames(&mut rt, 10);
    let words = text_under(&rt, "checkpoint-menu:3-menu");
    assert_eq!(words.matches("The thread is working: stop it or wait for the turn to end").count(), 3, "{words}");
    // A disabled option does nothing.
    click(&mut rt, "checkpoint:3:chat");
    assert_eq!(rt.state.open_menu.as_deref(), Some("checkpoint-menu:3"), "a disabled choice leaves the menu open");
}

#[test]
fn icon_only_controls_show_their_label_after_a_short_delay_then_at_once() {
    let mut rt = scene("composer-idle", (1280.0, 800.0));
    let (x, y) = centre(&rt, "settings-open");
    rt.pointer_move(x, y);
    frames(&mut rt, 6);
    assert!(rt.help_tooltip().is_none(), "not at once: a short delay first");
    frames(&mut rt, 40);
    assert_eq!(rt.help_tooltip().map(|(t, _)| t.to_owned()).as_deref(), Some("Project Settings · ⌘;"));
    // The next icon along the toolbar: its label at once, no second wait.
    let (x, y) = centre(&rt, "needs-toggle");
    rt.pointer_move(x, y);
    frames(&mut rt, 3);
    assert_eq!(rt.help_tooltip().map(|(t, _)| t.to_owned()).as_deref(), Some("Hide Needs you · ⌥⌘I"));
}

// ---- R5: language, settings, icons, light ----

fn project_json(f: &Fake) -> String {
    std::fs::read_to_string(f.home.join("projects/demo/project.json")).unwrap_or_default()
}

fn esc(rt: &mut Runtime<UiState>) {
    rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
    rt.frame(1.0 / 60.0);
}

#[test]
fn settings_save_on_blur_enter_and_leaving_and_escape_restores() {
    use loom_app::state::Screen;
    let f = Fake::new("r5-settings", json!([]));
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    click(&mut rt, "settings-open");
    pump_until(&mut rt, 5.0, "settings", |rt| rt.state.screen == Screen::Settings && has(rt, "settings-name"));
    assert!(keys(&rt, "settings-").iter().all(|k| !k.contains("save") && !k.contains("discard")));

    click(&mut rt, "settings-name");
    type_text(&mut rt, " v2");
    for _ in 0..10 { rt.frame(1.0 / 60.0); }
    assert!(!has(&rt, "settings-saved:settings-name") && !project_json(&f).contains("Demo v2"));
    rt.update(|_, tx| tx.blur());
    pump_until(&mut rt, 2.0, "Saved beside the field", |rt| has(rt, "settings-saved:settings-name"));
    assert_eq!(text_under(&rt, "settings-saved:settings-name"), "Saved");
    pump_until(&mut rt, 5.0, "the hub has the name", |rt| rt.state.project().is_some_and(|p| p.name == "Demo v2") && project_json(&f).contains("\"Demo v2\""));
    pump_until(&mut rt, 5.0, "the mark goes", |rt| !has(rt, "settings-saved:settings-name"));

    click(&mut rt, "settings-name");
    type_text(&mut rt, " draft");
    pump_until(&mut rt, 2.0, "typed", |rt| rt.state.name_edit.text == "Demo v2 draft");
    esc(&mut rt);
    pump_until(&mut rt, 2.0, "restored", |rt| rt.state.name_edit.text == "Demo v2");
    assert_eq!(rt.state.screen, Screen::Settings);
    rt.update(|_, tx| tx.blur());
    for _ in 0..20 { rt.frame(1.0 / 60.0); }
    assert!(project_json(&f).contains("\"Demo v2\"") && !project_json(&f).contains("draft"));

    click(&mut rt, "settings-name");
    type_text(&mut rt, "!");
    enter(&mut rt);
    pump_until(&mut rt, 2.0, "Saved", |rt| has(rt, "settings-saved:settings-name"));
    pump_until(&mut rt, 5.0, "Enter saved it", |rt| rt.state.project().is_some_and(|p| p.name == "Demo v2!"));

    rt.update(|s, _| s.settings_tab = loom_app::state::SettingsTab::Workflow);
    pump_until(&mut rt, 3.0, "the workflow tab", |rt| has(rt, "settings-go-ahead"));
    reveal(&mut rt, "settings-go-ahead");
    click(&mut rt, "settings-go-ahead");
    pump_until(&mut rt, 2.0, "Saved beside the switch", |rt| has(rt, "settings-saved:settings-go-ahead"));
    pump_until(&mut rt, 5.0, "the switch applied", |rt| rt.state.project().is_some_and(|p| p.require_go_ahead == Some(true)));

    rt.update(|s, _| s.settings_tab = loom_app::state::SettingsTab::General);
    pump_until(&mut rt, 3.0, "the general tab", |rt| has(rt, "settings-goal"));
    reveal(&mut rt, "settings-goal");
    click(&mut rt, "settings-goal");
    type_text(&mut rt, "Ship it");
    click(&mut rt, "settings-back");
    pump_until(&mut rt, 5.0, "back on the main screen", |rt| rt.state.screen == Screen::Main);
    pump_until(&mut rt, 5.0, "the goal saved", |rt| rt.state.project().is_some_and(|p| p.goal.ends_with("Ship it")));

    click(&mut rt, "settings-open");
    pump_until(&mut rt, 5.0, "settings again", |rt| rt.state.screen == Screen::Settings && has(rt, "settings-name"));
    click(&mut rt, "settings-name");
    esc(&mut rt);
    for _ in 0..5 { rt.frame(1.0 / 60.0); }
    if rt.state.screen == Screen::Settings { esc(&mut rt); }
    pump_until(&mut rt, 2.0, "Escape went back", |rt| rt.state.screen == Screen::Main);
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn the_rail_and_overview_use_plain_display_states() {
    let rt = scene("overview-states", (1280.0, 1100.0));
    // Overview has 3 clean tabs (Plan, Files, and Scheduled) — Threads tab was removed to eliminate duplication with the right rail.
    let tabs = text_under(&rt, "overview-tabs");
    assert!(tabs.contains("Plan") && tabs.contains("Files") && tabs.contains("Scheduled") && !tabs.contains("Threads"), "{tabs}");
    let screen = screen_text(&rt);
    for word in ["Landing", "Idle", "Resolved"] {
        assert!(!screen.contains(word), "{word} on screen");
    }
    // What counts as waiting on you is unchanged: the queue's asks hold the park with the question.
    let asks: Vec<String> = keys(&rt, "needs-ask:").into_iter().filter(|k| k.matches(':').count() == 1).collect();
    assert_eq!(asks, ["needs-ask:t-0003", "needs-ask:t-0008"], "the question and the manual park, two asks");
}

// ---- Files named in messages open ----

#[test]
fn file_references_in_messages_are_links_that_open_the_file() {
    let mut rt = scene("path-links", (1280.0, 900.0));
    let project = rt.state.home.join("projects/checkout-redesign");
    let folder = project.join("library/artifacts/t-0005");
    rt.take_path_requests();
    // Code that names a file that exists, a Markdown link by relative path, one to a folder, and
    // one to an absolute path with spaces and parentheses in it (CommonMark alone keeps that text).
    let after = folder.join("footer-after.png");
    let spaced = project.join("library/Loom Dev/Application Support/compare (1).html");
    let cases = [(after.display().to_string(), after.clone()), ("library/artifacts/t-0005/footer-before.png".to_owned(), folder.join("footer-before.png")), (folder.display().to_string(), folder.clone())];
    for (link, opens) in cases {
        let (x, y) = rt.find(&link).unwrap_or_else(|| panic!("no link to {link}"));
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
        let asked = rt.take_path_requests();
        assert!(matches!(asked.as_slice(), [r] if r.path == opens && r.action == rune::PathAction::Open), "{link}: {asked:?}");
    }
    // HTML file links (including paths with spaces and parentheses) open in the in-app Artifact Viewer.
    let spaced_link = spaced.display().to_string();
    let (x, y) = rt.find(&spaced_link).unwrap_or_else(|| panic!("no link to {spaced_link}"));
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert!(rt.take_path_requests().is_empty(), "HTML link should open in Artifact Viewer, not OS opener");
    assert_eq!(rt.state.viewer.as_ref().map(|v| v.path.as_path()), Some(spaced.as_path()));
    esc(&mut rt);
    rt.frame(1.0 / 60.0);
    assert!(!screen_text(&rt).contains("](/"), "a link shows as raw Markdown");
    // Code that names nothing there stays code: no link for it.
    for gone in ["library/artifacts/t-0005/gone.png", "footer-before.png", "cartTotal()"] {
        assert!(rt.find(gone).is_none(), "{gone} is a link");
    }
    // A link to the web goes to the browser, not to the file opener.
    let (x, y) = rt.find("https://example.com/docs").expect("web link");
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert!(rt.take_path_requests().is_empty());
}

#[test]
fn a_thread_message_looks_in_the_project_then_the_worktree() {
    let mut rt = scene("path-links-thread", loom_app::SIZE);
    let work = rt.state.home.join("worktrees/t-0001");
    rt.take_path_requests();
    let file = work.join("src/cart/total.ts");
    // `src/cart/total.ts:15` is in the worktree only; the line tail is dropped.
    let (x, y) = rt.find(&file.display().to_string()).expect("worktree file link");
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    let asked = rt.take_path_requests();
    assert!(matches!(asked.as_slice(), [r] if r.path == file), "{asked:?}");
    assert!(rt.find("src/cart/missing.ts").is_none() && rt.find(&work.join("src/cart/missing.ts").display().to_string()).is_none());
}

#[test]
fn bare_urls_in_user_bubbles_open_in_the_browser_without_trailing_punctuation() {
    // Coordinator user bubble: both https:// and http:// links work and leave `)?` outside.
    let mut rt = scene("path-links", (1280.0, 900.0));
    rt.take_url_requests();
    for url in ["https://github.com/acme/storefront/pull/189", "http://localhost:3000/cart"] {
        let (x, y) = rt.find(url).unwrap_or_else(|| panic!("coordinator user bubble missing link {url}"));
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.take_url_requests(), [url], "clicking {url} in coordinator user bubble");
    }
    assert!(rt.find("http://localhost:3000/cart)?").is_none(), "trailing punctuation must not be linked");

    // Dragging across the user bubble selects text without opening the URL.
    let user_n = rt.state.view().unwrap().conv.iter().rev().find(|e| matches!(e.body, ConvBody::User { .. })).unwrap().n;
    let bubble_key = format!("entry:{user_n}:bubble");
    let bubble = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(bubble_key.as_str())).expect("user bubble").rect;
    let (x0, y0) = (bubble[0] + 20.0, bubble[1] + 16.0);
    let (x1, y1) = (bubble[0] + bubble[2] - 20.0, bubble[1] + bubble[3] - 16.0);
    rt.pointer_move(x0, y0);
    rt.pointer_down(x0, y0);
    for step in 1..=8 {
        let t = step as f32 / 8.0;
        rt.pointer_move(x0 + (x1 - x0) * t, y0 + (y1 - y0) * t);
    }
    rt.pointer_up(x1, y1);
    rt.frame(1.0 / 60.0);
    assert!(rt.selected_text().is_some_and(|t| t.contains("https://github.com/acme/storefront/pull/189")), "drag selection over user bubble preserves text selection: {:?}", rt.selected_text());
    assert!(rt.take_url_requests().is_empty(), "drag selection must not trigger link open");

    // Thread user bubble: bare URL opens without swallowing the trailing comma.
    let mut rt = scene("path-links-thread", loom_app::SIZE);
    rt.take_url_requests();
    let url = "https://github.com/acme/storefront/pull/189";
    let (x, y) = rt.find(url).expect("thread user bubble missing link");
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.take_url_requests(), [url], "clicking {url} in thread user bubble");
    assert!(rt.find("https://github.com/acme/storefront/pull/189,").is_none(), "trailing comma must not be linked");

    // Coordinator user bubble with both a thread mention and a bare URL: each opens its own target.
    let mut rt = scene("path-links", (1280.0, 900.0));
    rt.update(|s, _| {
        if let Some(e) = s.view_mut().unwrap().conv.iter_mut().rev().find(|e| matches!(e.body, ConvBody::User { .. })) {
            *e.body.text_mut().unwrap() = "Compare @t-0002 with https://example.com/pr/42.".into();
        }
    });
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    rt.take_url_requests();
    let (x, y) = rt.find("https://example.com/pr/42").expect("bare URL beside mention");
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.take_url_requests(), ["https://example.com/pr/42"]);
    assert!(rt.find("https://example.com/pr/42.").is_none());
    let (mx, my) = rt.find("loom-thread:t-0002").expect("mention beside bare URL");
    rt.pointer_move(mx, my);
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.open_thread.as_deref(), Some("t-0002"));
}

// ---- R6: space and navigation ----

#[cfg(test)]
/// Characters on each full line (every line but the last) of thread prose `src` laid out `width`
/// points wide, as the thread panel lays it out: the same Markdown, kit and scale, with a mark on
/// every word so each word's line can be read from its mark.
fn chars_per_line(src: &str, width: f32) -> Vec<usize> {
    struct St {
        src: String,
        words: Vec<std::ops::Range<usize>>,
        width: f32,
    }
    fn view(s: &St, cx: &mut rune::Cx<St>) -> rune::El {
        let k = loom_app::theme::kit(cx.system_dark());
        let marks: Vec<_> = s.words.iter().enumerate().map(|(i, r)| (r.clone(), rune_kit::markdown::Highlight::new().key(format!("w{i}")))).collect();
        rune::col().w_full().child(rune::col().w(s.width).child(rune_kit::Markdown::new(s.src.clone()).selectable(true).wrap_anywhere(true).highlights(marks).build(&k)))
    }
    let (text, _) = loom_app::prose::whole_code(src);
    let mut words = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices().chain(std::iter::once((text.len(), ' '))) {
        match (c == ' ', start) {
            (true, Some(a)) => {
                words.push(a..i);
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    let n = words.len();
    let lens: Vec<usize> = words.iter().map(|r| text[r.clone()].chars().filter(|c| !matches!(*c as u32, 0x2060)).count()).collect();
    let st = St { src: text, words, width };
    let spec = rune::AppSpec { fonts: loom_app::theme::FONTS, families: loom_app::theme::FAMILIES, ..rune::AppSpec::new("measure", (width + 40.0, 800.0), || St { src: String::new(), words: Vec::new(), width: 0.0 }, view) };
    let mut rt = rune::App::new(spec).init(move || st).headless_runtime((width + 40.0, 800.0), Env::new(false, 2.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let els = rt.elements();
    let y = |i: usize| els.iter().find(|e| e.key.as_deref() == Some(format!("w{i}").as_str())).map(|e| e.rect[1]).unwrap_or_else(|| panic!("no mark for word {i}"));
    let mut lines: Vec<usize> = Vec::new();
    let mut last = f32::NEG_INFINITY;
    for (i, len) in lens.iter().enumerate().take(n) {
        let wy = y(i);
        if wy > last + 1.0 {
            lines.push(*len);
            last = wy;
        } else if let Some(cur) = lines.last_mut() {
            *cur += 1 + len;
        }
    }
    lines.pop();
    lines
}

/// The width the thread panel gives a paragraph of prose (a transcript item's column).
fn prose_width(rt: &Runtime<UiState>, item: &str) -> f32 {
    el(rt, item).rect[2]
}

/// A known paragraph of thread prose: the fifth transcript item of `thread-open`.
const KNOWN: &str = "The failure only happens when the run crosses midnight UTC: the test builds a cart with `new Date()` and the tax table is keyed by day. There is also a real bug: half-cent amounts round down in `applyTax`.";

#[test]
fn the_thread_panel_holds_about_45_characters_per_line() {
    // At the standard window the panel opens at its default width: about 50 characters a line.
    let mut rt = scene("thread-open", loom_app::SIZE);
    let w = prose_width(&rt, "item:5");
    let wide = chars_per_line(KNOWN, w);
    eprintln!("1280x800: panel {} pt, prose {w} pt, characters per full line {wide:?}", el(&rt, "inspector-pane").rect[2]);
    let wide_mean = wide.iter().sum::<usize>() as f32 / wide.len() as f32;
    assert!(wide.len() >= 2 && wide_mean >= 45.0 && wide.iter().all(|&n| n >= 40), "{wide:?} characters per line at 1280");
    // Narrowed by hand as far as it goes: still ~40 characters a line.
    rt.update(|s, _| {
        let min = s.inspector.min_width();
        s.inspector.set_width(min)
    });
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    let w = prose_width(&rt, "item:5");
    let narrow = chars_per_line(KNOWN, w);
    eprintln!("1280x800 at the panel's minimum: panel {} pt, prose {w} pt, characters per full line {narrow:?}", el(&rt, "inspector-pane").rect[2]);
    let mean = narrow.iter().sum::<usize>() as f32 / narrow.len() as f32;
    assert!(mean >= 38.0 && narrow.iter().all(|&n| n >= 34), "{narrow:?} characters per line at the minimum");
    // Before R6 the panel opened at 380 points.
    rt.update(|s, _| s.inspector.set_width(380.0));
    frames(&mut rt, 60);
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    eprintln!("before R6 (380 pt panel): characters per full line {:?}", chars_per_line(KNOWN, prose_width(&rt, "item:5")));
}

#[test]
fn the_queue_floats_before_the_centre_gets_narrow() {
    use loom_app::view::queue::CENTRE_MIN;
    // Wide enough: the queue is docked, and the centre keeps at least its minimum.
    let rt = scene("thread-open", loom_app::SIZE);
    let (main, rail) = (el(&rt, "main-pane").rect[2], el(&rt, "inspector-pane").rect[2]);
    assert!(main >= CENTRE_MIN, "the centre keeps its width: {main}");
    assert!(rail >= loom_app::rail::RAIL.1, "the queue is docked: {rail}");
    assert!(!has(&rt, "needs-badge"));
    // Too narrow to dock it: the queue leaves the layout, the badge opens it, and the centre keeps the width.
    for size in [(1000.0, 700.0), (900.0, 560.0)] {
        let rt = scene("thread-open", size);
        let (side, main, rail) = (el(&rt, "sidebar-pane").rect[2], el(&rt, "main-pane").rect[2], el(&rt, "inspector-pane").rect[2]);
        assert!(rail < 1.0, "{size:?}: no docked queue ({rail})");
        assert!(main >= CENTRE_MIN, "{size:?}: the centre keeps its width: {main}");
        assert!(side >= loom_app::rail::SIDEBAR.1, "{size:?}: the sidebar keeps its width: {side}");
        assert!(has(&rt, "needs-badge"), "{size:?}: the badge is the way to the queue");
    }
}

#[test]
fn inline_code_moves_to_the_next_line_whole() {
    let rt = scene("code-wrap", loom_app::SIZE);
    let els = rt.elements();
    let marks: Vec<_> = els.iter().filter(|e| e.key.as_deref() == Some("item:2:code:0") && !e.exiting).collect();
    assert_eq!(marks.len(), 1, "one fragment: the span is on one line");
    let para = els.iter().find(|e| e.text.as_deref().is_some_and(|t| t.contains("The total is computed twice"))).unwrap();
    let lh = para.text_style.as_ref().unwrap().line_height;
    let m = marks[0].rect;
    assert!(m[3] < lh * 1.5, "the span's rect is one line tall: {m:?}, line {lh}");
    // It sits at the start of a line (it moved down whole) below the paragraph's first line.
    assert!(m[0] - para.rect[0] - para.inset[0] < 8.0 && m[1] > para.rect[1] + lh * 0.5, "the span starts a line: {m:?} in {:?}", para.rect);
}

/// Every element lies across within its parent, outside horizontal scrolling and a parent that
/// draws nothing (zero width).
fn overflowing(rt: &Runtime<UiState>) -> Vec<String> {
    let els = rt.elements();
    let hscroll = |mut i: usize| loop {
        if els[i].scroll_axes[0] {
            return true;
        }
        match els[i].parent {
            Some(p) => i = p,
            None => return false,
        }
    };
    let mut out = Vec::new();
    for e in &els {
        let Some(p) = e.parent else { continue };
        // The activity rail runs in the margin left of the column on purpose, behind the entry
        // (DESIGN.md, Activity rail), and the head's sweep slides across its clipped row.
        if e.key.as_deref().is_some_and(|k| k.starts_with("rail:") && (k.ends_with(":deco") || k.ends_with(":sweep"))) {
            continue;
        }
        // Upstream `rune-kit` DiffView hunk-gap `inner` row stays single-line when soft-wrap is
        // enabled; Loom clips it via `clip_rounded(0.0)` and fades its trailing edge (`diff-edge-fade`).
        if e.key.as_deref() == Some("inner") && els[p].key.as_deref().is_some_and(|k| k.starts_with("df") && k.contains(".g")) {
            continue;
        }
        let pr = els[p].rect;
        if e.exiting || e.rect[2] <= 0.0 || e.rect[3] <= 0.0 || e.opacity <= 0.01 || pr[2] <= 0.0 || hscroll(p) {
            continue;
        }
        if e.rect[0] < pr[0] - 0.5 || e.rect[0] + e.rect[2] > pr[0] + pr[2] + 0.5 {
            out.push(format!("{} {:?} ({}) past {} {:?}", e.key.clone().unwrap_or_else(|| e.path.clone()), e.rect, e.text.clone().unwrap_or_default().chars().take(30).collect::<String>(), els[p].key.clone().unwrap_or_else(|| els[p].path.clone()), pr));
        }
    }
    out
}

#[test]
fn nothing_overflows_its_container_at_the_minimum_window() {
    for name in ["conversation", "thread-open", "overview-groups", "permission", "composer-midturn", "context", "long-values", "code-wrap", "rail-empty", "rail-empty-opened", "review", "settings-general", "strip-crowded"] {
        let rt = scene(name, (900.0, 560.0));
        let bad = overflowing(&rt);
        assert!(bad.is_empty(), "{name} at 900x560: {} element(s) cross their container:\n{}", bad.len(), bad.join("\n"));
    }
}

/// How wide the rail is drawn (its slot springs to 0 when it closes; its contents stay mounted).
fn rail_width(rt: &Runtime<UiState>) -> f32 {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some("inspector-pane")).map_or(0.0, |e| e.rect[2])
}

#[test]
fn a_fresh_project_opens_with_the_rail_hidden_and_its_first_thread_opens_it() {
    let rules = json!([coord("start it", "Started **Fix tests**.", json!([{"type": "start_thread", "title": "Fix tests", "prompt": "do the work", "repo": "demo", "kind": "code"}])), quiet_reports(), {"when": {"role": "thread", "contains": "do the work"}, "script": [{"report": {"status": "done", "summary": "Done"}}]}]);
    let f = Fake::new("r6-rail", rules.clone());
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    pump_until(&mut rt, 10.0, "the rail hidden", |rt| rt.state.view().is_some_and(|v| v.threads_load == loom_app::state::ThreadsLoad::Loaded) && !rt.state.inspector.is_open() && rail_width(rt) < 1.0);
    // The conversation has the width the rail would take.
    assert!(el(&rt, "main-pane").rect[2] > 900.0, "the conversation uses the width: {}", el(&rt, "main-pane").rect[2]);
    // The toggle still opens it: Plan and Context are there.
    click(&mut rt, "needs-toggle");
    pump_until(&mut rt, 5.0, "the queue by hand", |rt| rail_width(rt) >= loom_app::rail::RAIL.1 && has(rt, "needs-sheet-context") && has(rt, "needs-sheet-plan"));
    click(&mut rt, "needs-toggle");
    pump_until(&mut rt, 5.0, "closed again", |rt| rail_width(rt) < 1.0);
    loom_app::bridge::shutdown(&mut rt.state);
    drop(rt);

    // Untouched, the first thread opens the rail by itself.
    let f = Fake::new("r6-rail-first", rules.clone());
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    pump_until(&mut rt, 10.0, "the rail hidden", |rt| rt.state.view().is_some_and(|v| v.threads_load == loom_app::state::ThreadsLoad::Loaded) && rail_width(rt) < 1.0);
    send_message(&mut rt, "start it");
    pump_until(&mut rt, 20.0, "the rail opens at the first thread", |rt| rt.state.inspector.is_open() && rail_width(rt) >= loom_app::rail::RAIL.1 && ["needs-line:t-0001", "needs-ready:t-0001", "needs-ask:t-0001"].iter().any(|k| has(rt, k)));
    loom_app::bridge::shutdown(&mut rt.state);
    drop(rt);

    // Closed by hand in this session, it stays closed.
    let f = Fake::new("r6-rail-closed", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    pump_until(&mut rt, 10.0, "the rail hidden", |rt| rt.state.view().is_some_and(|v| v.threads_load == loom_app::state::ThreadsLoad::Loaded) && rail_width(rt) < 1.0);
    click(&mut rt, "needs-toggle");
    pump_until(&mut rt, 5.0, "opened by hand", |rt| rail_width(rt) >= loom_app::rail::RAIL.1 && has(rt, "needs-sheet-context"));
    click(&mut rt, "needs-toggle");
    pump_until(&mut rt, 5.0, "closed by hand", |rt| rail_width(rt) < 1.0);
    send_message(&mut rt, "start it");
    pump_until(&mut rt, 20.0, "the thread exists", |rt| rt.state.thread("t-0001").is_some());
    frames(&mut rt, 30);
    assert!(!rt.state.inspector.is_open() && rail_width(&rt) < 1.0, "the user closed it: the first thread leaves it closed");
    loom_app::bridge::shutdown(&mut rt.state);
}

/// Keys of the elements drawn in the titlebar row (above the toolbar band's bottom), on screen.
fn titlebar_keys(rt: &Runtime<UiState>) -> std::collections::BTreeSet<String> {
    let band = rune_kit::shell::TOOLBAR_HEIGHT + 8.0;
    rt.elements()
        .into_iter()
        .filter(|e| !e.exiting && e.opacity > 0.01 && e.rect[2] > 0.0 && e.rect[3] > 0.0 && e.rect[1] + e.rect[3] <= band + 0.5 && e.rect[0] < loom_app::SIZE.0)
        .filter_map(|e| e.key)
        .collect()
}

#[test]
fn full_window_surfaces_keep_the_main_titlebar_row_and_back_sits_below_it() {
    use loom_app::state::Screen;
    let main = titlebar_keys(&scene("conversation", loom_app::SIZE));
    assert!(main.contains("title"));
    let band = rune_kit::shell::TOOLBAR_HEIGHT + 8.0;
    for (name, back) in [("settings-general", "settings-back"), ("loom-settings", "loom-settings-back")] {
        let mut rt = scene(name, loom_app::SIZE);
        let row = titlebar_keys(&rt);
        let extra: Vec<_> = row.difference(&main).collect();
        assert!(extra.is_empty(), "{name}: the titlebar row has {extra:?}, which the main screen does not");
        let expected_title = if name == "loom-settings" { "Loom".to_owned() } else { rt.state.project().unwrap().name.clone() };
        assert_eq!(text_under(&rt, "title"), expected_title, "{name}: leading title matches surface scope");
        assert!(!row.iter().any(|k| k.ends_with("-back")), "{name}: no Back in the titlebar row");
        let b = el(&rt, back);
        assert!(b.rect[1] >= band - 0.5, "{name}: Back is below the titlebar row: {:?}", b.rect);
        assert!(inside(&rt, "page-header", back) && inside(&rt, "page-header", "page-title"), "{name}: Back and the title share the content header");
        // Escape still goes back.
        esc(&mut rt);
        pump_until(&mut rt, 5.0, "back on the main screen", |rt| rt.state.screen == Screen::Main);
    }
}

#[test]
fn the_policy_script_field_refuses_a_bad_path_saves_an_executable_and_clears() {
    use loom_app::state::{Screen, SettingsTab};
    use std::os::unix::fs::PermissionsExt;
    let f = Fake::new("pre-tool-settings", json!([]));
    let script = f.home.parent().unwrap().join(format!("loom-policy-{}.sh", std::process::id()));
    std::fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = script.to_string_lossy().into_owned();
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    click(&mut rt, "settings-open");
    pump_until(&mut rt, 5.0, "settings", |rt| rt.state.screen == Screen::Settings);
    rt.update(|s, _| s.settings_tab = SettingsTab::Workflow);
    pump_until(&mut rt, 3.0, "the policy script field", |rt| has(rt, "settings-pre-tool"));
    reveal(&mut rt, "settings-pre-tool");
    assert_eq!(text_under(&rt, "settings-pre-tool-status"), "Off");
    let words = screen_text(&rt);
    assert!(words.contains("fail-closed") && words.contains("Non-zero exit blocks"), "the field says what the script does: {words}");
    assert!(!rt.elements().iter().any(|e| e.key.as_deref() == Some("settings-pre-tool-clear") && e.focusable), "nothing to clear yet");

    // A relative path is refused under the field, stays as typed, and is never sent.
    click(&mut rt, "settings-pre-tool");
    type_text(&mut rt, "policy.sh");
    enter(&mut rt);
    pump_until(&mut rt, 2.0, "the reason under the field", |rt| has(rt, "write-error:settings-pre-tool"));
    assert!(text_under(&rt, "write-error:settings-pre-tool").contains("must be absolute"), "{}", text_under(&rt, "write-error:settings-pre-tool"));
    assert!(!has(&rt, "settings-saved:settings-pre-tool"));
    assert_eq!(rt.state.pre_tool_edit.text, "policy.sh");
    assert!(rt.state.project().unwrap().pre_tool.is_none() && !project_json(&f).contains("pre_tool"));

    // Escape puts back the saved value (empty) and the error goes with it.
    esc(&mut rt);
    pump_until(&mut rt, 2.0, "restored", |rt| rt.state.pre_tool_edit.text.is_empty() && !has(rt, "write-error:settings-pre-tool"));

    // An absolute path to an executable file saves, says so, and shows as on.
    rt.update(|s, _| s.pre_tool_edit = rune::TextEdit::new(""));
    click(&mut rt, "settings-pre-tool");
    type_text(&mut rt, &path);
    enter(&mut rt);
    pump_until(&mut rt, 2.0, "Saved", |rt| has(rt, "settings-saved:settings-pre-tool"));
    pump_until(&mut rt, 5.0, "the hub has the script", |rt| rt.state.project().is_some_and(|p| p.pre_tool.as_deref() == Some(path.as_str())));
    assert!(project_json(&f).contains(&format!("\"pre_tool\": \"{path}\"")), "{}", project_json(&f));
    pump_until(&mut rt, 2.0, "on", |rt| text_under(rt, "settings-pre-tool-status") == format!("On: {path}"));
    assert!(!has(&rt, "write-error:settings-pre-tool"));

    // Clear turns it off.
    rt.update(|_, tx| tx.blur());
    click(&mut rt, "settings-pre-tool-clear");
    pump_until(&mut rt, 5.0, "the script is off", |rt| rt.state.project().is_some_and(|p| p.pre_tool.is_none()));
    pump_until(&mut rt, 2.0, "off", |rt| text_under(rt, "settings-pre-tool-status") == "Off");
    assert!(!project_json(&f).contains("pre_tool") && rt.state.pre_tool_edit.text.is_empty());

    // Choose picks the file through the open panel and saves it the same way.
    click(&mut rt, "settings-pre-tool-choose");
    pump_until(&mut rt, 5.0, "file picker", |rt| rt.file_dialog().is_some());
    rt.resolve_file_dialog(Some(script.clone())).unwrap();
    pump_until(&mut rt, 5.0, "chosen and saved", |rt| rt.state.project().is_some_and(|p| p.pre_tool.as_deref() == Some(path.as_str())));
    loom_app::bridge::shutdown(&mut rt.state);
    let _ = std::fs::remove_file(&script);
}

#[cfg(test)]
fn pick_select_option(rt: &mut Runtime<UiState>, key: &'static str, pred: impl Fn(&str) -> bool) -> Vec<String> {
    let content = format!("{key}-content");
    let needle = format!("/{content}/");
    reveal(rt, key);
    click(rt, key);
    pump_until(rt, 5.0, "listbox", |rt| rt.state.open_menu.as_deref() == Some(key) && has(rt, &content));
    let listbox = el(rt, &content);
    assert!(listbox.rect[2] > 0.0 && listbox.rect[3] > 0.0 && listbox.opacity > 0.5, "listbox suppressed: {listbox:?}");
    let options: Vec<_> = rt.elements().into_iter().filter(|e| e.path.contains(&needle) && e.role == "option").collect();
    let labels: Vec<String> = options.iter().filter_map(|e| e.label.clone()).collect();
    let target = options
        .iter()
        .find(|e| e.label.as_deref().is_some_and(&pred))
        .unwrap_or_else(|| panic!("matching option in {key}: {labels:?}"))
        .clone();
    assert!(target.rect[2] > 0.0 && target.rect[3] > 0.0 && target.opacity > 0.5, "option hidden: {target:?}");
    let (x, y) = (target.rect[0] + target.rect[2] * 0.5, target.rect[1] + target.rect[3] * 0.5);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    labels
}

#[test]
fn settings_select_dropdowns_open_anchor_and_choose_options() {
    use loom_app::state::Screen;
    let fake = Fake::new("p4-settings-select", json!([]));
    let mut rt = fake.boot();
    create_project(&mut rt, "Demo");
    click(&mut rt, "settings-open");
    rt.update(|s, _| s.settings_tab = loom_app::state::SettingsTab::Workflow);
    pump_until(&mut rt, 5.0, "settings", |rt| rt.state.screen == Screen::Settings && has(rt, "settings-coord-model"));

    pick_select_option(&mut rt, "settings-coord-model", |l| l.to_lowercase().contains("haiku"));
    pump_until(&mut rt, 5.0, "coord model updated", |rt| {
        rt.state.open_menu.is_none() && rt.state.project().is_some_and(|p| rt.state.effective(p).coordinator.model.contains("haiku"))
    });

    rt.update(|s, _| s.settings_tab = loom_app::state::SettingsTab::Workflow);
    pump_until(&mut rt, 3.0, "the workflow tab", |rt| has(rt, "settings-notifications"));
    pick_select_option(&mut rt, "settings-notifications", |l| l == "Every turn");
    pump_until(&mut rt, 5.0, "notifications updated", |rt| {
        rt.state.open_menu.is_none() && rt.state.project().is_some_and(|p| p.notifications == Some(loom_core::model::NotifyMode::EveryTurn))
    });

    let options = pick_select_option(&mut rt, "settings-max-parallel", |l| l == "6");
    let want: Vec<String> = (1..=loom_core::model::HARD_MAX_PARALLEL).map(|n| n.to_string()).collect();
    assert_eq!(options, want, "the picker offers 1 to the ceiling");
    pump_until(&mut rt, 5.0, "max parallel updated", |rt| rt.state.open_menu.is_none() && rt.state.project().is_some_and(|p| p.max_parallel_threads == Some(6) && rt.state.effective(p).parallel_cap() == 6));
    assert!(!rt.elements().iter().any(|e| e.label.as_deref().is_some_and(|l| l.contains("At most 2"))));

    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn the_coordinator_and_a_thread_never_look_alike() {
    // The coordinator in the centre: its composer says so, and its queue row is the selected one.
    let rt = scene("queue", loom_app::SIZE);
    assert_eq!(text_under(&rt, "composer-target"), "Coordinator");
    assert!(has(&rt, "needs-coordinator-here"), "the queue marks the coordinator as where you are");
    assert!(!has(&rt, "thread-composer-target"));
    assert!(!has(&rt, "thread-title") && !has(&rt, "thread-header"), "no path and no strip");
    // A thread open: the path names it, the strip is the thread's, the composer names the
    // thread, and the queue marks its row.
    let mut rt = scene("composer-midturn-thread", loom_app::SIZE);
    assert!(has(&rt, "thread-header-mist"));
    assert_eq!(text_under(&rt, "thread-title"), rt.state.thread("t-0002").unwrap().title);
    assert!(el(&rt, "thread-title").help.as_deref().is_some_and(|h| h.ends_with(" · t-0002")), "the path title's tooltip holds the id");
    assert_eq!(text_under(&rt, "thread-composer-target"), "Thread", "the pill says what it sends to; the path names which thread");
    assert!(!has(&rt, "composer-target"), "one composer at a time");
    assert!(!has(&rt, "needs-coordinator-here"));
    assert!(has(&rt, "thread-composer-scope"), "the open thread's composer carries the single focal dot scope");
    assert!(!inside(&rt, "needs-line:t-0002", "needs-scope:t-0002"), "Single Focal Strand: no duplicate moving dot scope on the open In progress row");
    assert!(!has(&rt, "needs-selected-mist"), "Single Focal Strand: resting/selected rail rows carry no static dotted strand bar");
    click(&mut rt, "needs-coordinator");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.open_thread.is_none(), "the queue's Coordinator row goes back");
}

/// The coordinator and a thread are one page (DESIGN.md, The One Page Rule): the same column,
/// the same composer and the same bubble edge, at the standard window and on a wide screen. A
/// flip changes words and signals, never the layout. Logs and tables may use the data lane on
/// a wide pane, on the column's centre line; at the standard window the lane is the column.
#[test]
fn the_coordinator_and_a_thread_share_one_page() {
    use loom_app::theme::{COLUMN, WIDE};
    let bubble_right = |rt: &Runtime<UiState>, prefix: &str| rt.elements().into_iter().filter(|e| !e.exiting && e.key.as_deref().is_some_and(|k| k.starts_with(prefix) && k.ends_with(":bubble"))).map(|e| e.rect[0] + e.rect[2]).next();
    let axis = |r: [f32; 4]| r[0] + r[2] / 2.0;
    for size in [(1280.0, 800.0), (2560.0, 1440.0)] {
        let coord = scene("queue", size);
        let thread = scene("queue-thread", size);
        let pane = el(&coord, "main-pane").rect;
        // The column: both composers share one rect, at most COLUMN wide, centred in the pane.
        let (cc, tc) = (el(&coord, "composer").rect, el(&thread, "thread-composer").rect);
        assert!(cc.iter().zip(tc.iter()).all(|(a, b)| (a - b).abs() < 0.5), "{size:?}: one composer: {cc:?} vs {tc:?}");
        assert!(cc[2] <= COLUMN + 0.5, "{size:?}: the column is at most {COLUMN} pt: {cc:?}");
        assert!((axis(cc) - axis(pane)).abs() < 1.0, "{size:?}: the column is centred in the pane: {cc:?} in {pane:?}");
        // The transcripts: one lane in both views, on the column's centre line.
        let (cl, tl) = (el(&coord, "conv-list").rect, el(&thread, "thread-list").rect);
        assert!((cl[0] - tl[0]).abs() < 0.5 && (cl[2] - tl[2]).abs() < 0.5, "{size:?}: one lane: conv-list {cl:?}, thread-list {tl:?}");
        assert!(cl[2] <= WIDE + 0.5 && (axis(cl) - axis(cc)).abs() < 0.5, "{size:?}: the lane is at most {WIDE} pt, on the column's axis: {cl:?} vs {cc:?}");
        let (cb, tb) = (bubble_right(&coord, "entry:").expect("a user bubble in the conversation"), bubble_right(&thread, "item:").expect("a user bubble in the thread"));
        assert!((cb - tb).abs() < 0.5 && (cb - cc[0] - cc[2]).abs() < 0.5, "{size:?}: bubbles end on the column's right edge: {cb} vs {tb}");
        // The project's name keeps its place in the toolbar; the thread adds its 40 pt strip.
        let (ct, tt) = (el(&coord, "title").rect, el(&thread, "title").rect);
        assert!((ct[0] - tt[0]).abs() < 0.5 && (ct[1] - tt[1]).abs() < 0.5, "{size:?}: the project's name does not move: {ct:?} vs {tt:?}");
        assert!((el(&thread, "thread-header").rect[3] - loom_app::theme::STRIP).abs() < 0.5, "{size:?}: the strip is {} pt", loom_app::theme::STRIP);
        let strip = el(&thread, "thread-strip").rect;
        assert!((strip[0] - cc[0]).abs() < 0.5 && (strip[2] - cc[2]).abs() < 0.5, "{size:?}: the strip's controls are in the column: {strip:?} vs {cc:?}");

        // A log card stays aligned to the 760 pt column even when a long line streams in, on both
        // standard and wide screens. Its run's row and the prose above it keep to the column.
        let mut rt = scene("thread-log-card", size);
        let col = el(&rt, "thread-composer").rect;
        let log = el(&rt, "log:4").rect;
        assert!((log[0] - col[0]).abs() < 0.5 && (log[2] - col[2]).abs() < 0.5, "{size:?}: a log of short lines keeps to the column: {log:?} vs {col:?}");
        rt.update(|s, _| {
            let t = s.view_mut().unwrap().transcripts.get_mut("t-0001").unwrap().last_mut().unwrap();
            t.body.text_mut().unwrap().push_str(&format!("18:23:16 info slow render · component=PricingTable · props={} · duration=5923ms\n", "x".repeat(120)));
        });
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        rt.settle_all();
        rt.frame(1.0 / 60.0);
        let col = el(&rt, "thread-composer").rect;
        let log = rt.elements().into_iter().find(|e| !e.exiting && e.key.as_deref().is_some_and(|k| k.strip_prefix("log:").is_some_and(|n| n.parse::<u32>().is_ok()))).expect("a log card").rect;
        assert!((log[0] - col[0]).abs() < 0.5 && (log[2] - col[2]).abs() < 0.5 && log[2] <= COLUMN + 0.5, "{size:?}: a log card with long lines stays aligned to the {COLUMN} pt column: {log:?} vs column {col:?}");
        let run = rt.elements().into_iter().find(|e| !e.exiting && e.key.as_deref().is_some_and(|k| k.strip_prefix("run:").is_some_and(|n| n.parse::<u32>().is_ok()))).expect("a run's row").rect;
        assert!((run[0] - col[0]).abs() < 0.5 && (run[2] - col[2]).abs() < 0.5, "{size:?}: the run's row keeps to the column: {run:?} vs {col:?}");
    }
}

#[cfg(test)]
/// Option A layout invariant: Thread and Review share the exact 3-pane SplitView workspace,
/// single-line toolbar breadcrumb (`project › thread › Review`), 40 pt header strip (preserved
/// across loading for zero CLS), uniform 16 pt insets capped at `theme::WIDE`, and live Cmd+J
/// bottom terminal.
fn assert_review_signing_and_errors() {
    let mut rt = scene("review-pr-signing", loom_app::SIZE);
    let slug = rt.state.current.clone().expect("current slug");
    assert_eq!(text_under(&rt, "review-merge").trim(), "Signing 2 commits\u{2026}");
    assert!(el(&rt, "review-merge").help.as_deref().unwrap_or("").contains("Touch ID"));
    assert!(!has(&rt, "review-pr-busy") && !has(&rt, "review-open-pr"));
    let (facts_r, pr_r) = (el(&rt, "review-facts").rect, el(&rt, "review-pr").rect);
    assert!(facts_r[0] + facts_r[2] <= pr_r[0] - 4.0);

    for (step, want) in [(loom_core::pr::PrProgress::Pushing, "Pushing\u{2026}"), (loom_core::pr::PrProgress::CheckingMergeable, "Checking PR\u{2026}"), (loom_core::pr::PrProgress::Merging, "Merging\u{2026}")] {
        rt.update(|s, _| { s.apply(loom_core::hub::UiEvent::PrProgress { slug: slug.clone(), tid: "t-0001".into(), progress: step.clone() }); });
        rt.frame(1.0 / 60.0);
        assert_eq!(text_under(&rt, "review-merge").trim(), want);
        assert!(!has(&rt, "review-open-pr"));
    }
    rt.update(|s, _| {
        s.apply(loom_core::hub::UiEvent::PrProgress { slug: slug.clone(), tid: "t-0001".into(), progress: loom_core::pr::PrProgress::Idle });
        if let Some(t) = s.view_mut().and_then(|v| v.threads.iter_mut().find(|t| t.id == "t-0001")) {
            t.state = loom_core::model::StateKind::ReadyForReview.into();
        }
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(text_under(&rt, "review-merge").trim(), "Merge PR #42");
    assert_eq!(text_under(&rt, "review-open-pr").trim(), "Push to PR");

    let mut rt = scene("review-pr-failed", loom_app::SIZE);
    assert!(text_under(&rt, "review-pr-failed").contains("Pull request not opened:") && text_under(&rt, "review-pr-retry").trim() == "Retry");
    rt.update(|s, _| {
        if let Some(t) = s.view_mut().and_then(|v| v.threads.iter_mut().find(|t| t.id == "t-0001")) {
            t.pr = Some(loom_core::pr::PullRequest { comments: Vec::new(), number: 193, url: "https://github.example.com/acme/storefront/pull/193".into(), state: loom_core::pr::PrState::Open, review: None, head: None, checked: 0, mergeable: None, base_ref: None, head_ref: None, failing_checks: Vec::new(), pending_checks: Vec::new(), passed_checks: 0, unresolved_threads: 0 });
        }
    });
    rt.frame(1.0 / 60.0);
    assert!(text_under(&rt, "review-pr-failed").contains("Push to PR #193 failed:") && text_under(&rt, "review-pr-retry").trim() == "Retry push");
}

#[test]
fn the_thread_and_review_share_one_workspace() {
    use loom_app::state::Screen;
    use loom_app::theme::{STRIP, WIDE};
    use loom_app::view::review::INSET;

    for size in [(1280.0, 800.0), (2560.0, 1440.0)] {
        let (coord, thread, review, loading) = (scene("conversation", size), scene("thread-open", size), scene("review", size), scene("review-loading", size));
        for pane_key in ["main-pane", "inspector-pane"] {
            let (tr, rr, lr) = (el(&thread, pane_key).rect, el(&review, pane_key).rect, el(&loading, pane_key).rect);
            assert!(tr.iter().zip(rr.iter()).all(|(a, b)| (a - b).abs() < 0.5));
            assert!(tr.iter().zip(lr.iter()).all(|(a, b)| (a - b).abs() < 0.5));
        }
        let ct = el(&coord, "title").rect;
        for rt in [&thread, &review, &loading] {
            let t = el(rt, "title").rect;
            assert!((ct[0] - t[0]).abs() < 0.5 && (ct[1] - t[1]).abs() < 0.5);
        }
        assert!(!has(&review, "page-header"));
        assert!(inside(&review, "toolbar-path", "thread-back") && inside(&review, "toolbar-path", "review-back") && inside(&review, "toolbar-path", "review-crumb"));

        let (th, rh, lh) = (el(&thread, "thread-header").rect, el(&review, "review-header").rect, el(&loading, "review-header").rect);
        assert!((th[3] - STRIP).abs() < 0.5 && (rh[3] - STRIP).abs() < 0.5 && (lh[3] - STRIP).abs() < 0.5);
        assert!(th.iter().zip(rh.iter()).all(|(a, b)| (a - b).abs() < 0.5) && rh.iter().zip(lh.iter()).all(|(a, b)| (a - b).abs() < 0.5));

        for (sc_name, card_key) in [("review-checks", "review-checks"), ("review-advisor-findings", "review-advisor-receipt"), ("review-pr-failed", "review-pr-failed"), ("review-silenced", "review-silenced")] {
            let rt = scene(sc_name, size);
            let (rev, card) = (el(&rt, "review").rect, el(&rt, card_key).rect);
            assert!(((card[0] - rev[0]) - INSET).abs() < 0.5 && card[2] <= WIDE + 0.5);
        }
    }

    for name in ["review", "review-pr-merge", "review-pr-signing", "review-checks", "review-pr-failed", "review-loading"] {
        let rt = scene(name, (900.0, 560.0));
        let bad = overflowing(&rt);
        assert!(bad.is_empty(), "{name} at 900x560 overflowed:\n{}", bad.join("\n"));
    }

    assert_review_signing_and_errors();

    let mut rt = scene("review-pr-merge", loom_app::SIZE);
    assert_eq!(text_under(&rt, "review-open-pr").trim(), "Push to PR");
    click(&mut rt, "review-menu");
    pump_until(&mut rt, 5.0, "overflow menu", |rt| has(rt, "review-add-safeguard") && has(rt, "review-pr-view"));
    click(&mut rt, "review-add-safeguard");
    pump_until(&mut rt, 5.0, "safeguards popover opened from menu", |rt| has(rt, "review-safeguards-popover") && has(rt, "review-check-input"));

    let mut rt = scene("review", loom_app::SIZE);
    assert_eq!(rt.state.screen, Screen::Review);
    assert_eq!(rt.state.open_thread.as_deref(), Some("t-0001"));
    assert!(!rt.state.terminal.open);
    rt.key(rune::KeyEvent { key: rune::Key::Command('j'), mods: rune::Mods { cmd: true, ..rune::Mods::default() } });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.terminal.open && has(&rt, loom_app::terminal::PANE_KEY));
    rt.frame(1.0 / 60.0);
    rt.key(rune::KeyEvent { key: rune::Key::Command('j'), mods: rune::Mods { cmd: true, ..rune::Mods::default() } });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.terminal.open);
    click(&mut rt, "review-back");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.screen, Screen::Main);
    assert_eq!(rt.state.open_thread.as_deref(), Some("t-0001"));
}

/// The strip's branch chip holds the whole branch (cut in the middle only when the strip is
/// crowded) and a press copies it; the ⋯ menu's Copy thread id copies the id.
#[test]
fn the_strip_copies_the_branch_and_the_menu_copies_the_id() {
    let mut rt = scene("queue-thread", loom_app::SIZE);
    let clip = rune::clipboard::memory();
    rt.use_clipboard(&clip);
    let copied = |c: &rune::clipboard::MemoryClipboard| c.text().map(|t| t.to_string());
    let branch = rt.state.thread("t-0001").unwrap().branch().expect("a code thread has a branch").to_owned();
    click(&mut rt, "thread-details");
    pump_until(&mut rt, 2.0, "details popover", |rt| has(rt, "thread-meta-place"));
    let chip = el(&rt, "thread-meta-place");
    assert_eq!(chip.text.as_deref(), Some(branch.as_str()), "the branch text is the whole branch");
    assert!(!chip.text_cut || chip.help.as_deref() == Some(branch.as_str()), "a cut branch keeps the whole name on hover: {chip:?}");
    click(&mut rt, "thread-branch");
    pump_until(&mut rt, 2.0, "the branch on the clipboard", |_| copied(&clip).as_deref() == Some(branch.as_str()));
    rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
    rt.frame(1.0 / 60.0);
    click(&mut rt, "thread-menu");
    pump_until(&mut rt, 2.0, "the menu", |rt| has(rt, "thread-menu-copy-id"));
    let menu_el = rt.elements().into_iter().find(|e| e.role == "menu" && !e.exiting).expect("open thread actions menu");
    assert!(menu_el.rect[2] <= 260.0, "clean 1-line ⋯ menu must stay compact (~232 pt), got {} pt", menu_el.rect[2]);
    for row_key in ["thread-menu-checkpoints", "thread-menu-fork", "thread-menu-fresh", "thread-menu-resolve", "thread-menu-editor", "thread-menu-reveal", "thread-menu-copy-id"] {
        let r = el(&rt, row_key);
        assert!(r.rect[3] <= 32.0, "{row_key} must be a single-line row (<= 32 pt), got {} pt", r.rect[3]);
        assert!(r.help.as_deref().is_some_and(|h| !h.is_empty()), "{row_key} must keep its explanation in a tooltip");
    }
    assert!(!has(&rt, "thread-menu-review"), "duplicate Review changes omitted when Review CTA is visible on strip");
    assert!(!has(&rt, "thread-menu-quiet") && !has(&rt, "thread-menu-autopilot") && !has(&rt, "thread-menu-ports"), "toggles and ports live in Details");
    assert_eq!(text_under(&rt, "thread-menu-reveal").trim(), "Reveal in Finder");
    assert!(text_under(&rt, "thread-menu-fork").contains("Fork worktree"));
    assert!(text_under(&rt, "thread-menu-copy-id").contains("Copy thread ID"));
    click(&mut rt, "thread-menu-copy-id");
    pump_until(&mut rt, 2.0, "the id on the clipboard", |_| copied(&clip).as_deref() == Some("t-0001"));
    assert!(rt.state.open_menu.is_none(), "choosing it closes the menu");
}

/// A queue card has no Open button: a press anywhere on it opens the thread, and its own
/// Review button still goes straight to Review without opening the thread.
#[test]
fn a_queue_card_opens_from_anywhere_and_review_still_goes_to_review() {
    use loom_app::state::Screen;
    let mut rt = scene("queue", loom_app::SIZE);
    let ready = rt.elements().into_iter().filter_map(|e| e.key).find(|k| k.strip_prefix("needs-ready:").is_some_and(|t| !t.contains(':'))).expect("a ready card");
    let tid = ready.strip_prefix("needs-ready:").unwrap().to_owned();
    assert!(!text_under(&rt, &ready).split_whitespace().any(|w| w == "Open"), "no Open button: {}", text_under(&rt, &ready));
    assert_eq!(el(&rt, &format!("needs-open:{tid}")).label.as_deref(), Some(format!("Open {}", rt.state.thread(&tid).unwrap().title).as_str()), "the head is the card's named keyboard target");
    click(&mut rt, &format!("needs-review:{tid}"));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.screen, Screen::Review, "Review goes to Review");
    assert_eq!(rt.state.open_thread.as_deref(), Some(tid.as_str()), "Review opens in the context of that thread");
    // Esc and Cmd+[ return one step back to that thread.
    esc(&mut rt);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.screen, Screen::Main, "Esc returns from Review to Main");
    assert_eq!(rt.state.open_thread.as_deref(), Some(tid.as_str()), "Esc returns to the reviewed thread");
    click(&mut rt, &format!("needs-review:{tid}"));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.screen, Screen::Review);
    rt.key(rune::KeyEvent { key: rune::Key::Command('['), mods: rune::Mods { cmd: true, ..rune::Mods::default() } });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.screen, Screen::Main, "Cmd+[ returns from Review to Main");
    assert_eq!(rt.state.open_thread.as_deref(), Some(tid.as_str()), "Cmd+[ returns to the reviewed thread");

    let mut rt = scene("queue", loom_app::SIZE);
    click(&mut rt, &ready);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.open_thread.as_deref(), Some(tid.as_str()), "a press on the card body opens the thread");
    assert_eq!(rt.state.screen, Screen::Main);
}

#[test]
fn stalled_thread_card_renders_cause_and_nudge_buttons_and_opens_thread() {
    let mut rt = scene("stall-card", loom_app::SIZE);
    // Open thread (t-0002): its inline amber banner owns the stall (no duplicate queue card or header Stop).
    assert!(!has(&rt, "needs-stall:t-0002"), "open stalled thread hides duplicate queue card");
    assert!(!has(&rt, "thread-stop"), "no second Stop button in the thread header");
    assert!(has(&rt, "thread-stall") && has(&rt, "thread-stall-nudge"), "open stalled thread shows amber banner and Stop turn");
    assert!(text_under(&rt, "thread-stall").contains("pi cannot reach the API (error 529)"), "{}", text_under(&rt, "thread-stall"));

    let over_text = text_under(&rt, "needs-stall:t-0007");
    assert!(over_text.contains("Wait ran over") && over_text.contains("8m") && over_text.contains("the eval run"), "{over_text}");
    assert!(!has(&rt, "needs-stall:t-0007:open"), "no Open thread button: the whole card opens the thread");
    click(&mut rt, "needs-stall:t-0007");
    pump_until(&mut rt, 5.0, "opened overdue thread", |rt| rt.state.open_thread.as_deref() == Some("t-0007"));
    // Now that t-0002 is no longer open, its queue card appears with its Stop turn button; t-0007's card hides.
    assert!(has(&rt, "needs-stall:t-0002") && has(&rt, "needs-stall:t-0002:nudge"), "unopened stalled thread shows queue card + Stop turn");
    assert!(!has(&rt, "needs-stall:t-0007"), "newly opened stalled thread hides duplicate queue card");
}

#[cfg(test)]
/// Loom Settings (app-wide) opens with no project from Cmd+, and the sidebar; Project Settings
/// is Cmd+;. Its defaults and keep-awake are written to config.json, a new project starts with
/// the defaults, and a global prompt saves with no project open.
fn assert_project_inherits_and_overrides_loom_defaults(rt: &mut Runtime<UiState>, fake: &Fake) {
    use loom_app::state::Screen;
    let cmd = |c| rune::KeyEvent { key: rune::Key::Command(c), mods: rune::Mods { cmd: true, ..rune::Mods::default() } };

    create_project(rt, "Demo");
    assert_eq!(rt.state.project().expect("project").threads, None);
    assert_eq!(rt.state.effective(rt.state.project().expect("project")).threads.effort, "high");
    rt.key(cmd(';'));
    pump_until(rt, 5.0, "Project Settings", |rt| rt.state.screen == Screen::Settings && has(rt, "settings-general"));

    rt.update(|s, _| s.settings_tab = loom_app::state::SettingsTab::Workflow);
    rt.frame(1.0 / 60.0);
    assert!(has(rt, "settings-inherited:go-ahead") && has(rt, "settings-default-link:go-ahead") && !has(rt, "settings-overrides"));
    reveal(rt, "settings-go-ahead");
    click(rt, "settings-go-ahead");
    pump_until(rt, 5.0, "the override", |rt| rt.state.project().is_some_and(|p| p.require_go_ahead == Some(true)) && has(rt, "settings-overridden:go-ahead"));
    assert_eq!(loom_core::store::Store::new(&fake.home).load_project(&rt.state.current.clone().expect("current slug")).expect("project loaded").require_go_ahead, Some(true));
    assert!(has(rt, "settings-overrides"));
    reveal(rt, "settings-reset:go-ahead");
    click(rt, "settings-reset:go-ahead");
    pump_until(rt, 5.0, "back on the default", |rt| rt.state.project().is_some_and(|p| p.require_go_ahead.is_none()) && has(rt, "settings-inherited:go-ahead"));

    rt.update(|s, _| s.send(loom_core::hub::Command::UpdateConfig(loom_core::hub::ConfigEdit::DefaultRequireGoAhead(true))));
    pump_until(rt, 5.0, "the default reaches the project", |rt| rt.state.project().is_some_and(|p| rt.state.effective(p).require_go_ahead));
    reveal(rt, "settings-default-link:go-ahead");
    click(rt, "settings-default-link:go-ahead");
    pump_until(rt, 5.0, "Loom Settings > Agents", |rt| rt.state.screen == Screen::LoomSettings && has(rt, "loom-settings-agents"));
    click(rt, "loom-settings-open-project");
    pump_until(rt, 5.0, "Project Settings again", |rt| rt.state.screen == Screen::Settings);
    rt.update(|s, _| s.settings_tab = loom_app::state::SettingsTab::General);
    rt.frame(1.0 / 60.0);
    assert_eq!(text_under(rt, "page-title"), "Project Settings");
    click(rt, "settings-open-loom");
    pump_until(rt, 5.0, "Loom Settings from the project", |rt| rt.state.screen == Screen::LoomSettings && has(rt, "loom-settings-open-project"));
    click(rt, "loom-settings-open-project");
    pump_until(rt, 5.0, "back to Project Settings", |rt| rt.state.screen == Screen::Settings);
    esc(rt);

    click(rt, "sidebar-loom-settings");
    pump_until(rt, 5.0, "Loom Settings from the sidebar", |rt| rt.state.screen == Screen::LoomSettings);
    click(rt, "loom-settings-back");
    pump_until(rt, 5.0, "the main screen", |rt| rt.state.screen == Screen::Main);
}

#[test]
fn loom_settings_opens_without_a_project_and_its_defaults_seed_new_projects() {
    use loom_app::state::{LoomTab, Screen};
    let cmd = |c| rune::KeyEvent { key: rune::Key::Command(c), mods: rune::Mods { cmd: true, ..rune::Mods::default() } };
    let items = loom_app::menu_items();
    for id in [
        "loom-settings", "project-new", "project-quick-jump", "project-constellation", "project-plan", "project-files", "project-settings",
        "view-sidebar", "view-queue", "view-terminal", "view-terminal-split-right", "view-terminal-split-down",
        "thread-review-changes", "thread-checkpoints", "help-whats-new", "help-tour",
    ] {
        assert!(items.iter().any(|i| i.item_id() == id), "missing macOS menu bar item {id}");
    }
    let fake = Fake::new("p4-loom-settings", json!([]));
    let mut rt = fake.boot();
    pump_until(&mut rt, 5.0, "the app settings", |rt| rt.state.app_settings.is_some());

    rt.key(cmd(','));
    pump_until(&mut rt, 5.0, "Loom Settings", |rt| rt.state.screen == Screen::LoomSettings && has(rt, "loom-settings-general"));
    assert_eq!(text_under(&rt, "page-title"), "Loom Settings");
    assert!(!has(&rt, "loom-settings-open-project"));
    rt.key(cmd(';'));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.screen, Screen::LoomSettings);

    rt.update(|s, _| s.set_loom_tab(LoomTab::Advanced));
    rt.frame(1.0 / 60.0);
    assert!(rt.state.app_settings.as_ref().is_some_and(|a| !a.cfg.keep_awake));
    click(&mut rt, "loom-settings-keep-awake");
    pump_until(&mut rt, 5.0, "keep-awake on", |rt| rt.state.app_settings.as_ref().is_some_and(|a| a.cfg.keep_awake));
    assert!(loom_core::store::Store::new(&fake.home).load_config().keep_awake);
    click(&mut rt, "loom-settings-keep-awake");
    pump_until(&mut rt, 5.0, "keep-awake off", |rt| rt.state.app_settings.as_ref().is_some_and(|a| !a.cfg.keep_awake));
    assert!(!loom_core::store::Store::new(&fake.home).load_config().keep_awake);

    rt.update(|s, _| s.set_loom_tab(LoomTab::Agents));
    rt.frame(1.0 / 60.0);
    pick_select_option(&mut rt, "loom-settings-thread-effort", |l| l == "High");
    pump_until(&mut rt, 5.0, "the new default", |rt| rt.state.app_settings.as_ref().is_some_and(|a| a.cfg.default_threads.effort == "high"));
    assert_eq!(loom_core::store::Store::new(&fake.home).load_config().default_threads.effort, "high");

    rt.update(|s, _| s.set_loom_tab(LoomTab::General));
    rt.frame(1.0 / 60.0);
    pick_select_option(&mut rt, "loom-settings-build-cleanup", |l| l == "Never");
    pump_until(&mut rt, 5.0, "clean-up never", |rt| rt.state.app_settings.as_ref().is_some_and(|a| a.cfg.build_cleanup == loom_core::model::BuildCleanup::Never));
    reveal(&mut rt, "loom-settings-reuse-builds");
    click(&mut rt, "loom-settings-reuse-builds");
    pump_until(&mut rt, 5.0, "reuse off", |rt| rt.state.app_settings.as_ref().is_some_and(|a| !a.cfg.reuse_builds));
    let saved = loom_core::store::Store::new(&fake.home).load_config();
    assert_eq!((saved.build_cleanup, saved.reuse_builds), (loom_core::model::BuildCleanup::Never, false));
    esc(&mut rt);
    pump_until(&mut rt, 5.0, "back", |rt| rt.state.screen == Screen::Main);

    assert_project_inherits_and_overrides_loom_defaults(&mut rt, &fake);
    loom_app::bridge::shutdown(&mut rt.state);
}

#[cfg(test)]
/// Press the option labelled `label` inside the control keyed `group` (a segmented control).
fn pick_segment(rt: &mut Runtime<UiState>, group: &str, label: &str) {
    let opt = rt.elements().into_iter().find(|e| e.path.contains(&format!("/{group}/")) && e.label.as_deref() == Some(label)).unwrap_or_else(|| panic!("no {label} in {group}"));
    let (x, y) = (opt.rect[0] + opt.rect[2] * 0.5, opt.rect[1] + opt.rect[3] * 0.5);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

#[cfg(test)]
/// Settings IA phase 4: Appearance switches the theme live and is saved; the instructions and
/// variables for every project save from Loom Settings > Workflow and show on Project Settings
/// (General's note, Environment's inherited keys, marked when the project's own key wins); a
/// project's worktree folder overrides and resets; Usage reads every project.
fn assert_project_env_worktree_and_usage(rt: &mut Runtime<UiState>, fake: &Fake) {
    use loom_app::state::{LoomTab, Screen, SettingsTab};
    let cmd = |c| rune::KeyEvent { key: rune::Key::Command(c), mods: rune::Mods { cmd: true, ..rune::Mods::default() } };

    create_project(rt, "Demo");
    rt.key(cmd(';'));
    pump_until(rt, 5.0, "Project Settings", |rt| rt.state.screen == Screen::Settings && has(rt, "settings-general"));
    reveal(rt, "settings-app-instructions");
    assert!(text_under(rt, "settings-app-instructions").contains("Global instructions also apply"));
    rt.update(|s, _| s.settings_tab = SettingsTab::Environment);
    rt.frame(1.0 / 60.0);
    assert!(has(rt, "settings-env-inherited:LANG") && has(rt, "settings-env-inherited:TZ") && !has(rt, "settings-env-overridden:TZ"));
    let slug = rt.state.current.clone().expect("current slug");
    let tz = [("TZ".to_owned(), "UTC".to_owned())].into_iter().collect();
    rt.update(|s, _| s.send(loom_core::hub::Command::UpdateProject { slug: slug.clone(), edit: loom_core::hub::ProjectEdit::Env(tz) }));
    pump_until(rt, 5.0, "the project's TZ wins", |rt| has(rt, "settings-env-overridden:TZ") && !has(rt, "settings-env-overridden:LANG"));

    let loom_root = rt.state.app_settings.as_ref().expect("app settings").worktree_root.display().to_string();
    assert!(has(rt, "settings-inherited:worktree-root"));
    assert!(text_under(rt, "settings-worktree-root-path").contains(loom_root.rsplit('/').next().expect("root dir name")));
    let own = fake.root.join("own-worktrees").to_string_lossy().into_owned();
    let own2 = own.clone();
    rt.update(move |s, _| s.send(loom_core::hub::Command::UpdateProject { slug: s.current.clone().expect("current slug"), edit: loom_core::hub::ProjectEdit::WorktreeRoot(Some(own2.clone())) }));
    pump_until(rt, 5.0, "the override", |rt| has(rt, "settings-overridden:worktree-root"));
    assert_eq!(loom_core::store::Store::new(&fake.home).load_project(&slug).expect("project loaded").worktree_root.as_deref(), Some(own.as_str()));
    reveal(rt, "settings-reset:worktree-root");
    click(rt, "settings-reset:worktree-root");
    pump_until(rt, 5.0, "back on the Loom folder", |rt| has(rt, "settings-inherited:worktree-root") && rt.state.project().is_some_and(|p| p.worktree_root.is_none()));

    rt.update(|s, _| s.settings_tab = SettingsTab::General);
    rt.frame(1.0 / 60.0);
    reveal(rt, "settings-app-instructions-open");
    click(rt, "settings-app-instructions-open");
    pump_until(rt, 5.0, "Loom Settings > General", |rt| rt.state.screen == Screen::LoomSettings && rt.state.loom_tab == LoomTab::General);

    pick_segment(rt, "loom-settings-tabs", "Advanced");
    pump_until(rt, 5.0, "the usage summary", |rt| rt.state.usage_all.is_some() && has(rt, "loom-settings-usage-row:total"));
}

#[test]
fn loom_settings_phase4_layers_appearance_worktree_root_and_usage() {
    use loom_app::state::Screen;
    use loom_core::model::Appearance;
    let cmd = |c| rune::KeyEvent { key: rune::Key::Command(c), mods: rune::Mods { cmd: true, ..rune::Mods::default() } };
    let fake = Fake::new("p4-ia-layers", json!([]));
    let mut rt = fake.boot();
    pump_until(&mut rt, 5.0, "the app settings", |rt| rt.state.app_settings.is_some());
    let config = || loom_core::store::Store::new(&fake.home).load_config();

    rt.key(cmd(','));
    pump_until(&mut rt, 5.0, "Loom Settings", |rt| rt.state.screen == Screen::LoomSettings && has(rt, "loom-settings-appearance-picker"));
    assert!(!rt.state.dark(false));
    pick_segment(&mut rt, "loom-settings-appearance-picker", "Dark");
    assert!(rt.state.dark(false));
    pump_until(&mut rt, 5.0, "dark saved", |_| config().appearance == Appearance::Dark);
    pick_segment(&mut rt, "loom-settings-appearance-picker", "System");
    pump_until(&mut rt, 5.0, "system saved", |rt| config().appearance == Appearance::System && !rt.state.dark(false) && rt.state.dark(true));
    assert_eq!(rt.state.density(), loom_core::model::Density::Comfortable);
    pick_segment(&mut rt, "loom-settings-density-picker", "Compact");
    assert_eq!(rt.state.density(), loom_core::model::Density::Compact);
    pump_until(&mut rt, 5.0, "compact saved", |_| config().density == loom_core::model::Density::Compact);
    pick_segment(&mut rt, "loom-settings-density-picker", "Comfortable");
    pump_until(&mut rt, 5.0, "comfortable saved", |rt| config().density == loom_core::model::Density::Comfortable && rt.state.density() == loom_core::model::Density::Comfortable);

    reveal(&mut rt, "loom-settings-instructions-input");
    click(&mut rt, "loom-settings-instructions-input");
    type_text(&mut rt, "Write in plain English.");
    rt.update(|_, tx| tx.blur());
    pump_until(&mut rt, 5.0, "instructions saved on blur", |_| config().instructions == "Write in plain English.");

    pick_segment(&mut rt, "loom-settings-tabs", "Agents");
    pump_until(&mut rt, 5.0, "Agents", |rt| has(rt, "loom-settings-agents"));
    assert_eq!(text_under(&rt, "loom-settings-running"), "App-wide ceiling: 8 · None running now");

    pick_segment(&mut rt, "loom-settings-tabs", "Advanced");
    pump_until(&mut rt, 5.0, "Advanced", |rt| has(rt, "loom-settings-advanced"));
    reveal(&mut rt, "loom-settings-env");
    click(&mut rt, "loom-settings-env");
    type_text(&mut rt, "TZ=America/Los_Angeles");
    pump_until(&mut rt, 2.0, "typed", |rt| rt.state.app_env_edit.text == "TZ=America/Los_Angeles");
    esc(&mut rt);
    assert_eq!(rt.state.app_env_edit.text, "");
    assert_eq!(rt.state.screen, Screen::LoomSettings);
    click(&mut rt, "loom-settings-env");
    type_text(&mut rt, "LANG=en_US.UTF-8");
    enter(&mut rt);
    pump_until(&mut rt, 5.0, "a variable saved on Enter", |_| config().env.len() == 1);
    rt.update(|s, _| s.app_env_edit = rune::TextEdit::new("LANG=en_US.UTF-8\nTZ=America/Los_Angeles"));
    click(&mut rt, "loom-settings-back");
    pump_until(&mut rt, 5.0, "variables saved on leaving", |_| config().env.len() == 2);
    assert_eq!(config().env["TZ"], "America/Los_Angeles");

    assert_project_env_worktree_and_usage(&mut rt, &fake);
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn running_words_count_threads_and_projects() {
    assert_eq!(loom_app::view::loom_settings::running_words(0, 0), "App-wide ceiling: 8 · None running now");
    assert_eq!(loom_app::view::loom_settings::running_words(1, 1), "App-wide ceiling: 8 · 1 running now across 1 project");
    assert_eq!(loom_app::view::loom_settings::running_words(3, 2), "App-wide ceiling: 8 · 3 running now across 2 projects");
}

/// The layer scenes render the running count from every project, the inherited variables and
/// the project's worktree folder.
#[test]
fn phase4_layer_scenes_show_running_count_inherited_env_and_worktree_override() {
    let rt = scene("loom-settings-workflow-layers", (1280.0, 800.0));
    assert_eq!(text_under(&rt, "loom-settings-running"), "App-wide ceiling: 8 · 3 running now across 2 projects");
    let rt = scene("settings-environment-layers", (1280.0, 800.0));
    assert!(has(&rt, "settings-env-overridden:TZ") && has(&rt, "settings-env-inherited:LANG") && !has(&rt, "settings-env-overridden:LANG"));
    assert!(has(&rt, "settings-overridden:worktree-root") && has(&rt, "settings-reset:worktree-root"));
    let rt = scene("loom-settings-appearance-light", (1280.0, 800.0));
    assert!(!rt.state.dark(true), "Light is drawn light under a dark system");
}

/// What a turn told other threads is one "told <title>" fact on its outcome line; the words
/// it sent are in the line's tooltip, never on a line of their own.
#[test]
fn an_outcome_line_says_who_it_told_and_keeps_the_words_in_its_tooltip() {
    let rt = scene("outcome-lines", loom_app::SIZE);
    assert!(keys(&rt, "outcome:").iter().all(|k| !k.contains(":told")), "no told lines");
    let facts = text_under(&rt, "outcome:11:facts");
    assert_eq!(facts, "resumes 3:40 PM · told Add Apple Pay button to cart and Migrate cart to new price API");
    let help = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("outcome:11")).and_then(|e| e.help).unwrap_or_default();
    assert!(help.contains("Told Migrate cart to new price API: \u{201c}No change for you.\u{201d}"), "{help}");
}

/// 4+ adjacent settled (Done/Merged) outcome lines fold into one compact 'N threads' disclosure
/// whose floating popover opens with zero CLS while Failed, Waiting on you, Ready for review,
/// and runs of 3 or fewer Done outcomes stay visible.
#[test]
fn four_plus_adjacent_settled_outcomes_fold_with_zero_cls_popover() {
    let mut rt = scene("outcome-lines-folded", loom_app::SIZE);
    assert!(has(&rt, "outcomes-fold:10"), "5 adjacent Done outcomes fold into one trigger");
    assert_eq!(text_under(&rt, "outcomes-fold:10:count"), "5 threads");
    assert!(!has(&rt, "outcome:10") && !has(&rt, "outcome:14"), "folded Done lines do not render inline");
    for k in ["outcome:15", "outcome:16", "outcome:17", "outcome:18", "outcome:19", "outcome:20"] {
        assert!(has(&rt, k), "urgent outcomes and 3-Done run stay visible: {k}");
    }
    let before_y = el(&rt, "report-head:21").rect[1];
    click(&mut rt, "outcomes-fold:10");
    pump_until(&mut rt, 5.0, "floating popover opens", |rt| has(rt, "outcomes-fold-popover:10"));
    for n in 10..=14 {
        assert!(has(&rt, &format!("outcome-popover:{n}")), "popover lists folded outcome {n}");
    }
    let after_y = el(&rt, "report-head:21").rect[1];
    assert!((after_y - before_y).abs() < 0.01, "zero CLS on expand: before={before_y}, after={after_y}");
    // Escape right after opening closes the popover and returns focus to the trigger.
    rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
    pump_until(&mut rt, 5.0, "Escape closes popover", |rt| rt.state.open_menu.is_none() && !has(rt, "outcomes-fold-popover:10"));
    assert_eq!(common::a11y::focused(&rt).as_deref(), Some("outcomes-fold:10"), "Escape returns focus to fold trigger");
    // Opening by keyboard (Enter on focused trigger) and pressing Escape also restores focus.
    rt.key(rune::KeyEvent { key: rune::Key::Enter, mods: rune::Mods::default() });
    pump_until(&mut rt, 5.0, "Enter opens popover", |rt| has(rt, "outcomes-fold-popover:10"));
    rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
    pump_until(&mut rt, 5.0, "Escape closes keyboard-opened popover", |rt| rt.state.open_menu.is_none() && !has(rt, "outcomes-fold-popover:10"));
    assert_eq!(common::a11y::focused(&rt).as_deref(), Some("outcomes-fold:10"), "Escape restores focus after keyboard open");
    // Re-open and click a settled row to open the thread.
    click(&mut rt, "outcomes-fold:10");
    pump_until(&mut rt, 5.0, "floating popover reopens", |rt| has(rt, "outcomes-fold-popover:10"));
    click(&mut rt, "outcome-popover:10");
    pump_until(&mut rt, 5.0, "popover row opens thread", |rt| rt.state.open_thread.as_deref() == Some("t-0010") && rt.state.open_menu.is_none());
}

/// A suggestions card that newer ones replaced folds to one line; a press opens it, and its
/// note folds it again.
#[test]
fn a_replaced_suggestions_card_folds_to_one_line() {
    let mut rt = scene("sidebar-signals", loom_app::SIZE);
    assert_eq!(text_under(&rt, "suggest:8:replaced"), "Replaced by newer suggestions · 1 thread");
    assert!(!screen_text(&rt).contains("Fix the README strip text"), "folded: its rows are hidden");
    click(&mut rt, "suggest:8:replaced");
    pump_until(&mut rt, 5.0, "the card opens", |rt| screen_text(rt).contains("Fix the README strip text"));
    click(&mut rt, "suggest:8:replaced");
    pump_until(&mut rt, 5.0, "the card folds", |rt| !screen_text(rt).contains("Fix the README strip text"));
}

/// The live working dot (`Thinking…`) sits on the exact same vertical rail axis as the preceding
/// activity rail dots, and phase labels sit tightly anchored over their tool run with a rail tick.
#[test]
fn live_working_dot_aligns_with_activity_rail_and_phase_labels_anchor_tightly() {
    use loom_app::view::activity_rail::LABEL_H;
    let cx = |r: [f32; 4]| r[0] + r[2] / 2.0;
    for size in [(1280.0, 800.0), (2560.0, 1440.0)] {
        let rt = scene("thread-activity-rail", size);
        let live_dot = el(&rt, "thread-working-dot").rect;
        let rail_dots: Vec<_> = rt.elements().into_iter().filter(|e| !e.exiting && e.key.as_deref().is_some_and(|k| k.starts_with("rail:") && k.ends_with(":dot"))).collect();
        assert!(!rail_dots.is_empty(), "{size:?}: expected activity rail dots");
        for d in &rail_dots {
            assert!(
                (cx(live_dot) - cx(d.rect)).abs() < 0.5,
                "{size:?}: live dot centre {:.2} must match {} centre {:.2} (live={live_dot:?}, rail={:?})",
                cx(live_dot),
                d.key.as_deref().unwrap_or(""),
                cx(d.rect),
                d.rect
            );
        }
        // Phase labels are tightly sized (LABEL_H = 18 pt), sit directly over their tool run with
        // no floating gap, and carry a rail tick when a segment enters from above.
        let phases: Vec<_> = rt.elements().into_iter().filter(|e| !e.exiting && e.key.as_deref().is_some_and(|k| k.starts_with("rail:") && k.ends_with(":phase"))).collect();
        assert!(!phases.is_empty(), "{size:?}: expected phase labels");
        for p in &phases {
            assert!((p.rect[3] - LABEL_H).abs() < 0.5, "{size:?}: phase height {:?} != {LABEL_H}", p.rect);
            let id = p.key.as_deref().unwrap().strip_prefix("rail:").unwrap().strip_suffix(":phase").unwrap();
            let run = el(&rt, &format!("run:{id}")).rect;
            let gap = run[1] - (p.rect[1] + p.rect[3]);
            assert!(gap.abs() < 0.5, "{size:?}: phase rail:{id}:phase should sit flush over run:{id} (gap={gap:.2})");
            assert!(has(&rt, &format!("rail:{id}:tick")), "{size:?}: phase rail:{id}:phase should have a rail tick");
        }
    }
    let rt = scene("thread-activity-rail", (900.0, 560.0));
    let bad = overflowing(&rt);
    assert!(bad.is_empty(), "thread-activity-rail at 900x560 overflows:\n{}", bad.join("\n"));
}

/// Non-fast-forward / stale-lease push failure on Review shows the real git rejection (never
/// `To https://...`), lets the user retry inline via `Retry push`, clears the failure banner once
/// the lease push succeeds, and surfaces GitHub `CONFLICTING` PRs with `Ask thread to rebase` and
/// `Sync base branch` in the Review menu.
#[test]
fn non_fast_forward_push_recovery_surfaces_real_git_error_and_recovers_on_retry() {
    use loom_core::hub::UiEvent;
    use loom_core::pr::{Mergeable, PrProgress};

    let mut rt = scene("review-pr-merge", loom_app::SIZE);
    let slug = rt.state.current.clone().unwrap();
    assert_eq!(text_under(&rt, "review-open-pr").trim(), "Push to PR");
    assert!(!has(&rt, "review-pr-failed"));

    // Simulate a real stale-lease rejection from git push stderr.
    let raw_stderr = "To https://github.com/derektraini/loom.git\n ! [rejected]        loom/checkout-redesign/t-0001 -> loom/checkout-redesign/t-0001 (stale info)\nerror: failed to push some refs to 'https://github.com/derektraini/loom.git'\n";
    let detail = loom_core::pr::push_error_line(raw_stderr);
    let err = format!("git push to origin failed: {detail}");
    rt.update(|s, _| {
        s.apply(UiEvent::PrProgress { slug: slug.clone(), tid: "t-0001".into(), progress: PrProgress::Failed(err.clone()) });
    });
    rt.frame(1.0 / 60.0);

    assert!(has(&rt, "review-pr-failed"), "failure banner shows on push rejection");
    let banner = text_under(&rt, "review-pr-failed");
    assert!(banner.contains("Push to PR #42 failed:") && banner.contains("(stale info)"), "{banner}");
    assert!(!banner.contains("To https://"), "must not hide real git error behind 'To https://...': {banner}");
    assert_eq!(text_under(&rt, "review-pr-retry").trim(), "Retry push");

    // Pressing Retry push transitions cleanly to Pushing and clears the failure banner.
    click(&mut rt, "review-pr-retry");
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.pr_progress("t-0001"), Some(&PrProgress::Pushing));
    assert_eq!(text_under(&rt, "review-open-pr").trim(), "Pushing…");
    assert!(has(&rt, "review-pr-busy"));
    assert!(!has(&rt, "review-pr-failed"), "stale failure banner clears during retry");

    // Once the pinned lease push finishes, Review settles with no error banner.
    rt.update(|s, _| {
        s.apply(UiEvent::PrProgress {
            slug: slug.clone(),
            tid: "t-0001".into(),
            progress: PrProgress::Done { number: 42, url: "https://github.com/you/storefront/pull/42".into(), opened: false },
        });
    });
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "review-pr-failed"));
    assert!(!has(&rt, "review-pr-busy"));
    assert_eq!(text_under(&rt, "review-open-pr").trim(), "Push to PR");

    // GitHub CONFLICTING PR shows the conflict banner targeting origin/<base> and switches the
    // overflow menu item to "Ask thread to rebase", alongside "Sync base branch".
    rt.update(|s, _| {
        if let Some(t) = s.view_mut().and_then(|v| v.threads.iter_mut().find(|t| t.id == "t-0001"))
            && let Some(pr) = &mut t.pr
        {
            pr.mergeable = Some(Mergeable::Conflicting);
        }
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "review-conflict"), "GitHub CONFLICTING PR shows conflict banner");
    assert!(text_under(&rt, "review-conflict").contains("Pull request #42 conflicts with main") && text_under(&rt, "review-conflict").contains("origin/main"));

    click(&mut rt, "review-menu");
    pump_until(&mut rt, 5.0, "review overflow menu", |rt| has(rt, "review-fix") && has(rt, "review-sync-base"));
    assert!(text_under(&rt, "review-fix").contains("Ask thread to rebase"));
    assert!(text_under(&rt, "review-sync-base").contains("Sync base branch"));
    click(&mut rt, "review-sync-base");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.open_menu.is_none());

    // Command palette also exposes Sync base branch.
    rt.key(rune::KeyEvent { key: rune::Key::Command('k'), mods: rune::Mods { cmd: true, ..rune::Mods::default() } });
    pump_until(&mut rt, 5.0, "command palette", |rt| has(rt, "palette-input"));
    type_text(&mut rt, "sync base");
    pump_until(&mut rt, 5.0, "sync base palette item", |rt| text_under(rt, "palette-list").contains("Sync base branch"));
}

/// Crowded thread toolbar breadcrumb keeps short project names untruncated (truncating long thread
/// titles first with a readable floor), and both the 40 pt thread strip and 40 pt Review strip keep
/// leading and trailing pills cleanly separated with zero overlap and zero silent lead clipping
/// across narrow, standard, and wide window widths.
fn assert_strip_non_overlapping(rt: &Runtime<UiState>, size: (f32, f32), lead_key: &str, lead_keys: &[&str], trail_keys: &[&str]) {
    let lead = el(rt, lead_key).rect;
    let mut rects: Vec<(&str, [f32; 4])> = Vec::new();
    for &k in lead_keys {
        if has(rt, k) {
            let r = el(rt, k).rect;
            assert!(r[2] > 0.0, "{size:?}: {k} must not collapse to zero width: {r:?}");
            assert!(r[0] + r[2] <= lead[0] + lead[2] + 0.5, "{size:?}: {k} ({r:?}) clipped by {lead_key} ({lead:?})");
            rects.push((k, r));
        }
    }
    for &k in trail_keys {
        let r = el(rt, k).rect;
        assert!(r[2] > 0.0, "{size:?}: {k} must not collapse to zero width: {r:?}");
        rects.push((k, r));
    }
    for pair in rects.windows(2) {
        let ((ka, a), (kb, b)) = (pair[0], pair[1]);
        assert!(a[0] + a[2] <= b[0] + 0.5, "{size:?}: {ka} ({a:?}) overlaps {kb} ({b:?})");
    }
}

#[test]
fn crowded_thread_toolbar_and_strips_never_collide() {
    let sizes = [(900.0, 560.0), (1024.0, 700.0), (1160.0, 800.0), (1280.0, 800.0), (1600.0, 900.0)];
    for size in sizes {
        let mut rt = scene("thread-header-crowded", size);
        let title = el(&rt, "title");
        assert!(!title.text_cut && title.rect[2] >= 36.0);
        assert!(el(&rt, "thread-title").rect[2] >= 60.0);
        assert!((el(&rt, "thread-header").rect[3] - 40.0).abs() < 0.5, "{size:?}: fixed 40 pt strip height");
        // S1: 12-item worst-case strip keeps max 4 inline slots with zero overlap/clip and zero Details/Review truncation.
        // While Working with active Steps, unsettled Safeguards yield Slot #2 to the next urgent (Auto-pilot) and stay counted in Details (+3).
        for k in ["thread-state", "thread-autopilot", "thread-details", "thread-review", "thread-menu"] {
            assert!(has(&rt, k), "{size:?}: expected {k} to be mounted");
        }
        assert!(!has(&rt, "thread-ports") && !has(&rt, "thread-branch") && !has(&rt, "thread-quiet") && !has(&rt, "thread-back-research"), "{size:?}: secondary metadata must not clutter the 40 pt strip");
        let strip_r = el(&rt, "thread-strip").rect;
        for k in ["thread-details", "thread-review", "thread-menu"] {
            let e = el(&rt, k);
            assert!(e.rect[0] + e.rect[2] <= strip_r[0] + strip_r[2] + 0.5, "{size:?}: {k} spilled past strip right edge");
            assert!(!e.text_cut, "{size:?}: {k} must not truncate");
        }
        assert_strip_non_overlapping(&rt, size, "thread-strip-lead", &["thread-state", "thread-autopilot"], &["thread-details", "thread-review", "thread-menu"]);

        // S2: Urgent-state non-suppression: Slot #2 shows next urgent (Auto-pilot) while Working with active Steps, Details shows dot + "+3" (PR, Stack, unsettled Safeguards).
        assert!(has(&rt, "thread-details-dot"));
        assert_eq!(text_under(&rt, "thread-details-badge").trim(), "+3");
        let details_el = el(&rt, "thread-details");
        let a11y = details_el.label.as_deref().unwrap_or("");
        assert!(a11y.contains("PR #388") && a11y.contains("unsettled") && a11y.contains("3 more need attention"), "{size:?}: Details a11y summary missing urgent items: {a11y:?}");

        // S3: Ctrl+Cmd+I opens thread-details-popover clamped inside main-pane; Esc closes and returns focus to thread-details.
        rt.key(rune::KeyEvent { key: rune::Key::Command('i'), mods: rune::Mods { cmd: true, ctrl: true, ..rune::Mods::default() } });
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "thread-details-popover"), "{size:?}: Ctrl+Cmd+I must open thread-details-popover");
        let pop = el(&rt, "thread-details-popover").rect;
        let pane = el(&rt, "main-pane").rect;
        assert!(pop[0] >= pane[0] - 0.5 && pop[0] + pop[2] <= pane[0] + pane[2] + 0.5 && pop[1] >= pane[1] - 0.5 && pop[1] + pop[3] <= pane[1] + pane[3] + 0.5,
            "{size:?}: thread-details-popover {pop:?} spilled outside main-pane {pane:?}");
        assert!(has(&rt, "thread-branch") && has(&rt, "thread-back-research") && has(&rt, "thread-details-pr") && has(&rt, "thread-details-ports") && has(&rt, "thread-details-quiet"));
        rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "thread-details-popover"), "{size:?}: Esc must close thread-details-popover");
        assert!(el(&rt, "thread-details").focused, "{size:?}: Esc must return focus to thread-details");
    }
}

#[test]
fn thread_strip_escalator_priority_handoff_and_review_strip() {
    // Verify Escalator priority handoff while Working with active Steps: Safeguards is removed from
    // Slot #2 candidates (counted in Details), so Auto-pilot (+3) -> PR (+2) -> Stack (+1) -> active Steps (+1);
    // once the turn finishes, Safeguards escalates into Slot #2 -> Empty.
    let mut rt = scene("thread-header-crowded", (1280.0, 800.0));
    assert!(has(&rt, "thread-autopilot") && text_under(&rt, "thread-details-badge").trim() == "+3");
    rt.update(|s, _| {
        let t = s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0001").unwrap();
        t.autopilot_state.stage = loom_core::autopilot::AutopilotStage::Idle;
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "thread-pr") && text_under(&rt, "thread-details-badge").trim() == "+2");
    rt.update(|s, _| {
        let t = s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0001").unwrap();
        t.pr = None;
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "thread-stack") && text_under(&rt, "thread-details-badge").trim() == "+1");
    rt.update(|s, _| {
        let t = s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0001").unwrap();
        t.after.clear();
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "thread-steps") && !has(&rt, "thread-safeguards") && has(&rt, "thread-details-dot") && text_under(&rt, "thread-details-badge").trim() == "+1",
        "active Working Steps wins Slot #2 over solo unsettled safeguards while Details still counts +1");
    rt.update(|s, _| {
        let t = s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0001").unwrap();
        t.state = loom_core::model::ThreadState::ReadyForReview { why: String::new() };
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "thread-safeguards") && !has(&rt, "thread-steps") && !has(&rt, "thread-details-dot"), "unsettled safeguards escalate once the turn finishes");
    rt.update(|s, _| { s.view_mut().unwrap().checks.remove("t-0001"); });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "thread-steps") && !has(&rt, "thread-safeguards") && !has(&rt, "thread-details-dot"), "calm idle thread leaves Slot #2 empty");

    let sizes = [(900.0, 560.0), (1024.0, 700.0), (1160.0, 800.0), (1280.0, 800.0), (1600.0, 900.0)];
    for size in sizes {
        let rt = scene("review-pr-merge", size);
        assert!(el(&rt, "title").rect[2] <= 140.5);
        assert!(el(&rt, "review-back").rect[2] >= 60.0);
        let rc = el(&rt, "review-crumb");
        assert!(!rc.text_cut && rc.rect[2] > 40.0);
        for k in ["review-state", "review-safeguards", "review-pr", "review-open-pr", "review-merge", "review-menu"] {
            assert!(has(&rt, k), "{size:?}: expected {k} to be mounted on Review strip");
        }
        assert_strip_non_overlapping(&rt, size, "review-strip-lead", &["review-state", "review-branch", "review-safeguards", "review-facts"], &["review-pr", "review-open-pr", "review-merge", "review-menu"]);
    }

    let mut rt = scene("review-pr-merge", (1160.0, 800.0));
    rt.update(|s, _| {
        s.projects[0].name = "loom".into();
        if let Some(t) = s.view_mut().and_then(|v| v.threads.iter_mut().find(|t| t.id == "t-0001")) {
            t.title = "Deduplicate repeated Coordinator copy around composer".into();
        }
    });
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    let title = el(&rt, "title");
    assert!(!title.text_cut && title.rect[2] >= 36.0);
    assert!(el(&rt, "review-back").rect[2] >= 60.0);
}

#[test]
fn thread_card_shows_subtle_effort_pill_only_when_non_default() {
    let mut rt = scene("conversation", loom_app::SIZE);
    // Default effort ("medium") shows no effort pill.
    assert!(has(&rt, "thread-card:t-0001"));
    assert!(!has(&rt, "thread-card:t-0001:effort"), "default effort must not show a pill");
    assert!(!has(&rt, "thread-card:t-0002:effort"), "default effort must not show a pill");

    // Non-default effort ("high" on t-0001, "low" on t-0002) shows subtle pills with tooltips
    // and invalidates the ThreadCard memo cleanly without collapsing or overlapping the title.
    rt.update(|s, _| {
        if let Some(v) = s.view_mut() {
            if let Some(t) = v.threads.iter_mut().find(|t| t.id == "t-0001") {
                t.effort = "high".into();
            }
            if let Some(t) = v.threads.iter_mut().find(|t| t.id == "t-0002") {
                t.effort = "low".into();
            }
        }
    });
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);

    assert!(has(&rt, "thread-card:t-0001:effort"));
    assert_eq!(text_under(&rt, "thread-card:t-0001:effort"), "High effort");
    assert_eq!(el(&rt, "thread-card:t-0001:effort").help.as_deref(), Some("High effort (project default: Medium)"));
    assert_eq!(text_under(&rt, "thread-card:t-0002:effort"), "Low effort");
    assert_eq!(el(&rt, "thread-card:t-0002:effort").help.as_deref(), Some("Low effort (project default: Medium)"));
    let t1_title = el(&rt, "thread-card:t-0001:title").rect;
    let t1_pill = el(&rt, "thread-card:t-0001:effort").rect;
    assert!(t1_pill[2] > 0.0 && t1_title[0] + t1_title[2] <= t1_pill[0] + 0.5, "title ({t1_title:?}) must not overlap effort pill ({t1_pill:?})");

    // Returning t-0001 to default effort removes the pill again.
    rt.update(|s, _| {
        if let Some(t) = s.view_mut().and_then(|v| v.threads.iter_mut().find(|t| t.id == "t-0001")) {
            t.effort = "medium".into();
        }
    });
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "thread-card:t-0001:effort"), "returning to default effort must hide the pill");
}

#[test]
fn coordinator_prompt_previews_truncate_without_full_prompt_tooltip() {
    use loom_core::model::{CardStatus, ConvBody, ConvEntry, Suggestion, SuggestionCard};

    let long_prompt = "/ui-research Rethink the Loom thread header status strip so long titles, branch pills, PR badges, safeguard indicators, and action buttons never collide or overflow at 900 pt width. Audit every header state across Dark and Light themes, prototype progressive disclosure in HTML first, and document the trade-offs in DESIGN.md before changing any Rust code. Include concrete pixel budgets, keyboard focus order, and reduced-motion behavior for every overflow menu and collapsed pill.".repeat(2);
    let mut rt = scene("conversation", loom_app::SIZE);
    rt.update(|s, _| {
        if let Some(v) = s.view_mut() {
            for e in &mut v.conv {
                if let ConvBody::ThreadCard { thread, asked, .. } = &mut e.body
                    && thread == "t-0001"
                {
                    *asked = long_prompt.clone();
                }
            }
            v.conv.push(ConvEntry {
                n: 999,
                ts: 1_700_000_000,
                body: ConvBody::Suggestions(SuggestionCard {
                    text: String::new(),
                    thread: None,
                    items: vec![Suggestion {
                        title: "Audit header overflow".into(),
                        prompt: long_prompt.clone(),
                        repo: Some("storefront".into()),
                        base: None,
                        kind: None,
                        effort: None,
                        done_when: vec![],
                        after: vec![],
                        started: None,
                    }],
                    status: CardStatus::Open,
                }),
            });
        }
    });
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);

    let asked = el(&rt, "thread-card:t-0001:asked");
    assert!(asked.text_cut, "long prompt preview on thread card must still truncate to a single line");
    assert_eq!(asked.help, None, "thread-card prompt preview must not attach a full-prompt hover tooltip");
    assert!(asked.text.as_deref().is_some_and(|t| t.chars().count() <= 185 && t.ends_with('\u{2026}')), "thread-card AXStaticText must cap multi-KB prompts: {:?}", asked.text.as_deref().map(str::len));
    assert!(el(&rt, "thread-card:t-0001:title").help.as_deref().is_some_and(|h| h.ends_with(" · t-0001")), "title tooltip must still carry the thread id");

    let suggest = el(&rt, "suggest:999:prompt:0");
    assert!(suggest.text_cut, "long prompt preview on suggested-thread row must still clamp to 3 lines");
    assert_eq!(suggest.help, None, "suggested-thread prompt preview must not attach a full-prompt hover tooltip");
    assert!(suggest.text.as_deref().is_some_and(|t| t.chars().count() <= 365 && t.ends_with('\u{2026}')), "suggest AXStaticText must cap multi-KB prompts");

    // Click-to-open-thread behavior remains intact.
    click(&mut rt, "thread-card:t-0001");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.open_thread.as_deref(), Some("t-0001"));
}

fn sample_pr(pending: &[&str], failing: &[&str], passed: usize, review: Option<&str>, head: &str) -> loom_core::pr::PullRequest {
    loom_core::pr::PullRequest {
        comments: Vec::new(),
        number: 42,
        url: "https://github.example.com/acme/storefront/pull/42".into(),
        state: loom_core::pr::PrState::Open,
        review: review.map(str::to_owned),
        head: Some(head.into()),
        checked: 100,
        mergeable: Some(loom_core::pr::Mergeable::Mergeable),
        base_ref: Some("main".into()),
        head_ref: None,
        failing_checks: failing.iter().map(|s| (*s).to_owned()).collect(),
        pending_checks: pending.iter().map(|s| (*s).to_owned()).collect(),
        passed_checks: passed,
        unresolved_threads: 0,
    }
}

fn assert_pr_landing_strips_zero_cls(dark: bool) {
    use loom_core::model::{Appearance, PrLandingMode};
    let mut rt = scene("review-pr-merge", loom_app::SIZE);
    let (head_a, head_b) = ("aaaa111122223333", "bbbb444455556666");
    rt.update(|s, _| {
        if let Some(a) = s.app_settings.as_mut() { a.cfg.appearance = if dark { Appearance::Dark } else { Appearance::Light }; }
        s.projects[0].pull_requests = Some(true);
        s.projects[0].pr_landing_mode = Some(PrLandingMode::SignAndPushPr);
        if let Some(v) = s.view_mut() {
            if let Some(t) = v.threads.iter_mut().find(|t| t.id == "t-0001") { t.git.head = Some(head_a.into()); t.pr = None; }
            v.checks.remove("t-0001");
        }
    });
    rt.frame(1.0 / 60.0);
    let base_h = el(&rt, "review-header").rect[3];
    assert!((base_h - 40.0).abs() < 0.5 && has(&rt, "review-sign-push-pr") && text_under(&rt, "review-sign-push-pr").trim() == "Sign & push PR" && !has(&rt, "review-merge"));

    for (pr, want_state, want_pr, want_banner) in [
        (sample_pr(&["clippy", "ui-tests"], &[], 3, Some("Review required"), head_a), "PR open", "CI 3/5", Some("review-pr-ci-pending")),
        (sample_pr(&[], &["clippy", "unit-tests"], 3, None, head_a), "PR open · CI failed", "CI failing", Some("review-pr-ci-failing")),
        (sample_pr(&[], &[], 5, Some("Changes requested"), head_a), "PR open · Changes req.", "Changes req.", Some("review-pr-changes-req")),
        (sample_pr(&[], &[], 5, Some("Approved"), head_a), "PR ready to merge", "CI 5/5 · Approved", None),
    ] {
        rt.update(move |s, _| {
            if let Some(t) = s.view_mut().and_then(|v| v.threads.iter_mut().find(|t| t.id == "t-0001")) { t.pr = Some(pr); }
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(el(&rt, "review-header").rect[3], base_h);
        assert_eq!(text_under(&rt, "review-state").trim(), want_state);
        assert!(text_under(&rt, "review-pr").contains(want_pr));
        if let Some(b) = want_banner { assert!(has(&rt, b)); } else { assert_eq!(text_under(&rt, "review-merge").trim(), "Merge PR #42"); }
    }

    rt.update(|s, _| {
        if let Some(t) = s.view_mut().and_then(|v| v.threads.iter_mut().find(|t| t.id == "t-0001")) { t.git.head = Some(head_b.into()); }
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(el(&rt, "review-header").rect[3], base_h);
    assert_eq!(text_under(&rt, "review-state").trim(), "Unpushed commits");
    assert!(text_under(&rt, "review-pr").contains("stale head") && has(&rt, "review-sign-push-pr") && !has(&rt, "review-merge"));

    rt.update(|s, _| {
        s.review = None;
        s.open_thread = Some("t-0001".into());
        if let Some(t) = s.view_mut().and_then(|v| v.threads.iter_mut().find(|t| t.id == "t-0001")) {
            t.git.head = Some(head_a.into());
            t.pr = Some(sample_pr(&["clippy", "ui-tests"], &[], 3, None, head_a));
        }
    });
    rt.frame(1.0 / 60.0);
    assert!((el(&rt, "thread-header").rect[3] - 40.0).abs() < 0.5 && text_under(&rt, "thread-state").trim() == "PR open");
    click(&mut rt, "thread-details");
    assert!(text_under(&rt, "thread-details-pr").contains("CI 3/5"));

    rt.update(|s, _| {
        if let Some(t) = s.view_mut().and_then(|v| v.threads.iter_mut().find(|t| t.id == "t-0001")) { t.pr = None; }
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "needs-sign-push-pr:t-0001") && text_under(&rt, "needs-sign-push-pr:t-0001").trim() == "Sign & push PR");
}

#[cfg(test)]
fn assert_remote_op_pr_landing_cards() {
    use loom_core::model::PrLandingMode;
    use loom_core::pr::{Mergeable, PrState};
    use loom_core::remote::{Lease, PrPreview, PushRelation, RemoteOpKind, RemoteOpRecord, RemoteOpStatus};

    let mut rt_c = scene("board-ready", loom_app::SIZE);
    let slug = rt_c.state.current.clone().expect("current slug");
    let push_op = RemoteOpRecord {
        id: "rop-sp-1".into(), op: RemoteOpKind::Push, status: RemoteOpStatus::Open, repo: "loom".into(),
        remote_url: "https://github.com/derektraini/loom.git".into(), host: Some("github.com".into()),
        thread: Some("t-0001".into()), thread_title: Some("Add retry backoff".into()), branch: Some("loom/t-0001".into()),
        base: "main".into(), reason: Some("Safeguards verified; ready to open PR.".into()), suggested: true, sign_and_ready: true,
        head: Some("9f4c12a".into()), lease: Some(Lease::Absent), relation: Some(PushRelation::New), added: Vec::new(),
        added_total: 2, dropped_total: 0, behind_base: 0, unsigned_commits: 2, pr: None, sync: None,
        unsettled_safeguards: Vec::new(), blocker: None, previewed_at: 100, result: None,
    };
    let merge_op = RemoteOpRecord {
        id: "rop-mp-2".into(), op: RemoteOpKind::MergePr, status: RemoteOpStatus::Open,
        reason: Some("CI 5/5 passed and approved.".into()), sign_and_ready: false, head: Some("7d8a30e".into()),
        lease: Some(Lease::Oid("7d8a30e".into())), relation: Some(PushRelation::UpToDate), unsigned_commits: 0,
        pr: Some(PrPreview {
            number: 214, url: "https://github.com/derektraini/loom/pull/214".into(), state: PrState::Open,
            review: Some("Approved".into()), mergeable: Some(Mergeable::Mergeable), head_oid: Some("7d8a30e".into()),
            failing_checks: Vec::new(), pending_checks: Vec::new(), passed_checks: 5, unresolved_threads: 0,
        }),
        previewed_at: 101,
        ..push_op.clone()
    };
    rt_c.update(|s, _| {
        s.projects[0].pull_requests = Some(true);
        s.projects[0].pr_landing_mode = Some(PrLandingMode::SignAndPushPr);
        s.apply(loom_core::hub::UiEvent::RemoteOps { slug: slug.clone(), ops: vec![push_op, merge_op] });
        let v = s.views.get_mut(&slug).expect("project view");
        let n1 = v.conv.last().map_or(1, |e| e.n + 1);
        v.conv.push(loom_core::model::ConvEntry { n: n1, ts: 100, body: ConvBody::RemoteOp { op_id: "rop-sp-1".into(), text: "push".into() } });
        v.conv.push(loom_core::model::ConvEntry { n: n1 + 1, ts: 101, body: ConvBody::RemoteOp { op_id: "rop-mp-2".into(), text: "merge_pr".into() } });
    });
    rt_c.frame(1.0 / 60.0);
    let conv = &rt_c.state.views.get(&slug).expect("project view").conv;
    let (push_n, merge_n) = (conv[conv.len() - 2].n, conv[conv.len() - 1].n);
    assert!(text_under(&rt_c, &format!("remote-op:{push_n}:title")).contains("Sign & push PR"));
    assert!(text_under(&rt_c, &format!("remote-op:{push_n}:pills")).contains("PR only · won't merge"));
    assert_eq!(text_under(&rt_c, &format!("remote-op:{push_n}:approve")).trim(), "Sign & push PR");

    rt_c.update(|s, _| {
        let mut plain_push = s.views.get(&slug).expect("project view").remote_ops[0].clone();
        plain_push.id = "rop-plain-push".into();
        plain_push.sign_and_ready = false;
        let v = s.views.get_mut(&slug).expect("project view");
        v.remote_ops.push(plain_push);
        let n_plain = v.conv.last().map_or(1, |e| e.n + 1);
        v.conv.push(loom_core::model::ConvEntry { n: n_plain, ts: 102, body: ConvBody::RemoteOp { op_id: "rop-plain-push".into(), text: "push".into() } });
    });
    rt_c.frame(1.0 / 60.0);
    let plain_n = rt_c.state.views.get(&slug).expect("project view").conv.last().expect("last conv entry").n;
    assert_eq!(text_under(&rt_c, &format!("remote-op:{plain_n}:approve")).trim(), "Push");
    assert!(!has(&rt_c, &format!("remote-op:{plain_n}:pills")));
    assert!(text_under(&rt_c, &format!("remote-op:{merge_n}:title")).contains("Merge PR #214"));
    assert!(text_under(&rt_c, &format!("remote-op:{merge_n}:pills")).contains("Irreversible"));
    assert!(text_under(&rt_c, &format!("remote-op:{merge_n}:pills")).contains("CI 5/5 · Approved"));
    assert_eq!(text_under(&rt_c, &format!("remote-op:{merge_n}:approve")).trim(), "Merge PR #214");
}

#[test]
fn pr_landing_mode_settings_review_thread_queue_and_coordinator_zero_cls_dark_and_light() {
    use loom_core::model::PrLandingMode;

    let mut rt_set = scene("settings-workflow", loom_app::SIZE);
    assert!(has(&rt_set, "settings-pr-landing-mode") && has(&rt_set, "settings-pr-landing-mode-row"));
    rt_set.update(|s, _| {
        s.projects[0].pull_requests = Some(true);
        s.projects[0].pr_landing_mode = Some(PrLandingMode::SignAndPushPr);
    });
    rt_set.frame(1.0 / 60.0);
    assert!(text_under(&rt_set, "settings-pr-landing-mode-row").contains("Merge PR separately"));

    let rt_loom = scene("loom-settings-agents", loom_app::SIZE);
    assert!(has(&rt_loom, "loom-settings-pr-landing-mode") && has(&rt_loom, "loom-settings-pr-landing-mode-row"));

    for dark in [true, false] {
        assert_pr_landing_strips_zero_cls(dark);
    }
    assert_remote_op_pr_landing_cards();
}

#[test]
fn checkpoints_declared_writes_review_badges_and_coordinator_btw_ui() {
    // 1. Checkpoints sheet renders declared writes under turn summaries.
    let rt_cp = scene("thread-checkpoints", loom_app::SIZE);
    assert!(has(&rt_cp, "checkpoint:3:writes"), "Turn 2 renders declared writes list");
    assert!(text_under(&rt_cp, "checkpoint:3:writes").contains("src/cart/total.ts"), "{}", text_under(&rt_cp, "checkpoint:3:writes"));

    // 2. Review Changes badges declared Turn edits vs Git only files.
    let rt_rev = scene("review-declared-writes", loom_app::SIZE);
    assert_eq!(text_under(&rt_rev, "review-file-origin:0").trim(), "Turn edit");
    assert_eq!(text_under(&rt_rev, "review-file-origin:1").trim(), "Git only");

    // 3. Coordinator /btw docked card renders question, answer, Copy, Move to composer, and Dismiss.
    let mut rt_btw = scene("coordinator-btw", loom_app::SIZE);
    assert!(has(&rt_btw, "btw-card") && has(&rt_btw, "btw-copy") && has(&rt_btw, "btw-move") && has(&rt_btw, "btw-dismiss"));
    assert!(text_under(&rt_btw, "btw-question").contains("half-cent rounding"));
    assert!(text_under(&rt_btw, "btw-answer-scroll").contains("Ready for review"));
    // Clicking "Move to composer" moves question to composer and dismisses the card.
    click(&mut rt_btw, "btw-move");
    rt_btw.frame(1.0 / 60.0);
    assert!(!has(&rt_btw, "btw-card"), "card dismissed after Move to composer");
    assert!(rt_btw.state.draft.text.contains("half-cent rounding"), "question moved to composer: {}", rt_btw.state.draft.text);

    // 4. Coordinator slash picker offers /btw; Thread slash picker does NOT.
    rt_btw.update(|s, _| {
        s.draft = rune::TextEdit::new("/b");
        s.draft.set_caret(2);
        loom_app::view::slash::edited(s, loom_app::compose::Target::Coordinator);
    });
    rt_btw.frame(1.0 / 60.0);
    assert!(has(&rt_btw, "slash-item:btw"), "Coordinator slash picker offers /btw");
    rt_btw.update(|s, _| {
        s.open_thread = Some("t-0001".into());
        s.thread_draft = rune::TextEdit::new("/b");
        s.thread_draft.set_caret(2);
        loom_app::view::slash::edited(s, loom_app::compose::Target::Thread);
    });
    rt_btw.frame(1.0 / 60.0);
    assert!(!has(&rt_btw, "slash-item:btw"), "Thread slash picker must NOT offer /btw");

    // 5. Submitting `/btw ...` skips PendingSend local main-transcript bubble and sets v.btw busy.
    rt_btw.update(|s, _| {
        s.open_thread = None;
        s.draft = rune::TextEdit::new("/btw what is the current cap?");
        s.submit(loom_core::hub::SendMode::Steer);
    });
    rt_btw.frame(1.0 / 60.0);
    assert!(rt_btw.state.pending_sends.is_empty(), "/btw must skip PendingSend");
    assert!(rt_btw.state.view().and_then(|v| v.btw.as_ref()).is_some_and(|b| b.busy && b.question == "what is the current cap?"));
    // Busy /btw shows Strand dot-scope + "Checking project context…" and freezes under Reduce Motion.
    assert!(has(&rt_btw, "btw-scope") && text_under(&rt_btw, "btw-loading").contains("Checking project context…"));
    assert!(loom_app::scope::animating(&rt_btw.state), "busy /btw animates Strand dot-scope");
    rt_btw.update(|s, _| s.motion.force_reduced = true);
    rt_btw.frame(1.0 / 60.0);
    assert!(!loom_app::scope::animating(&rt_btw.state), "Reduce Motion freezes busy /btw weave");
    assert!(loom_app::scope::clock(&rt_btw.state).is_none(), "Reduce Motion renders static weave");
    rt_btw.update(|s, _| s.motion.force_reduced = false);
    rt_btw.frame(1.0 / 60.0);

    // Dismiss clears the card.
    click(&mut rt_btw, "btw-dismiss");
    rt_btw.frame(1.0 / 60.0);
    assert!(!has(&rt_btw, "btw-card"));
}

/// UX Safeguard: Zero CLS on `/btw` composer mode swap, bare `/btw` disabled "Ask aside",
/// and busy Coordinator still labels "Ask aside" (never "Queue").
#[test]
fn coordinator_btw_composer_mode_swap_zero_cls_and_ask_aside() {
    let rect_of = |rt: &Runtime<UiState>, key: &str| -> [f32; 4] {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("missing {key}")).rect
    };

    let mut rt = scene("coordinator-btw", loom_app::SIZE);
    rt.update(|s, _| {
        if let Some(slug) = s.current.clone()
            && let Some(v) = s.views.get_mut(&slug)
        {
            v.busy = true;
        }
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(text_under(&rt, "composer-target").trim(), "Coordinator");
    assert_eq!(text_under(&rt, "composer-send").trim(), "Queue");
    let header_before = rect_of(&rt, "composer-header");
    let composer_before = rect_of(&rt, "composer");
    assert!((header_before[3] - 20.0).abs() < 0.5, "composer-header stays 20 pt: {header_before:?}");

    // Bare `/btw` swaps header pill + hint + Outline "Ask aside" (disabled) with zero CLS.
    rt.update(|s, _| s.draft = rune::TextEdit::new("/btw"));
    rt.frame(1.0 / 60.0);
    assert_eq!(rect_of(&rt, "composer-header"), header_before, "zero CLS on composer-header for bare /btw");
    assert_eq!(rect_of(&rt, "composer"), composer_before, "zero CLS on composer box for bare /btw");
    assert_eq!(text_under(&rt, "composer-target").trim(), "Side question");
    assert_eq!(text_under(&rt, "composer-btw-hint").trim(), "Read-only · runs in parallel · not saved to conversation");
    assert_eq!(text_under(&rt, "composer-send").trim(), "Ask aside");
    let a11y = rt.accessibility_json();
    let send_node = common::a11y::node(&a11y, "composer-send").expect("composer-send a11y node");
    assert!(common::a11y::has_state(send_node, "disabled"), "bare /btw disables Ask aside button");

    // `/btw <question>` enables "Ask aside" even while Coordinator is busy, with zero CLS.
    rt.update(|s, _| s.draft = rune::TextEdit::new("/btw which thread touches total.ts?"));
    rt.frame(1.0 / 60.0);
    assert_eq!(rect_of(&rt, "composer-header"), header_before, "zero CLS on composer-header for /btw question");
    assert_eq!(rect_of(&rt, "composer"), composer_before, "zero CLS on composer box for /btw question");
    assert_eq!(text_under(&rt, "composer-send").trim(), "Ask aside");
    let a11y = rt.accessibility_json();
    let send_node = common::a11y::node(&a11y, "composer-send").expect("composer-send a11y node");
    assert!(!common::a11y::has_state(send_node, "disabled"), "/btw question enables Ask aside button");
}

/// UX Safeguard: Docked `/btw` Off-the-Record Slip supports Fold/Expand, Error + Retry,
/// and Escape dismissal (respecting open popups first) while keeping focus on `composer-input`.
#[test]
fn coordinator_btw_slip_fold_retry_and_escape_focus() {
    let mut rt = scene("coordinator-btw", loom_app::SIZE);
    assert!(has(&rt, "btw-divider") && has(&rt, "btw-esc-hint") && has(&rt, "btw-fold") && has(&rt, "btw-close"));

    // 1. Fold and expand docked btw_card.
    click(&mut rt, "btw-fold");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "btw-card") && !has(&rt, "btw-divider") && !has(&rt, "btw-answer-scroll") && has(&rt, "btw-question"));
    click(&mut rt, "btw-fold");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "btw-divider") && has(&rt, "btw-answer-scroll"));

    // 2. Error state shows Retry button, and pressing Retry re-enters busy state.
    rt.update(|s, _| {
        if let Some(slug) = s.current.clone()
            && let Some(v) = s.views.get_mut(&slug)
            && let Some(btw) = v.btw.as_mut()
        {
            btw.busy = false;
            btw.answer.clear();
            btw.error = Some("Read-only side question timed out".into());
        }
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "btw-error") && has(&rt, "btw-retry"));
    click(&mut rt, "btw-retry");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.view().and_then(|v| v.btw.as_ref()).is_some_and(|b| b.busy && b.error.is_none()));
    assert!(has(&rt, "btw-scope") && text_under(&rt, "btw-loading").contains("Checking project context…"));

    // 3. Escape dismisses open slash popup FIRST without dismissing /btw, then dismisses /btw
    //    and keeps focus on composer-input.
    rt.update(|s, _| {
        s.draft = rune::TextEdit::new("/b");
        s.draft.set_caret(2);
        loom_app::view::slash::edited(s, loom_app::compose::Target::Coordinator);
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "slash-item:btw"));
    rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "slash-item:btw"), "first Escape closes slash popup");
    assert!(has(&rt, "btw-card"), "first Escape leaves btw-card open while popup was active");

    rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "btw-card"), "second Escape dismisses btw-card");
    let mut focused_in_composer = false;
    rt.update(|_, tx| focused_in_composer = tx.focus_within("composer-input"));
    assert!(focused_in_composer, "focus stays on composer-input after Escape");
    type_text(&mut rt, "!");
    assert!(rt.state.draft.text.ends_with('!'), "typing after Escape lands in composer-input: {}", rt.state.draft.text);
}

#[cfg(test)]
fn apply_improve(rt: &mut Runtime<UiState>, target: loom_core::model::Target, original: &str, state: loom_core::improve::ImprovePhase) {
    let slug = rt.state.current.clone().expect("active project");
    rt.update(|s, _| { s.apply(loom_core::hub::UiEvent::ImproveState { slug, target, original: original.into(), state }); });
    rt.frame(1.0 / 60.0);
}

#[cfg(test)]
fn shift_cmd_p(rt: &mut Runtime<UiState>) {
    rt.key(rune::KeyEvent { key: rune::Key::Command('p'), mods: rune::Mods { cmd: true, shift: true, ..rune::Mods::default() } });
    rt.frame(1.0 / 60.0);
}

/// UX Safeguard: Option A 24x24 pt trailing icon button, `/better`, recessed Depth Slip (running),
/// in-place fill (never auto-sending), collapsible 4 findings + diff, and 1-click Undo.
#[test]
fn prompt_improvement_coordinator_empty_drafting_running_ready_and_undo() {
    use loom_core::improve::{ImprovePhase, ReceiptState, ToolReceipt};
    use loom_core::model::Target;

    let mut rt = scene("queue", loom_app::SIZE);
    let btn = el(&rt, "composer-improve").rect;
    let send = el(&rt, "composer-send").rect;
    assert!((btn[2] - 28.0).abs() < 1.0 && (btn[3] - 28.0).abs() < 1.0 && btn[0] + btn[2] <= send[0] + 1.0, "{btn:?} vs {send:?}");
    shift_cmd_p(&mut rt);
    assert!(!has(&rt, "improve-slip"), "empty draft must not open Depth Slip");

    rt.update(|s, _| {
        s.draft = rune::TextEdit::new("/bet");
        s.draft.set_caret(4);
        loom_app::view::slash::edited(s, loom_app::compose::Target::Coordinator);
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "slash-item:better"), "/better must appear in Coordinator slash picker");
    rt.update(|s, _| { s.slash.close(); s.draft = rune::TextEdit::new("make composer errors clearer"); });
    rt.frame(1.0 / 60.0);

    shift_cmd_p(&mut rt);
    assert!(has(&rt, "improve-slip") && has(&rt, "improve-scope") && has(&rt, "improve-cancel"));
    assert!(el(&rt, "improve-slip").rect[1] + el(&rt, "improve-slip").rect[3] <= el(&rt, "composer-header").rect[1] + 2.0);
    assert!(loom_app::scope::animating(&rt.state));
    apply_improve(&mut rt, Target::Coordinator, "make composer errors clearer", ImprovePhase::Running {
        phase: "Reading your code and files".into(), elapsed_secs: 18, tool_count: 4,
        receipts: vec![
            ToolReceipt { id: "r1".into(), tool: "read".into(), detail: "compose.rs".into(), state: ReceiptState::Ok },
            ToolReceipt { id: "r2".into(), tool: "grep".into(), detail: "send_mode".into(), state: ReceiptState::Running },
        ],
    });
    assert!(text_under(&rt, "improve-status").contains("Reading your code and files") && text_under(&rt, "improve-elapsed") == "18s");
    assert!(text_under(&rt, "improve-rcpt:0").contains("compose.rs") && text_under(&rt, "improve-tool-count") == "4 tools");

    let improved = "Inspect compose.rs failure paths, reproduce in headless tests, and run cargo test -p loom-app.";
    apply_improve(&mut rt, Target::Coordinator, "make composer errors clearer", ImprovePhase::Ready {
        improved: improved.into(),
        findings: vec!["Gap 1".into(), "Raw 2".into(), "Method 3".into(), "Proof 4".into()],
        elapsed_secs: 38, tool_count: 12,
    });
    assert_eq!(rt.state.draft.text, improved);
    assert!(rt.state.pending_sends.is_empty(), "must NEVER auto-send");
    assert!(has(&rt, "improve-finding:0") && has(&rt, "improve-finding:3") && !has(&rt, "improve-diff"));
    click(&mut rt, "improve-toggle-findings"); rt.frame(1.0 / 60.0); assert!(!has(&rt, "improve-findings"));
    click(&mut rt, "improve-toggle-diff"); rt.frame(1.0 / 60.0); assert!(has(&rt, "improve-diff-before") && has(&rt, "improve-diff-after"));
    click(&mut rt, "improve-undo"); rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.draft.text, "make composer errors clearer");
    assert!(!has(&rt, "improve-slip"));
}

/// UX Safeguard: No-clobber Replace/Append when user keeps typing, Error/Timeout Retry, and
/// two-step Esc cancel (slash popup first, then Depth Slip while keeping focus on composer-input).
#[test]
fn prompt_improvement_no_clobber_error_retry_and_escape_cancel() {
    use loom_core::improve::ImprovePhase;
    use loom_core::model::Target;

    let mut rt = scene("queue", loom_app::SIZE);
    let improved = "Improved prompt body.";
    rt.update(|s, _| s.draft = rune::TextEdit::new("initial draft"));
    rt.frame(1.0 / 60.0);
    click(&mut rt, "composer-improve"); rt.frame(1.0 / 60.0);
    rt.update(|s, _| {
        s.draft = rune::TextEdit::new("initial draft — user kept typing");
        s.note_composer_edit(loom_app::compose::Target::Coordinator);
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "improve-noclobber-note"));
    apply_improve(&mut rt, Target::Coordinator, "initial draft", ImprovePhase::Ready {
        improved: improved.into(), findings: vec!["F1".into()], elapsed_secs: 24, tool_count: 6,
    });
    assert_eq!(rt.state.draft.text, "initial draft — user kept typing");
    assert!(has(&rt, "improve-replace") && has(&rt, "improve-append"));
    click(&mut rt, "improve-append"); rt.frame(1.0 / 60.0);
    assert!(rt.state.draft.text.contains("user kept typing") && rt.state.draft.text.contains(improved));
    click(&mut rt, "improve-undo"); rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.draft.text, "initial draft — user kept typing");

    click(&mut rt, "composer-improve"); rt.frame(1.0 / 60.0);
    rt.update(|s, _| { s.draft = rune::TextEdit::new("edited"); s.note_composer_edit(loom_app::compose::Target::Coordinator); });
    apply_improve(&mut rt, Target::Coordinator, "orig", ImprovePhase::Ready {
        improved: improved.into(), findings: vec!["F1".into()], elapsed_secs: 10, tool_count: 2,
    });
    click(&mut rt, "improve-replace"); rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.draft.text, improved);

    rt.update(|s, _| s.draft = rune::TextEdit::new("keep me safe"));
    apply_improve(&mut rt, Target::Coordinator, "keep me safe", ImprovePhase::Failed { error: "Helper timed out after 120s.".into() });
    assert_eq!(rt.state.draft.text, "keep me safe");
    assert!(has(&rt, "improve-error") && has(&rt, "improve-retry"));
    click(&mut rt, "improve-retry"); rt.frame(1.0 / 60.0);
    assert!(has(&rt, "improve-scope"));

    rt.update(|s, _| {
        s.draft = rune::TextEdit::new("/bet"); s.draft.set_caret(4);
        loom_app::view::slash::edited(s, loom_app::compose::Target::Coordinator);
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "slash-item:better"));
    rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() }); rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "slash-item:better") && has(&rt, "improve-slip"));
    rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() }); rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "improve-slip"));
    let mut focused = false;
    rt.update(|_, tx| focused = tx.focus_within("composer-input"));
    assert!(focused, "focus returns to composer-input after Esc");
}

/// UX Safeguard: Thread composer exposes the 24x24 pt improve button, `/better` in slash picker,
/// recessed Depth Slip above `thread-composer-header`, and Esc cancels without exiting the thread.
#[test]
fn prompt_improvement_thread_composer_slip_and_escape_stays_in_thread() {
    let mut rt = scene("queue", loom_app::SIZE);
    rt.update(|s, _| {
        s.open_thread = Some("t-0001".into());
        s.thread_draft = rune::TextEdit::new("/bet");
        s.thread_draft.set_caret(4);
        loom_app::view::slash::edited(s, loom_app::compose::Target::Thread);
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "slash-item:better"));
    let th_btn = el(&rt, "thread-composer-improve").rect;
    assert!((th_btn[2] - 28.0).abs() < 1.0 && (th_btn[3] - 28.0).abs() < 1.0, "{th_btn:?}");

    rt.update(|s, _| { s.slash.close(); s.thread_draft = rune::TextEdit::new("improve this thread prompt"); });
    rt.frame(1.0 / 60.0);
    click(&mut rt, "thread-composer-improve"); rt.frame(1.0 / 60.0);
    assert!(has(&rt, "thread-improve-slip") && has(&rt, "thread-improve-scope"));
    assert!(el(&rt, "thread-improve-slip").rect[1] + el(&rt, "thread-improve-slip").rect[3] <= el(&rt, "thread-composer-header").rect[1] + 2.0);

    rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() }); rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "thread-improve-slip") && rt.state.open_thread.as_deref() == Some("t-0001"));
    let mut focused = false;
    rt.update(|_, tx| focused = tx.focus_within("thread-composer-input"));
    assert!(focused, "focus stays in thread-composer-input after Esc");
}

/// UX Safeguard #4 & Advisor #2: Clicking Retry after a failure never rewrites the composer's
/// edited draft or paste chips, and ImprovePhase::Cleared (emitted on project Pause) dismisses
/// the running Depth Slip and stops Scope animation without touching the draft.
#[test]
fn prompt_improvement_retry_preserves_edited_draft_and_pastes_and_cleared_stops_animation() {
    use loom_core::improve::ImprovePhase;
    use loom_core::model::Target;

    let mut rt = scene("queue", loom_app::SIZE);
    rt.update(|s, _| {
        let v = s.view_mut().expect("view");
        v.threads.clear();
        s.draft = rune::TextEdit::new("original failing prompt");
    });
    rt.frame(1.0 / 60.0);
    apply_improve(&mut rt, Target::Coordinator, "original failing prompt", ImprovePhase::Failed { error: "Helper timed out after 120s.".into() });

    // Edit the draft and attach a paste chip after failure, then press Retry.
    rt.update(|s, _| {
        s.draft = rune::TextEdit::new("edited prompt after failure");
        s.push_paste(loom_app::compose::Target::Coordinator, "pasted stack trace line 1\nline 2");
    });
    rt.frame(1.0 / 60.0);
    click(&mut rt, "improve-retry");
    rt.frame(1.0 / 60.0);

    assert_eq!(rt.state.draft.text, "edited prompt after failure", "Retry must never overwrite post-failure draft edits");
    assert_eq!(rt.state.draft_pastes.len(), 1, "Retry must preserve held paste chips");
    assert!(has(&rt, "improve-scope") && loom_app::scope::animating(&rt.state));
    let slip = rt.state.improve_slip(loom_app::compose::Target::Coordinator).expect("running slip");
    assert!(slip.original.contains("edited prompt after failure") && slip.original.contains("pasted stack trace"));

    // Hub pausing the project emits ImprovePhase::Cleared: slip vanishes, scope stops animating, draft stays intact.
    apply_improve(&mut rt, Target::Coordinator, "", ImprovePhase::Cleared);
    assert!(!has(&rt, "improve-slip"), "Cleared removes Depth Slip");
    assert!(!loom_app::scope::animating(&rt.state), "Scope stops animating once Depth Slip clears");
    assert_eq!(rt.state.draft.text, "edited prompt after failure");
    assert_eq!(rt.state.draft_pastes.len(), 1);
}

/// UX Safeguards #5 & #6: Adding a paste chip while the Depth helper runs triggers no-clobber
/// (Replace/Append instead of silently clobbering the paste), and clicking Replace followed by
/// Undo restores both the typed text AND the exact PasteChunk verbatim.
#[test]
fn prompt_improvement_paste_during_run_triggers_no_clobber_and_replace_undo_restores_pastes() {
    use loom_core::improve::ImprovePhase;
    use loom_core::model::Target;

    let mut rt = scene("queue", loom_app::SIZE);
    let paste_body = "thread 'main' panicked at src/main.rs:42:5\nstack backtrace:\n  0: foo";
    let improved = "Improved prompt grounded in src/main.rs:42.";

    // Start improvement with plain draft (no paste chips yet).
    rt.update(|s, _| s.draft = rune::TextEdit::new("fix this panic"));
    rt.frame(1.0 / 60.0);
    click(&mut rt, "composer-improve");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "improve-slip") && !has(&rt, "improve-noclobber-note"));

    // Safeguard #6: User pastes a long stack trace chip while helper is running (text field unchanged).
    rt.update(|s, _| s.push_paste(loom_app::compose::Target::Coordinator, paste_body));
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "improve-noclobber-note"), "adding a paste chip during run flags NoClobber immediately");

    // When Ready arrives, composer text and paste chip must NOT be clobbered; Replace/Append are offered.
    apply_improve(&mut rt, Target::Coordinator, "fix this panic", ImprovePhase::Ready {
        improved: improved.into(),
        findings: vec!["Check src/main.rs:42".into()],
        elapsed_secs: 14,
        tool_count: 3,
    });
    assert_eq!(rt.state.draft.text, "fix this panic", "paste-during-run must prevent in-place clobber");
    assert_eq!(rt.state.draft_pastes.len(), 1);
    assert_eq!(rt.state.draft_pastes[0].text, paste_body);
    assert!(has(&rt, "improve-replace") && has(&rt, "improve-append"));

    // Safeguard #5: Clicking Replace clears pastes and fills improved prompt; clicking Undo restores
    // BOTH the typed draft text AND the exact PasteChunk verbatim.
    click(&mut rt, "improve-replace");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.draft.text, improved);
    assert!(rt.state.draft_pastes.is_empty());
    assert!(has(&rt, "improve-undo"));

    click(&mut rt, "improve-undo");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.draft.text, "fix this panic", "Undo restores typed draft");
    assert_eq!(rt.state.draft_pastes.len(), 1, "Undo restores replaced paste chip");
    assert_eq!(rt.state.draft_pastes[0].text, paste_body, "Undo restores exact paste text verbatim");
    assert!(!has(&rt, "improve-slip"));
}

/// UX Safeguard #9: Running `/better` with a held paste chip (via Enter submit OR Improve button)
/// snapshots BOTH the pre-strip text and PasteChunks before stripping `/better` or clearing pastes,
/// so pressing Undo after completion restores the exact paste chip and original input verbatim.
#[test]
fn prompt_improvement_slash_better_with_paste_undo_restores_chip() {
    use loom_core::hub::SendMode;
    use loom_core::improve::ImprovePhase;
    use loom_core::model::Target;

    let mut rt = scene("queue", loom_app::SIZE);
    let paste_body = "error[E0382]: borrow of moved value: `snap`\n  --> src/state.rs:2544:28";
    let improved = "Clone the snapshot before moving into ImproveSlip and verify with cargo test.";

    // Case 1: Paste a chip, type `/better`, submit via Enter (`explicit_draft = Some(...)`),
    // receive Ready in-place fill, then press Undo -> chip and `/better` text are restored.
    rt.update(|s, _| {
        s.draft = rune::TextEdit::new("/better");
        s.push_paste(loom_app::compose::Target::Coordinator, paste_body);
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.draft_pastes.len(), 1);
    rt.update(|s, _| s.submit(SendMode::Steer));
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "improve-slip"), "submitting /better with paste opens Depth Slip");
    assert!(rt.state.draft_pastes.is_empty(), "/better expands paste into composer while running");

    apply_improve(&mut rt, Target::Coordinator, paste_body, ImprovePhase::Ready {
        improved: improved.into(),
        findings: vec!["Ground in src/state.rs:2544".into()],
        elapsed_secs: 11,
        tool_count: 2,
    });
    assert_eq!(rt.state.draft.text, improved);
    assert!(has(&rt, "improve-undo"));

    click(&mut rt, "improve-undo");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.draft.text, "/better", "Undo restores pre-strip /better text");
    assert_eq!(rt.state.draft_pastes.len(), 1, "Undo restores paste chip cleared by /better");
    assert_eq!(rt.state.draft_pastes[0].text, paste_body, "Undo restores paste chip body verbatim");
    assert!(!has(&rt, "improve-slip"));

    // Case 2: Same flow via Improve button (`explicit_draft = None`, `/better` parsed inside start_improve).
    rt.update(|s, _| {
        s.draft = rune::TextEdit::new("/better tighten this");
    });
    rt.frame(1.0 / 60.0);
    click(&mut rt, "composer-improve");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "improve-slip"));
    apply_improve(&mut rt, Target::Coordinator, "tighten this", ImprovePhase::Ready {
        improved: improved.into(),
        findings: vec!["Clarify verification".into()],
        elapsed_secs: 9,
        tool_count: 2,
    });
    assert_eq!(rt.state.draft.text, improved);
    click(&mut rt, "improve-undo");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.draft.text, "/better tighten this");
    assert_eq!(rt.state.draft_pastes.len(), 1, "Undo restores paste chip after button-triggered /better");
    assert_eq!(rt.state.draft_pastes[0].text, paste_body);
}



fn rail_press(rt: &mut Runtime<UiState>, key: rune::Key) {
    rt.key(rune::KeyEvent { key, mods: rune::Mods::default() });
    rt.frame(1.0 / 60.0);
}

/// An In progress row of a working thread with no task list says the phase of its tool calls
/// (held through a lone call of another kind), then a planned wait, and says Working only when no
/// call has a phase. A stalled thread open in the centre says why on its row, in the Waiting ink.
#[test]
fn in_progress_rows_say_the_settled_phase_a_planned_wait_or_the_stall() {
    use loom_core::model::{Item, ToolCall, ToolStatus, TranscriptItem};
    let mut rt = scene("queue", loom_app::SIZE);
    let call = |n: u64, ts: i64, tool: &str, detail: &str| TranscriptItem {
        n,
        ts,
        body: Item::Tool(ToolCall { text: String::new(), tool: tool.into(), id: String::new(), status: ToolStatus::Ok, detail: detail.into(), step: String::new(), duration_ms: None, exit_code: None }),
    };
    let set = |rt: &mut Runtime<UiState>, calls: &[(&str, &str)], wait: Option<(&str, i64)>| {
        let calls: Vec<(String, String)> = calls.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect();
        let wait = wait.map(|(job, secs)| (job.to_owned(), secs));
        rt.update(move |s, _| {
            let now = s.now();
            let v = s.view_mut().unwrap();
            let t = v.threads.iter_mut().find(|t| t.id == "t-0002").unwrap();
            t.state = ThreadState::Working;
            t.steps = None;
            v.activity = vec![loom_core::activity::ThreadActivity { tid: "t-0002".into(), action: "working".into(), action_since: now - 3, turn_started: now - 72, last_event: now - 1, queued: 0, steps: None, wait: wait.map(|(j, d)| (j, now + d)), perm_review: None }];
            let items = calls.iter().enumerate().map(|(i, (tool, detail))| call(i as u64 + 1, now - 60 + i as i64, tool, detail)).collect();
            v.transcripts.insert("t-0002".into(), items);
        });
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
    };
    let sub = |rt: &Runtime<UiState>| text_under(rt, "needs-line:t-0002:sub");

    set(&mut rt, &[("Read", "a.rs"), ("Read", "b.rs"), ("Edit", "a.rs")], None);
    assert_eq!(sub(&rt), "Exploring · 1m 12s", "one edit among looks does not flip the word");
    set(&mut rt, &[("Read", "a.rs"), ("Read", "b.rs"), ("Edit", "a.rs"), ("Edit", "b.rs")], None);
    assert_eq!(sub(&rt), "Editing · 1m 12s", "two edits in a row do");
    set(&mut rt, &[("Bash", "cargo test -p loom-term")], None);
    assert_eq!(sub(&rt), "Testing · 1m 12s");
    set(&mut rt, &[("Bash", "git commit -m x")], None);
    assert_eq!(sub(&rt), "Working · 1m 12s", "no call has a phase: Working");
    set(&mut rt, &[("Edit", "a.rs")], Some(("the eval run", 600)));
    assert!(sub(&rt).starts_with("Waiting for the eval run until "), "{}", sub(&rt));
    // A fixed 64 pt row all the while: the words change, the geometry never does.
    assert!((el(&rt, "needs-line:t-0002").rect[3] - 64.0).abs() < 0.5);

    // A stalled thread open in the centre: its row says why, in Waiting Amber.
    let rt = scene("stall-card", loom_app::SIZE);
    assert_eq!(text_under(&rt, "needs-line:t-0002:sub"), "No progress · 25m");
    assert!(!has(&rt, "needs-stall:t-0002"), "the open stalled thread's card gives way to its row");
}

/// A stalled thread's card ranks after every direct ask, however old the ask is.
#[test]
fn a_stalled_thread_ranks_after_the_direct_asks() {
    let mut rt = scene("stall-card", loom_app::SIZE);
    rt.update(|s, _| {
        s.open_thread = None;
        let v = s.view_mut().unwrap();
        v.threads[0].state = ThreadState::Failed { why: "the worker died".into(), retry: None };
        v.threads[0].updated = 1;
    });
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    let y = |k: &str| el(&rt, k).rect[1];
    let (ask, stalled) = (keys(&rt, "needs-ask:"), keys(&rt, "needs-stall:"));
    assert!(ask.contains(&"needs-ask:t-0001".to_owned()), "the failed thread is a direct ask: {ask:?}");
    assert!(stalled.contains(&"needs-stall:t-0002".to_owned()) && stalled.contains(&"needs-stall:t-0007".to_owned()), "{stalled:?}");
    for a in &ask {
        assert!(stalled.iter().all(|st| y(a) < y(st)), "{a} (a direct ask, however old) leads every stalled card");
    }
}

/// ↑/↓ step through the rail's visible cards and rows from the Coordinator row, Return opens the
/// focused row, Esc gives the keyboard back to the composer, and letters still do nothing.
#[test]
fn arrows_step_through_the_rail_return_opens_and_escape_leaves() {
    let mut rt = scene("queue", loom_app::SIZE);
    click(&mut rt, "needs-coordinator");
    rt.frame(1.0 / 60.0);
    let focus = |rt: &Runtime<UiState>| common::a11y::focused(rt);
    assert_eq!(focus(&rt).as_deref(), Some("needs-coordinator"));

    let mut seen = vec![];
    for _ in 0..30 {
        rail_press(&mut rt, rune::Key::Down);
        let f = focus(&rt).unwrap_or_default();
        if seen.last() == Some(&f) {
            break;
        }
        seen.push(f);
    }
    assert!(seen.len() >= 3, "arrows reach the cards and rows below the Coordinator: {seen:?}");
    assert!(seen.iter().all(|k| k.starts_with("needs-")), "focus never leaves the rail: {seen:?}");
    let rows: Vec<&String> = seen.iter().filter(|k| k.starts_with("needs-line:") && k.matches(':').count() == 1).collect();
    assert!(!rows.is_empty(), "an In progress or Done row is a stop: {seen:?}");

    // Up retraces the same stops back to the Coordinator row and stops there.
    for want in seen.iter().rev().skip(1) {
        rail_press(&mut rt, rune::Key::Up);
        assert_eq!(focus(&rt).as_deref(), Some(want.as_str()));
    }
    rail_press(&mut rt, rune::Key::Up);
    assert_eq!(focus(&rt).as_deref(), Some("needs-coordinator"));
    rail_press(&mut rt, rune::Key::Up);
    assert_eq!(focus(&rt).as_deref(), Some("needs-coordinator"), "the first row stops");

    // Letters do nothing (no single-key triage), and Return opens the focused row's thread.
    let row = rows[0].clone();
    let tid = row.strip_prefix("needs-line:").unwrap().to_owned();
    let k = row_key(&tid);
    rt.update(move |_, tx| tx.focus(k.clone(), true));
    rt.frame(1.0 / 60.0);
    rt.key(rune::KeyEvent { key: rune::Key::Text("j".into()), mods: rune::Mods::default() });
    rt.frame(1.0 / 60.0);
    assert_eq!(focus(&rt), Some(row.clone()));
    assert!(rt.state.open_thread.is_none());
    rail_press(&mut rt, rune::Key::Enter);
    assert_eq!(rt.state.open_thread.as_deref(), Some(tid.as_str()), "Return opens the focused row");

    // Esc from the rail returns the keyboard to the centre; the thread stays open.
    let k = row_key(&tid);
    rt.update(move |_, tx| tx.focus(k.clone(), true));
    rt.frame(1.0 / 60.0);
    rail_press(&mut rt, rune::Key::Escape);
    // The composer's field (a text input is keyed `input` inside its container).
    assert_eq!(focus(&rt).as_deref(), Some("input"), "the keyboard is in the centre composer");
    assert_eq!(rt.state.open_thread.as_deref(), Some(tid.as_str()));
}

fn row_key(tid: &str) -> String {
    format!("needs-line:{tid}")
}

/// Threads past the braid's six filaments show as a quiet "+N more" at the end of the composer's
/// track, inside it, with the track's own height unchanged (0 pt CLS).
#[test]
fn the_composer_braid_says_how_many_threads_it_left_off() {
    let mut rt = scene("conversation", loom_app::SIZE);
    let track = |rt: &Runtime<UiState>| el(rt, "composer-scope").rect;
    let before = track(&rt);
    assert!(!has(&rt, "composer-scope-more"), "no overflow, no label");
    rt.update(|s, _| {
        let v = s.view_mut().unwrap();
        v.busy = false;
        let template = v.threads[0].clone();
        v.threads = (1..=8)
            .map(|i| {
                let mut t = template.clone();
                t.id = format!("t-{i:04}");
                t.state = ThreadState::Working;
                t
            })
            .collect();
    });
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(text_under(&rt, "composer-scope-more"), "+2 more");
    let (bar, more) = (track(&rt), el(&rt, "composer-scope-more").rect);
    assert_eq!(bar, before, "the track keeps its place and size");
    assert!(more[0] >= bar[0] && more[0] + more[2] <= bar[0] + bar[2] && more[1] >= bar[1] && more[1] + more[3] <= bar[1] + bar[3], "the label sits inside the track: {more:?} in {bar:?}");
    assert!(el(&rt, "composer-scope").label.as_deref().is_some_and(|l| l.ends_with("2 more not shown")), "{:?}", el(&rt, "composer-scope").label);
}

#[test]
fn large_files_tab_virtualizes_rows_and_scrolls_to_offscreen_files() {
    let mut rt = scene("overview-files", loom_app::SIZE);
    let slug = rt.state.current.clone().expect("active project");
    rt.update(move |s, _| {
        let v = s.view_mut().expect("project view");
        v.library = (0..120)
            .map(|i| loom_core::model::LibItem {
                id: format!("lib-{i:03}"),
                path: format!("files/docs/spec-{i:03}.md"),
                origin: "user".into(),
                size: 1024 + i as u64,
                sha256: String::new(),
                added: 2000 - i as i64,
                thread: None, versions: Vec::new(),
            })
            .collect();
        let tid = v.threads[0].id.clone();
        let thread_files: Vec<loom_core::files::FileEntry> = (0..60)
            .map(|i| loom_core::files::FileEntry {
                rel: format!("src/file_{i:03}.rs"),
                abs: std::path::PathBuf::from(format!("/tmp/loom-virt/src/file_{i:03}.rs")),
                name: format!("file_{i:03}.rs"),
                size: 512 + i as u64,
                modified: 3000 - i as i64,
                change: Some(loom_core::files::Change::New),
                title: None,
                excerpt: None,
            })
            .collect();
        s.files.by_project.insert(slug.clone(), vec![(tid.clone(), thread_files)]);
        s.files.open.insert(tid);
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    rt.settle_all();
    rt.frame(1.0 / 60.0);

    let tid = rt.state.view().unwrap().threads[0].id.clone();
    let mounted_files = |rt: &Runtime<UiState>| {
        keys(rt, "context-item:").into_iter().filter(|k| k.matches(':').count() == 1).count()
            + keys(rt, "files-file:").into_iter().filter(|k| k.matches(':').count() == 2).count()
    };
    let initial = mounted_files(&rt);
    assert!((5..80).contains(&initial), "180 files should mount only a bounded viewport slice, got {initial}");
    let last_key = format!("files-file:{tid}:src/file_059.rs");
    assert!(!has(&rt, &last_key), "far-bottom file must not be mounted initially");

    let target = last_key.clone();
    rt.update(move |_, tx| tx.scroll_into_view(target.clone()));
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert!(has(&rt, &last_key), "scroll_into_view must mount the off-screen file row");
    assert!(!has(&rt, "context-item:lib-000"), "top library item unmounts after scrolling to bottom");
    let after_scroll = mounted_files(&rt);
    assert!((5..80).contains(&after_scroll), "mounted files stay bounded after scroll, got {after_scroll}");

    // Search narrows directly to a single matching file regardless of scroll position.
    rt.update(|s, _| s.files.query = rune::TextEdit::new("file_059"));
    for _ in 0..6 {
        rt.frame(1.0 / 60.0);
    }
    assert!(has(&rt, &last_key));
    assert_eq!(text_under(&rt, "files-count"), "1 file matches \u{201c}file_059\u{201d}");
}

#[cfg(test)]
fn seed_large_rail(rt: &mut Runtime<UiState>) {
    rt.update(|s, _| {
        let v = s.view_mut().expect("project view");
        let template = v.threads[0].clone();
        let mut threads = Vec::with_capacity(95);
        for (prefix, count, base_ts, make_state) in [
            ("t-1", 5usize, 9_000i64, (|i: usize| (format!("Ask thread {i}"), ThreadState::WaitingOnYou(loom_core::model::Wait::Asked { text: format!("Question {i}?") }))) as fn(usize) -> (String, ThreadState)),
            ("t-2", 80, 8_000, |i| (format!("Working thread {i}"), ThreadState::Working)),
            ("t-3", 10, 7_000, |i| (format!("Done thread {i}"), ThreadState::from(StateKind::Idle))),
        ] {
            for i in 0..count {
                let mut t = template.clone();
                let (title, state) = make_state(i);
                t.id = format!("{prefix}{i:03}");
                t.title = title;
                t.state = state;
                t.updated = base_ts - i as i64;
                t.origin = loom_core::model::ThreadOrigin::Coordinator;
                threads.push(t);
            }
        }
        v.threads = threads;
        v.stalls.clear();
        v.activity.clear();
        v.base_ahead.clear();
        s.queue.done_all = true;
    });
    for _ in 0..10 { rt.frame(1.0 / 60.0); }
    rt.settle_all();
    rt.frame(1.0 / 60.0);
}

#[test]
fn large_right_rail_virtualizes_rows_and_keyboard_navigation_reaches_offscreen_items() {
    let mut rt = scene("queue", loom_app::SIZE);
    seed_large_rail(&mut rt);

    let mounted_rows = |rt: &Runtime<UiState>| {
        keys(rt, "needs-ask:").into_iter().filter(|k| k.matches(':').count() == 1).count()
            + keys(rt, "needs-line:").into_iter().filter(|k| k.matches(':').count() == 1).count()
    };
    let initial = mounted_rows(&rt);
    assert!((5..60).contains(&initial), "95 rail threads should mount only a bounded viewport slice, got {initial}");
    assert!(!has(&rt, "needs-line:t-3009"));

    click(&mut rt, "needs-coordinator");
    rt.frame(1.0 / 60.0);
    assert_eq!(common::a11y::focused(&rt).as_deref(), Some("needs-coordinator"));

    assert!((0..100).any(|_| { rail_press(&mut rt, rune::Key::Down); common::a11y::focused(&rt).as_deref() == Some("needs-line:t-3009") }));
    assert!(has(&rt, "needs-line:t-3009"));
    assert!((5..60).contains(&mounted_rows(&rt)));
    assert!((0..100).any(|_| { rail_press(&mut rt, rune::Key::Up); common::a11y::focused(&rt).as_deref() == Some("needs-coordinator") }));
}

#[test]
fn large_plan_tab_virtualizes_steps_and_scrolls_to_offscreen_items() {
    let mut rt = scene("overview-plan", loom_app::SIZE);
    let mut md = String::from("## Goal\n\nKeep the overview sheet fast at scale.\n\n## To do\n\n");
    for i in 0..140 {
        md.push_str(&format!("- [ ] Virtualized plan step number {i}\n"));
    }
    md.push_str("\n## Done\n\n- [x] Initial milestone\n");
    rt.update(move |s, _| {
        let v = s.view_mut().expect("project view");
        v.plan_doc = loom_core::plan::PlanDocument::parse(&md);
        v.plan_outcomes = v.plan_doc.outcomes();
        v.plan = md.clone();
        v.plan_meta.revision += 1;
    });
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    rt.settle_all();
    rt.frame(1.0 / 60.0);

    let mounted_steps = |rt: &Runtime<UiState>| keys(rt, "plan-step:").into_iter().filter(|k| k.matches(':').count() == 1).count();
    let initial = mounted_steps(&rt);
    assert!((5..60).contains(&initial), "140 plan steps should mount only a bounded viewport slice, got {initial}");
    assert!(!has(&rt, "plan-step:139"), "last plan step must not be mounted initially");

    rt.update(|_, tx| tx.scroll_into_view("plan-step-row:139"));
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert!(has(&rt, "plan-step:139"), "scroll_into_view must mount the off-screen plan step");
    assert!(!has(&rt, "plan-step:0"), "first plan step unmounts after scrolling to bottom");
    let after_scroll = mounted_steps(&rt);
    assert!((5..60).contains(&after_scroll), "mounted steps stay bounded after scroll, got {after_scroll}");
}

#[test]
fn thread_details_popover_anchoring_and_scrollbar_clearance() {
    // F02: Thread Details popover anchors right edge to thread-details trigger in Dark & Light,
    // has Close (×), keeps Copy/Open clear of the scrollbar, and keeps Safeguards + Steps + Runtime reachable.
    for dark in [true, false] {
        let mut rt = scene("thread-header-crowded", (1280.0, 800.0));
        rt.update(|s, _| { if let Some(a) = s.app_settings.as_mut() { a.cfg.appearance = if dark { loom_core::model::Appearance::Dark } else { loom_core::model::Appearance::Light }; } });
        rt.frame(1.0 / 60.0);
        rt.key(rune::KeyEvent { key: rune::Key::Command('i'), mods: rune::Mods { cmd: true, ctrl: true, ..rune::Mods::default() } });
        rt.frame(0.5);
        assert!(has(&rt, "thread-details-popover") && has(&rt, "thread-details-close"));
        let btn_r = el(&rt, "thread-details").rect;
        let pop_r = el(&rt, "thread-details-popover").rect;
        let pane_r = el(&rt, "main-pane").rect;
        let btn_cx = btn_r[0] + btn_r[2] * 0.5;
        assert!(btn_cx >= pop_r[0] && btn_cx <= pop_r[0] + pop_r[2] && pop_r[0] >= pane_r[0] - 0.5 && pop_r[0] + pop_r[2] <= pane_r[0] + pane_r[2] + 0.5,
            "dark={dark}: popover {pop_r:?} should anchor to thread-details {btn_r:?} inside main-pane {pane_r:?}");
        click(&mut rt, "thread-details-safeguards-toggle");
        rt.frame(1.0 / 60.0);
        rt.update(|_, tx| tx.scroll_into_view_in("thread-details-scroll", "thread-details-steps-toggle"));
        rt.frame(1.0 / 60.0);
        click(&mut rt, "thread-details-steps-toggle");
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        assert!(has(&rt, "thread-safeguards-list") && has(&rt, "thread-steps-list") && has(&rt, "thread-details-quiet"));
        let scroll_r = el(&rt, "thread-details-scroll").rect;
        for key in ["thread-branch", "thread-back-research"] {
            let r = el(&rt, key).rect;
            assert!(scroll_r[0] + scroll_r[2] - (r[0] + r[2]) >= 11.0, "dark={dark}: {key} needs >= 11 pt right gutter: scroll={scroll_r:?} row={r:?}");
        }
        click(&mut rt, "thread-details-close");
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "thread-details-popover"), "dark={dark}: Close (×) must close thread-details-popover");
    }
}

#[test]
fn build_reuse_titles_pr_links_and_checkpoints_height() {
    // F13 + F27 (PR URLs in system rows): build-reuse rows resolve thread titles (never raw t-NNNN),
    // and PR URLs render as clickable links.
    let mut rt = scene("thread-report-receipts", (1280.0, 800.0));
    let t2_title = rt.state.thread("t-0002").expect("t-0002").title.clone();
    rt.update(|s, _| {
        let v = s.view_mut().unwrap();
        let tr = v.transcripts.get_mut("t-0001").unwrap();
        let next = tr.iter().map(|i| i.n).max().unwrap_or(0) + 1;
        tr.push(loom_core::model::TranscriptItem { n: next, ts: 100, body: loom_core::model::Item::System { text: "Reused the build of t-0002: target starts as an APFS clone of it (0.2 s).".into(), mark: None } });
        tr.push(loom_core::model::TranscriptItem { n: next + 1, ts: 101, body: loom_core::model::Item::System { text: "Reused the build of t-9999: target starts as an APFS clone of it (0.1 s).".into(), mark: None } });
        tr.push(loom_core::model::TranscriptItem { n: next + 2, ts: 102, body: loom_core::model::Item::System { text: "Pushed the branch and opened pull request #407: https://github.com/derektraini/loom/pull/407".into(), mark: None } });
    });
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    let all_text: String = rt.elements().into_iter().filter_map(|e| e.text).collect::<Vec<_>>().join("\n");
    assert!(all_text.contains(&t2_title), "build reuse row should show source thread title {t2_title:?}");
    assert!(!all_text.contains("Reused the build of t-0002"), "build reuse row must not show raw t-0002");
    assert!(!all_text.contains("t-9999"), "unknown build reuse thread must not show raw t-9999");
    assert!(all_text.contains("Reused the build of a previous thread"), "unknown build reuse thread should use fallback");
    rt.take_url_requests();
    let pr_url = "https://github.com/derektraini/loom/pull/407";
    let (lx, ly) = rt.find(pr_url).expect("PR URL in system row must be a clickable link");
    rt.pointer_move(lx, ly);
    rt.pointer_down(lx, ly);
    rt.pointer_up(lx, ly);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.take_url_requests(), [pr_url], "clicking PR URL in system row must open it");

    // F27 (Checkpoints height): caps at 560 pt for many items and shrinks cleanly for 2 items.
    let mut rt = scene("thread-checkpoints", (1280.0, 800.0));
    let full_h = el(&rt, "checkpoints-dialog").rect[3];
    assert!(full_h <= 560.5, "checkpoints dialog with many items must cap at 560 pt, got {full_h}");
    rt.update(|s, _| {
        if let Some(cp) = s.view_mut().unwrap().checkpoints.get_mut("t-0001") {
            cp.items.truncate(2);
        }
        s.view_mut().unwrap().revert_blocked = None;
    });
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    let compact_h = el(&rt, "checkpoints-dialog").rect[3];
    assert!(compact_h < 420.0, "checkpoints dialog with 2 items should fit content without void, got {compact_h}");
}

#[test]
fn ai_reviewed_permissions_receipts_queue_and_single_focal_strand() {
    // Safeguard 2: 24 pt folded receipts with 0 Needs-you queue entries, plus expanded Outline overrides.
    let mut rt = scene("permission-ai-reviewed", (1280.0, 800.0));
    assert!((el(&rt, "perm:req-l1:receipt").rect[3] - 24.0).abs() < 0.5, "folded L1 receipt must be 24 pt");
    assert!((el(&rt, "perm:req-l1-blk:receipt").rect[3] - 24.0).abs() < 0.5, "folded blocked receipt must be 24 pt");
    assert_eq!(text_under(&rt, "perm:req-l1:done"), "Allowed by rule");
    assert_eq!(text_under(&rt, "perm:req-l2:done"), "AI allowed");
    assert_eq!(text_under(&rt, "perm:req-l1-blk:done"), "Blocked by policy");
    assert!(keys(&rt, "needs-perm:").is_empty() && !has(&rt, "needs-ask:t-0002"), "auto-approved calls must never enter Needs you");
    assert!(has(&rt, "perm:req-l2:tighten-ask") && has(&rt, "perm:req-l2:tighten-block"), "expanded AI receipt exposes 1-click Outline overrides");
    // Layer 1 policy block exposes rationale + Outline Ask next time escape hatch.
    click(&mut rt, "perm:req-l1-blk:receipt");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "perm:req-l1-blk:rationale") && has(&rt, "perm:req-l1-blk:tighten-ask") && !has(&rt, "perm:req-l1-blk:tighten-block"));

    // Safeguard 4: in-flight review past 1 s shows still Bayer field + words, zero spinners, Single Focal Strand preserved.
    assert!(has(&rt, "perm-review-inflight"), "in-flight review row must appear past 1 s");
    assert_eq!(el(&rt, "perm-review-inflight").label.as_deref(), Some("Reviewing bash against Balanced policy…"));
    assert!(has(&rt, "perm-review-bayer"), "Bayer field renders beside words");
    assert!(keys(&rt, "dither-field").is_empty(), "must not mount a second live dither field while composer Strand moves");
    assert!(has(&rt, "thread-composer-scope") && !has(&rt, "composer-scope"), "Single Focal Strand: only thread-composer-scope");
    assert!(keys(&rt, "spinner").is_empty(), "zero spinners during review");
    // Reduce Motion freezes the Strand while keeping the accessible review status visible.
    rt.state.motion.force_reduced = true;
    rt.frame(1.0 / 60.0);
    assert!(!loom_app::scope::animating(&rt.state));
    assert!(has(&rt, "perm-review-inflight"));

    // Under 1 s: in-flight banner stays invisible (no sub-second flicker).
    rt.state.motion.force_reduced = false;
    rt.update(|s, _| {
        let now = s.now();
        if let Some(a) = s.view_mut().unwrap().activity.iter_mut().find(|a| a.tid == "t-0002") {
            a.perm_review = Some((now, "Reviewing bash against Balanced policy".into()));
        }
    });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "perm-review-inflight"), "sub-second review must remain invisible");
}

#[test]
fn ai_reviewed_permission_tighten_round_trip_to_settings_and_revoke() {
    // Safeguard 3 (UI round-trip): AI allow -> 1-click "Ask next time" on expanded receipt ->
    // visible in Settings > Workflow > Permission grants -> Revoke removes it cleanly.
    let ask = |cmd: &str| json!({"tool": "bash", "input": {"command": cmd}, "ask_permission": true, "result": "ok"});
    let rules = json!([
        {"when": {"role": "coordinator"}, "envelope": {"say": "Started.", "actions": [{"type": "start_thread", "title": "Fix fixtures", "prompt": "run rm", "repo": "demo"}]}},
        {"when": {"role": "permission_reviewer"}, "envelope": {"verdict": "allow", "reason": "Reversible delete under target/."}},
        {"when": {"role": "thread", "contains": "run rm"}, "script": [ask("cd crates && rm -rf target/tmp-ui"), {"report": {"status": "done", "summary": "cleared"}}]},
    ]);
    let f = Fake::new("perm-ui-tighten", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    let slug = rt.state.current.clone().unwrap();
    rt.state.send(loom_core::hub::Command::UpdateProject {
        slug: slug.clone(),
        edit: loom_core::hub::ProjectEdit::PermissionPolicy(loom_core::perm_review::PermissionPolicy {
            reviewer_enabled: true,
            preset: loom_core::perm_review::PermissionPreset::Balanced,
            ..Default::default()
        }),
    });
    pump_until(&mut rt, 5.0, "reviewer enabled", |rt| rt.state.project().is_some_and(|p| p.permission_policy.reviewer_enabled));
    send_message(&mut rt, "please clear");
    pump_until(&mut rt, 20.0, "thread settled without manual prompt", |rt| {
        rt.state.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state.kind() == StateKind::Idle)
    });
    assert!(keys(&rt, "needs-perm:").is_empty(), "AI-allowed call must not enter Needs you");

    rt.update(|s, _| s.open_thread = Some("t-0001".into()));
    pump_until(&mut rt, 5.0, "AI allowed receipt", |rt| keys(rt, "perm:").iter().any(|k| k.ends_with(":receipt")));
    let receipt_key = keys(&rt, "perm:").into_iter().find(|k| k.ends_with(":receipt")).unwrap();
    let req = receipt_key.trim_start_matches("perm:").trim_end_matches(":receipt").to_owned();
    assert_eq!(text_under(&rt, &format!("perm:{req}:done")), "AI allowed");

    click(&mut rt, &receipt_key);
    pump_until(&mut rt, 5.0, "Ask next time button", |rt| has(rt, &format!("perm:{req}:tighten-ask")));
    click(&mut rt, &format!("perm:{req}:tighten-ask"));
    pump_until(&mut rt, 5.0, "rule saved on project", |rt| rt.state.project().is_some_and(|p| !p.permission_policy.rules.is_empty()));
    let saved = rt.state.project().unwrap().permission_policy.rules[0].clone();
    assert_eq!(saved.pattern, "rm -rf", "tightening `cd crates && rm -rf ...` must target `rm -rf`");
    let rule_id = saved.id;

    // Open Settings > Workflow and verify the tightened rule is visible and revocable in Permission grants.
    rt.update(|s, _| {
        s.load_settings_drafts();
        s.screen = loom_app::state::Screen::Settings;
        s.settings_tab = loom_app::state::SettingsTab::Workflow;
    });
    pump_until(&mut rt, 5.0, "rule shown in Settings grants", |rt| has(rt, &format!("settings-grant:rule:{rule_id}")));
    assert!(has(&rt, "settings-perm-reviewer") && has(&rt, "settings-perm-preset"));
    let rev_key = format!("settings-grant-revoke:rule:{rule_id}");
    reveal(&mut rt, "settings-grants");
    click(&mut rt, &rev_key);
    pump_until(&mut rt, 5.0, "rule revoked from Settings", |rt| !has(rt, &format!("settings-grant:rule:{rule_id}")) && rt.state.project().is_some_and(|p| p.permission_policy.rules.is_empty()));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[cfg(test)]
fn scene_themed(name: &'static str, size: (f32, f32), dark: bool) -> Runtime<UiState> {
    let mut rt = App::new(loom_app::spec())
        .chrome(loom_app::chrome())
        .init(move || {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == name).expect("named scene").1)(&mut s);
            s
        })
        .headless_runtime(size, Env::new(dark, 2.0));
    rt.frame(0.0);
    for _ in 0..12 { if !rt.frame(0.0) { break; } }
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    rt
}

struct LayoutSnap {
    rail: Vec<(String, [f32; 4])>,
    halt: [f32; 4],
    last_item: Option<[f32; 4]>,
}

fn rail_and_transcript_rects(rt: &Runtime<UiState>) -> LayoutSnap {
    let rail: Vec<(String, [f32; 4])> = rt
        .elements()
        .into_iter()
        .filter_map(|e| {
            let k = e.key?;
            let is_sibling_rail = k.starts_with("needs-ask:") || k.starts_with("queue-progress:") || k.starts_with("queue-done:") || k.starts_with("progress-row:");
            is_sibling_rail.then_some((k, e.rect))
        })
        .collect();
    let halt = el(rt, "thread-halt").rect;
    let last_item = rt
        .elements()
        .into_iter()
        .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("item:")))
        .max_by(|a, b| a.rect[1].total_cmp(&b.rect[1]))
        .map(|e| e.rect);
    LayoutSnap { rail, halt, last_item }
}

#[test]
fn diagnostic_card_and_rail_hint_zero_cls_dark_and_light() {
    for dark in [true, false] {
        let mut rt = scene_themed("thread-diagnostic", (1280.0, 800.0), dark);
        let saved_diag = rt.state.view().unwrap().diagnostics.clone();
        rt.update(|s, _| {
            let v = s.view_mut().unwrap();
            let tr = v.transcripts.entry("t-0001".into()).or_default();
            for i in 100..112 {
                tr.push(loom_core::model::TranscriptItem { n: i, ts: 100 + i as i64, body: loom_core::model::Item::Assistant { text: format!("Context line {i} verifying transcript stability under stick_bottom.") } });
            }
            v.diagnostics.clear();
        });
        for _ in 0..6 { rt.frame(1.0 / 60.0); }
        let s_none = rail_and_transcript_rects(&rt);
        assert!(!s_none.rail.is_empty() && s_none.last_item.is_some(), "dark={dark}: expected sibling rail rows & transcript item");

        // Arrival (`None -> Some`): exact x/y of sibling rail rows, halt banner, and bottom transcript stay 0 px CLS.
        rt.update(|s, _| { s.view_mut().unwrap().diagnostics = saved_diag.clone(); });
        for _ in 0..6 { rt.frame(1.0 / 60.0); }
        for k in ["thread-halt", "thread-diagnostic", "thread-diagnostic-patch", "thread-diagnostic-apply", "thread-diagnostic-apply-only", "thread-diagnostic-dismiss", "needs-missing:t-0001"] {
            assert!(has(&rt, k), "dark={dark}: missing expected element {k}");
        }
        let s_arr = rail_and_transcript_rects(&rt);
        assert_eq!(s_none.rail.len(), s_arr.rail.len());
        for ((k, a), (_, b)) in s_none.rail.iter().zip(s_arr.rail.iter()) {
            assert!((a[0] - b[0]).abs() <= 0.5 && (a[1] - b[1]).abs() <= 0.5, "dark={dark}: rail row {k} shifted on arrival: {a:?} -> {b:?}");
        }
        assert!((s_none.halt[0] - s_arr.halt[0]).abs() <= 0.5 && (s_none.halt[1] - s_arr.halt[1]).abs() <= 0.5, "dark={dark}: halt shifted on arrival");
        assert!((s_none.last_item.unwrap()[1] - s_arr.last_item.unwrap()[1]).abs() <= 0.5, "dark={dark}: bottom transcript shifted on arrival");

        let diag_rect = el(&rt, "thread-diagnostic").rect;
        assert!((el(&rt, "needs-missing:t-0001").rect[3] - 18.0).abs() <= 0.5, "dark={dark}: rail hint must stay 18 pt");
        assert!(rt.elements().into_iter().any(|e| (e.rect[2] - 28.0).abs() <= 0.5 && (e.rect[3] - 28.0).abs() <= 0.5 && e.rect[0] >= diag_rect[0] && e.rect[1] >= diag_rect[1] && e.rect[0] + e.rect[2] <= diag_rect[0] + diag_rect[2] && e.rect[1] + e.rect[3] <= diag_rect[1] + diag_rect[3]), "dark={dark}: 28 pt Mix 2 state_tile");

        // Removal (`Some -> None`): hides completely without fake empty card, and exact x/y stays 0 px CLS.
        rt.update(|s, _| { s.view_mut().unwrap().diagnostics.clear(); });
        for _ in 0..6 { rt.frame(1.0 / 60.0); }
        assert!(!has(&rt, "needs-missing:t-0001") && !has(&rt, "thread-diagnostic") && !has(&rt, "thread-diagnostic-empty"));
        let s_rem = rail_and_transcript_rects(&rt);
        for ((k, a), (_, b)) in s_arr.rail.iter().zip(s_rem.rail.iter()) {
            assert!((a[0] - b[0]).abs() <= 0.5 && (a[1] - b[1]).abs() <= 0.5, "dark={dark}: rail row {k} shifted on removal: {a:?} -> {b:?}");
        }
        assert!((s_arr.halt[1] - s_rem.halt[1]).abs() <= 0.5 && (s_arr.last_item.unwrap()[1] - s_rem.last_item.unwrap()[1]).abs() <= 0.5, "dark={dark}: halt/transcript shifted on removal");

        let kit = loom_app::theme::kit(dark);
        assert!(loom_app::theme::contrast(kit.c.text_base, kit.c.layer_01) >= 10.0 && loom_app::theme::contrast(kit.c.text_muted, kit.c.layer_01) >= 4.5 && loom_app::theme::contrast(kit.c.text_base, loom_app::theme::log_well(&kit)) >= 10.0 && loom_app::theme::contrast(loom_app::theme::state_color(&kit, DisplayState::WaitingOnYou), kit.c.layer_01) >= 4.5);
    }
}

#[test]
fn setup_cmd_fixes_show_full_wrapped_command_and_repo_before_apply() {
    use loom_core::diagnostics::{DiagnosticFix, DiagnosticTier, FixTarget, ThreadDiagnostic};
    let mut rt = scene_themed("thread-diagnostic", (1280.0, 800.0), true);
    let long_cmd = "cd packages/frontend && pnpm install --frozen-lockfile && pnpm run codegen:graphql";
    let sec_cmd = "cd services/worker && uv sync --frozen --all-extras";
    rt.update(|s, _| {
        let v = s.view_mut().unwrap();
        v.diagnostics.insert("t-0001".into(), ThreadDiagnostic {
            tid: "t-0001".into(), tier: DiagnosticTier::Ai, elapsed_ms: 410, ai_pending: false, ai_error: None, failure_sig: "Failed|boom|".into(),
            fixes: vec![
                DiagnosticFix {
                    id: "ai-primary".into(), headline: "AI setup fix".into(), explanation: "Missing monorepo install.".into(), target_badge: "Repo · setup_cmd".into(),
                    patch_location: "Project Settings › Repositories › storefront › setup_cmd".into(), patch_preview: format!("+ {long_cmd}"),
                    apply_resume_label: "Add to setup_cmd & Resume".into(), rail_hint: "Missing: pnpm install".into(),
                    target: FixTarget::SetupCmd { repo: "storefront".into(), command: long_cmd.into() },
                },
                DiagnosticFix {
                    id: "ai-secondary".into(), headline: "Secondary worker setup".into(), explanation: "Missing python env.".into(), target_badge: "Repo · setup_cmd".into(),
                    patch_location: "Project Settings › Repositories › storefront › setup_cmd".into(), patch_preview: format!("+ {sec_cmd}"),
                    apply_resume_label: "Add to setup_cmd & Resume".into(), rail_hint: "Missing: uv sync".into(),
                    target: FixTarget::SetupCmd { repo: "storefront".into(), command: sec_cmd.into() },
                },
            ],
        });
    });
    for _ in 0..4 { rt.frame(1.0 / 60.0); }
    let primary_text = text_under(&rt, "thread-diagnostic-patch");
    let secondary_text = text_under(&rt, "thread-diagnostic-secondary");
    assert!(primary_text.contains("storefront") && primary_text.contains(long_cmd), "primary must show full repo & command: {primary_text:?}");
    assert!(secondary_text.contains("storefront") && secondary_text.contains(sec_cmd), "secondary must show full repo & command: {secondary_text:?}");
}

#[test]
fn lasting_principles_settings_overview_and_tooling_notes_dark_and_light() {
    for dark in [true, false] {
        let mut rt = scene_themed("settings-principles", (1280.0, 1600.0), dark);
        for k in ["settings-principles", "settings-principles-budget", "settings-principles-refresh", "settings-principle:design-rules", "settings-principle:threat-model", "settings-principle:product-principles"] {
            assert!(has(&rt, k), "dark={dark}: missing Settings element {k}");
        }
        let (y_instr, y_prin, y_mem) = (el(&rt, "settings-instructions-input").rect[1], el(&rt, "settings-principles").rect[1], el(&rt, "settings-memory").rect[1]);
        assert!(y_instr < y_prin && y_prin < y_mem, "dark={dark}: Principles ({y_prin}) must sit between Instructions ({y_instr}) and Memory ({y_mem})");
        click(&mut rt, "settings-principles-preview-toggle");
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "settings-principles-preview"), "dark={dark}: digest preview opens");

        let mut ov = scene_themed("overview-principles", (1280.0, 800.0), dark);
        assert!(has(&ov, "files-principles:head") && has(&ov, "context-principle:design-rules"), "dark={dark}: pinned Principles in Overview > Files");
        if has(&ov, "files-library:head") {
            assert!(el(&ov, "files-principles:head").rect[1] < el(&ov, "files-library:head").rect[1], "dark={dark}: Principles pinned above Library");
        }
        click(&mut ov, "overview-friction");
        for _ in 0..4 { ov.frame(1.0 / 60.0); }
        assert!(has(&ov, "overview-friction-fix:0"), "dark={dark}: Overview > Tooling notes shows 1-click fix button");
    }
}

#[test]
fn pitfall_fixes_show_full_content_before_apply_in_thread_and_tooling_notes() {
    use loom_core::diagnostics::{DiagnosticFix, DiagnosticTier, FixTarget, ThreadDiagnostic};
    let mut rt = scene_themed("thread-diagnostic", (1280.0, 900.0), true);
    let primary_body = "Worktrees deadlocked on root target/.cargo-lock during parallel cargo test.\nSet a worktree-local CARGO_TARGET_DIR via scripts/env.sh before running tests.";
    let secondary_body = "Never invoke the signer inside unit tests; pass GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1.";
    rt.update(|s, _| {
        let v = s.view_mut().unwrap();
        v.diagnostics.insert("t-0001".into(), ThreadDiagnostic {
            tid: "t-0001".into(), tier: DiagnosticTier::Ai, elapsed_ms: 320, ai_pending: false, ai_error: None, failure_sig: "Failed|lock|".into(),
            fixes: vec![
                DiagnosticFix {
                    id: "ai-pit-1".into(), headline: "AI pitfall primary".into(), explanation: "Parallel build lock.".into(), target_badge: "Memory · pitfalls.md".into(),
                    patch_location: "memory/pitfalls.md · paths: crates/**".into(),
                    patch_preview: "+ ## Isolate CARGO_TARGET_DIR".into(),
                    apply_resume_label: "Save pitfall & Resume".into(), rail_hint: "Missing: CARGO_TARGET_DIR".into(),
                    target: FixTarget::MemoryPitfall {
                        title: "Isolate CARGO_TARGET_DIR".into(),
                        content: primary_body.into(),
                        paths: vec!["crates/**".into()],
                    },
                },
                DiagnosticFix {
                    id: "ai-pit-2".into(), headline: "AI pitfall secondary".into(), explanation: "Test signing dialog.".into(), target_badge: "Memory · pitfalls.md".into(),
                    patch_location: "memory/pitfalls.md".into(),
                    patch_preview: "+ ## Disable test GPG".into(),
                    apply_resume_label: "Save pitfall & Resume".into(), rail_hint: "Missing: GPG pitfall".into(),
                    target: FixTarget::MemoryPitfall {
                        title: "Disable test GPG".into(),
                        content: secondary_body.into(),
                        paths: Vec::new(),
                    },
                },
            ],
        });
    });
    for _ in 0..4 { rt.frame(1.0 / 60.0); }
    let primary_text = text_under(&rt, "thread-diagnostic-patch");
    let secondary_text = text_under(&rt, "thread-diagnostic-secondary");
    assert!(
        primary_text.contains("Worktrees deadlocked on root target/.cargo-lock")
            && primary_text.contains("Set a worktree-local CARGO_TARGET_DIR via scripts/env.sh")
            && primary_text.contains("crates/**"),
        "primary pitfall must show full body & paths before Apply: {primary_text:?}"
    );
    assert!(
        secondary_text.contains(secondary_body),
        "secondary pitfall must show full body before Apply: {secondary_text:?}"
    );

    // Overview › Tooling notes must also preview full pitfall content before Save pitfall.
    let mut ov = scene_themed("overview-principles", (1280.0, 900.0), true);
    let note_body = "Custom local proxy socket refused connection in headless test mode";
    let note_ev = "Connection refused on /var/run/custom-proxy.sock during worker smoke run";
    ov.update(|s, _| {
        let v = s.view_mut().unwrap();
        v.friction = vec![loom_core::model::FrictionEntry {
            ts: 999,
            thread: "t-0001".into(),
            turn: 2,
            what: note_body.into(),
            evidence: note_ev.into(),
        }];
    });
    for _ in 0..4 { ov.frame(1.0 / 60.0); }
    click(&mut ov, "overview-friction");
    for _ in 0..4 { ov.frame(1.0 / 60.0); }
    assert!(has(&ov, "overview-friction-pitfall-preview:0"), "Tooling note pitfall must render full preview");
    let pit_preview = text_under(&ov, "overview-friction-pitfall-preview:0");
    assert!(pit_preview.contains(note_body) && pit_preview.contains(note_ev), "pit_preview={pit_preview:?}");
}

#[test]
fn refused_principle_save_preserves_user_draft_until_confirmed() {
    let mut rt = scene_themed("settings-principles", (1280.0, 2200.0), true);
    click(&mut rt, "settings-principles-new");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "settings-principles-draft"));

    let typed_title = "Product Principles";
    let typed_file = "product.md";
    let typed_body = "- Keep Coordinator calm\n- Never discard unsaved drafts";
    rt.update(|s, _| {
        s.principles_ui.draft_title = rune::TextEdit::new(typed_title);
        s.principles_ui.draft_file = rune::TextEdit::new(typed_file);
        s.principles_ui.draft_body = rune::TextEdit::new(typed_body);
    });
    rt.frame(1.0 / 60.0);
    click(&mut rt, "settings-principles-draft-save");
    rt.frame(1.0 / 60.0);

    // While pending, draft stays open and untouched.
    assert!(rt.state.principles_ui.draft.is_open() && rt.state.principles_ui.draft.is_saving());
    assert_eq!(rt.state.principles_ui.draft_title.text, typed_title);
    assert_eq!(rt.state.principles_ui.draft_file.text, typed_file);
    assert_eq!(rt.state.principles_ui.draft_body.text, typed_body);

    // Refused save from Hub preserves typed draft and renders inline error (Safeguard #18).
    let slug = rt.state.current.clone().unwrap();
    rt.update(|s, _| {
        s.apply(loom_core::hub::UiEvent::PrincipleDocSaved {
            slug: slug.clone(),
            ok: false,
            error: Some("a principle doc named `product.md` already exists".into()),
        });
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.principles_ui.draft.is_open() && !rt.state.principles_ui.draft.is_saving());
    assert_eq!(rt.state.principles_ui.draft_title.text, typed_title);
    assert_eq!(rt.state.principles_ui.draft_file.text, typed_file);
    assert_eq!(rt.state.principles_ui.draft_body.text, typed_body);
    assert!(has(&rt, "settings-principles-draft-error"));
    assert!(text_under(&rt, "settings-principles-draft-error").contains("already exists"));

    // Confirmed save closes and clears the draft.
    rt.update(|s, _| {
        s.apply(loom_core::hub::UiEvent::PrincipleDocSaved { slug, ok: true, error: None });
    });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.principles_ui.draft.is_open() && rt.state.principles_ui.draft_title.text.is_empty() && rt.state.principles_ui.draft_body.text.is_empty());
}

#[test]
fn two_repo_tooling_notes_targets_reporting_threads_repo() {
    let mut ov = scene_themed("overview-principles", (1280.0, 900.0), true);
    let slug = ov.state.current.clone().unwrap();
    ov.update(|s, _| {
        if let Some(p) = s.projects.iter_mut().find(|p| p.slug == slug) {
            p.repos = vec![
                loom_core::model::Repo { name: "api".into(), path: "/nonexistent/api".into(), base: "main".into(), use_worktree: true, setup_cmd: String::new(), teardown_cmd: String::new() },
                loom_core::model::Repo { name: "web".into(), path: "/nonexistent/web".into(), base: "main".into(), use_worktree: true, setup_cmd: String::new(), teardown_cmd: String::new() },
            ];
        }
        let v = s.view_mut().unwrap();
        v.threads.push(loom_core::model::ThreadMeta {
            id: "t-web".into(),
            title: "Web checkout".into(),
            workspace: loom_core::model::Workspace::Worktree { repo: "web".into(), branch: "b".into(), base: "main".into(), base_oid: None },
            ..Default::default()
        });
        v.friction = vec![loom_core::model::FrictionEntry {
            ts: 1000,
            thread: "t-web".into(),
            turn: 1,
            what: "vitest: command not found".into(),
            evidence: "node_modules missing".into(),
        }];
    });
    for _ in 0..4 { ov.frame(1.0 / 60.0); }
    click(&mut ov, "overview-friction");
    for _ in 0..4 { ov.frame(1.0 / 60.0); }
    assert!(has(&ov, "overview-friction-setup-preview:0"), "expected setup_cmd preview for two-repo tooling note");
    let preview = text_under(&ov, "overview-friction-setup-preview:0");
    assert!(preview.contains("Repo: web › setup_cmd") && !preview.contains("Repo: api"), "must target reporting thread's repo `web`: {preview:?}");
}

/// UX Safeguard S3 (Dark & Light): Card B (>= 12/18 pt quoted outbound message, AskEveryTime hides
/// checkbox, Needs you rail) and 0 px CLS folding to a 24 pt expandable receipt + quiet target receipt.
#[test]
fn cross_project_card_b_and_receipt_cls_dark_and_light() {
    use loom_core::model::{Appearance, ProjectQueryStatus};
    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut rt = scene("cross-project-card-b", loom_app::SIZE);
        rt.update(|s, _| if let Some(a) = s.app_settings.as_mut() { a.cfg.appearance = appearance; });
        rt.frame(1.0 / 60.0);
        let tile = el(&rt, "pq:3:tile").rect;
        assert!((tile[2] - 28.0).abs() < 0.5 && (tile[3] - 28.0).abs() < 0.5, "28x28pt state_tile: {tile:?}");
        assert!(has(&rt, "pq:3:send") && has(&rt, "pq:3:cancel") && has(&rt, "pq:3:trust") && has(&rt, "needs-pq:pq-0001") && !has(&rt, "needs-all-clear"));
        assert!(el(&rt, "pq:3:quote-text").rect[3] >= 18.0, "{appearance:?}: quote must sit on >= 18 pt line");
        assert!(!screen_text(&rt).contains("website-launch"), "{appearance:?}: raw slug must never render");
        let (e1_before, e2_before, e3_top_before, composer_before) = (el(&rt, "entry:1").rect, el(&rt, "entry:2").rect, el(&rt, "entry:3").rect[1], el(&rt, "composer").rect);
        rt.update(|s, _| s.view_mut().unwrap().project_queries[0].ask_every_time = true);
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "pq:3:trust"), "{appearance:?}: AskEveryTime must hide Always allow checkbox");
        // Pending -> Running -> Done keeps 0 px shift on preceding conversation entries, entry:3 top edge, and composer.
        rt.update(|s, _| { let q = &mut s.view_mut().unwrap().project_queries[0]; q.status = ProjectQueryStatus::Running; q.started = true; });
        rt.frame(1.0 / 60.0);
        assert_eq!((el(&rt, "entry:1").rect, el(&rt, "entry:2").rect, el(&rt, "entry:3").rect[1], el(&rt, "composer").rect), (e1_before, e2_before, e3_top_before, composer_before), "{appearance:?}: 0 px CLS Pending -> Running");
        rt.update(|s, _| {
            let q = &mut s.view_mut().unwrap().project_queries[0];
            q.status = ProjectQueryStatus::Done;
            q.answer = Some("Tuesday, January 13.".into());
            q.sources = vec!["plan.md".into()];
            q.duration_ms = Some(1_400);
        });
        rt.frame(1.0 / 60.0);
        assert_eq!((el(&rt, "entry:1").rect, el(&rt, "entry:2").rect, el(&rt, "entry:3").rect[1], el(&rt, "composer").rect), (e1_before, e2_before, e3_top_before, composer_before), "{appearance:?}: 0 px CLS Running -> Done");
        assert!(has(&rt, "pq:3:receipt") && !has(&rt, "pq:3:detail") && !has(&rt, "needs-pq:pq-0001") && (el(&rt, "pq:3:receipt").rect[3] - 24.0).abs() <= 4.0);
        click(&mut rt, "pq:3:receipt");
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "pq:3:detail") && text_under(&rt, "pq:3:detail").contains("plan.md"));
        // Safeguard #9: stopped mid-lookup receipt never claims "Did not message".
        rt.update(|s, _| { let q = &mut s.view_mut().unwrap().project_queries[0]; q.status = ProjectQueryStatus::Cancelled; q.started = true; });
        rt.frame(1.0 / 60.0);
        let stopped_txt = text_under(&rt, "pq:3:cancelled");
        assert!(stopped_txt.contains("Stopped mid-lookup") && !stopped_txt.contains("Did not message"), "{stopped_txt}");
    }
}

/// UX Safeguard S1 + Target Receipt + Settings (Dark & Light): zero spinners during lookup (Single
/// Focal Strand + 'Asking Newsletter…'), quiet target 24 pt receipt (zero unread dot), and Settings
/// > Workflow policy + 1-click Revoke with Undo.
#[test]
fn cross_project_inflight_strand_and_settings_undo_dark_and_light() {
    use loom_core::model::{Appearance, CrossProjectPolicy};
    for appearance in [Appearance::Dark, Appearance::Light] {
        let set_theme = |rt: &mut Runtime<UiState>| {
            rt.update(|s, _| if let Some(a) = s.app_settings.as_mut() { a.cfg.appearance = appearance; });
            rt.frame(1.0 / 60.0);
        };
        let mut rt_in = scene("cross-project-inflight", loom_app::SIZE);
        set_theme(&mut rt_in);
        assert!(has(&rt_in, "composer-scope") && has(&rt_in, "pq:3:inflight"));
        assert_eq!(keys(&rt_in, "dot-scope").len(), 1, "{appearance:?}: no second moving Strand bar");
        assert!(keys(&rt_in, "spinner").is_empty() && keys(&rt_in, "dither-field").is_empty());
        assert!(text_under(&rt_in, "coordinator-status").contains("Asking Newsletter…"));
        assert_eq!(screen_text(&rt_in).matches("Asking Newsletter…").count(), 1);

        let mut rt_tgt = scene("cross-project-receipt", loom_app::SIZE);
        set_theme(&mut rt_tgt);
        assert!(!rt_tgt.state.views["newsletter"].attention);
        rt_tgt.update(|s, _| s.current = Some("newsletter".into()));
        rt_tgt.frame(1.0 / 60.0);
        assert!(!rt_tgt.state.coordinator_unread() && has(&rt_tgt, "pq:2:incoming") && !has(&rt_tgt, "pq:2:detail"));
        click(&mut rt_tgt, "pq:2:incoming");
        rt_tgt.frame(1.0 / 60.0);
        assert!(has(&rt_tgt, "pq:2:detail") && text_under(&rt_tgt, "pq:2:detail").contains("no files modified"));

        let mut rt_set = scene("settings-cross-project", loom_app::SIZE);
        set_theme(&mut rt_set);
        assert!(has(&rt_set, "settings-cross-project-policy") && has(&rt_set, "settings-trusted-pair:website-launch:newsletter"));
        rt_set.update(|s, _| s.set_cross_project_policy("newsletter", CrossProjectPolicy::Off));
        rt_set.frame(1.0 / 60.0);
        assert_eq!(rt_set.state.project().unwrap().effective_cross_project_policy(), CrossProjectPolicy::Off);
        assert!(screen_text(&rt_set).contains("hidden from other projects' Coordinators"));
        reveal(&mut rt_set, "settings-trusted-pair-revoke:website-launch:newsletter");
        click(&mut rt_set, "settings-trusted-pair-revoke:website-launch:newsletter");
        rt_set.frame(1.0 / 60.0);
        assert!(!has(&rt_set, "settings-trusted-pair:website-launch:newsletter") && has(&rt_set, "undo"));
        click(&mut rt_set, "undo");
        rt_set.frame(1.0 / 60.0);
        assert!(has(&rt_set, "settings-trusted-pair:website-launch:newsletter"));
    }
}

/// UX Safeguards SG1 & SG2 (Dark & Light): gated cross-project action cards (`spawn_thread` and
/// `open_thread_in_project`) render Mix 2 28x28 pt Waiting Amber tile, single Contrast CTA, Outline
/// Cancel, zero `Always allow` checkbox, 0 px CLS fold to 24 pt receipt, and respect target Off opt-out.
#[test]
fn cross_project_gated_action_cards_dark_and_light() {
    use loom_core::model::{Appearance, CrossProjectPolicy, ProjectQueryAction, ProjectQueryStatus};
    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut rt = scene("cross-project-card-b", loom_app::SIZE);
        rt.update(|s, _| {
            if let Some(a) = s.app_settings.as_mut() { a.cfg.appearance = appearance; }
            let q = &mut s.view_mut().unwrap().project_queries[0];
            q.ask_every_time = true;
            q.action = Some(ProjectQueryAction::SpawnThread { title: "Fix UTM campaign parameter".into(), prompt: "Add utm_campaign=q4-launch to the footer builder.".into(), repo: Some("newsletter-web".into()), kind: Some("code".into()), spawned_tid: None });
        });
        rt.frame(1.0 / 60.0);
        let tile = el(&rt, "pq:3:tile").rect;
        assert!((tile[2] - 28.0).abs() < 0.5 && (tile[3] - 28.0).abs() < 0.5, "{appearance:?}: 28x28 tile");
        assert!(has(&rt, "pq:3:send") && has(&rt, "pq:3:cancel") && !has(&rt, "pq:3:trust"), "{appearance:?}: no Always allow on action cards");
        assert!(el(&rt, "pq:3:quote-text").rect[3] >= 18.0, "{appearance:?}: prompt >= 18 pt line");
        assert!(text_under(&rt, "needs-pq:pq-0001").contains("Start thread in Newsletter?"));
        let (e1_before, e2_before, e3_top_before, composer_before) = (el(&rt, "entry:1").rect, el(&rt, "entry:2").rect, el(&rt, "entry:3").rect[1], el(&rt, "composer").rect);
        // Confirm -> folds to 24 pt Done receipt with 0 px CLS and exposes "Open in Newsletter" inside detail.
        rt.update(|s, _| {
            let q = &mut s.view_mut().unwrap().project_queries[0];
            q.status = ProjectQueryStatus::Done;
            if let Some(ProjectQueryAction::SpawnThread { spawned_tid, .. }) = &mut q.action { *spawned_tid = Some("t-0099".into()); }
        });
        rt.frame(1.0 / 60.0);
        assert_eq!((el(&rt, "entry:1").rect, el(&rt, "entry:2").rect, el(&rt, "entry:3").rect[1], el(&rt, "composer").rect), (e1_before, e2_before, e3_top_before, composer_before), "{appearance:?}: 0 px CLS on confirm");
        assert!(has(&rt, "pq:3:receipt") && (el(&rt, "pq:3:receipt").rect[3] - 24.0).abs() <= 4.0);
        click(&mut rt, "pq:3:receipt");
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "pq:3:open-thread") && text_under(&rt, "pq:3:detail").contains("Fix UTM campaign parameter"));

        // open_thread_in_project: respects target Off opt-out (refuses navigation), navigates when Allowed.
        rt.update(|s, _| {
            let q = &mut s.view_mut().unwrap().project_queries[0];
            q.status = ProjectQueryStatus::Pending;
            q.question = "Paused on bash permission prompt.".into();
            q.action = Some(ProjectQueryAction::OpenThreadInProject { tid: "t-0012".into(), title: "Finalize Q4 launch copy".into() });
            if let Some(p) = s.projects.iter_mut().find(|p| p.slug == "newsletter") { p.cross_project_policy = Some(CrossProjectPolicy::Off); }
        });
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "pq:3:send") && !has(&rt, "pq:3:trust") && text_under(&rt, "pq:3:quote").contains("Finalize Q4 launch copy"));
        click(&mut rt, "pq:3:send");
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.current.as_deref(), Some("website-launch"), "{appearance:?}: Off policy must block navigation");

        // Advisor finding #3: Failed action card renders action-specific copy (never "Could not ask" / "Sent").
        rt.update(|s, _| {
            let qid = {
                let q = &mut s.view_mut().unwrap().project_queries[0];
                q.status = ProjectQueryStatus::Failed;
                q.error = Some("Newsletter is paused. Resume Newsletter to start new threads.".into());
                q.action = Some(ProjectQueryAction::SpawnThread { title: "Fix UTM campaign parameter".into(), prompt: "p".into(), repo: None, kind: Some("research".into()), spawned_tid: None });
                q.id.clone()
            };
            s.project_query_open.insert(qid);
        });
        rt.frame(1.0 / 60.0);
        let fail_row = text_under(&rt, "pq:3:failed");
        let fail_det = text_under(&rt, "pq:3:detail");
        assert!(fail_row.contains("Could not start thread in Newsletter") && !fail_row.contains("Could not ask"), "{fail_row}");
        assert!(fail_det.contains("Thread") && fail_det.contains("Fix UTM campaign parameter") && !fail_det.contains("Sent"), "{fail_det}");
    }
}

/// UX Safeguards S1-S3 (Dark & Light): clickable remote thread title pill (never raw `t-NNNN`,
/// switches project + opens thread in 1 click), per-message Reply affordance quoting into composer
/// and switching the fixed 20 pt target pill to `Reply to Newsletter` with depth=1 read-only hint.
#[test]
fn cross_project_direct_reply_and_remote_thread_pill_dark_and_light() {
    use loom_core::model::Appearance;
    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut rt = scene("cross-project-receipt", loom_app::SIZE);
        rt.update(|s, _| if let Some(a) = s.app_settings.as_mut() { a.cfg.appearance = appearance; });
        rt.frame(1.0 / 60.0);
        // S1: Remote thread title pill renders resolved title, never raw t-0007.
        assert!(has(&rt, "pq:3:thread:0"), "{appearance:?}: expected clickable remote thread pill");
        let pill_txt = text_under(&rt, "pq:3:thread:0");
        assert!(pill_txt.contains("Sync subscriber list") && pill_txt.contains("Newsletter"), "{pill_txt:?}");
        assert!(!screen_text(&rt).contains("t-0007"), "{appearance:?}: raw thread ID must never render");

        // S2: Reply on relayed receipt quotes into composer + switches target pill to Reply to Newsletter.
        let actions_h_before = el(&rt, "composer-actions").rect[3];
        assert!(has(&rt, "pq:3:reply") && has(&rt, "entry:4:reply"));
        click(&mut rt, "pq:3:reply");
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "composer-reply") && has(&rt, "composer-reply-hint"));
        assert!(text_under(&rt, "composer-target").contains("Reply to Newsletter"));
        assert!(text_under(&rt, "composer-reply-hint").contains("depth 1"));
        assert!((el(&rt, "composer-actions").rect[3] - actions_h_before).abs() < 0.5, "{appearance:?}: 0 px footer height shift");
        click(&mut rt, "composer-reply-clear");
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "composer-reply") && text_under(&rt, "composer-target").contains("Coordinator"));

        // Reply on synthesized project_query_done Coordinator message routes to the same target project.
        click(&mut rt, "entry:4:reply");
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.coord_reply.as_ref().and_then(|r| r.target_slug.as_deref()), Some("newsletter"));
        click(&mut rt, "composer-reply-clear");
        rt.frame(1.0 / 60.0);

        // S1: 1-click remote thread title pill switches to Newsletter and opens t-0007.
        click(&mut rt, "pq:3:thread:0");
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.current.as_deref(), Some("newsletter"));
        assert_eq!(rt.state.open_thread.as_deref(), Some("t-0007"));
    }
}

/// Safeguard #4 + Advisor Finding #2: two interleaved cross-project queries (A then B) answered out
/// of order (B first, then an intervening incoming receipt, then A) must route each `project_query_done`
/// Reply strictly to its own query/target project, never leaking A's answer to B; and remote reply
/// submit blocks image attachments without dropping state and includes/clears `conv_notes`.
#[test]
fn cross_project_interleaved_out_of_order_reply_routing_and_submit_guards() {
    use loom_core::model::{ConvBody, ConvEntry, ProjectQueryDirection, ProjectQueryRecord, ProjectQueryStatus};
    let mut rt = scene("cross-project-receipt", loom_app::SIZE);
    let mk = |id: &str, dir: ProjectQueryDirection, to_slug: &str, to_name: &str, synth: Option<u64>| ProjectQueryRecord {
        id: id.into(), direction: dir, status: ProjectQueryStatus::Done,
        from_slug: "website-launch".into(), from_name: "Website launch".into(), from_icon: String::new(),
        to_slug: to_slug.into(), to_name: to_name.into(), to_icon: String::new(),
        question: format!("Q for {to_name}"), answer: Some(format!("A from {to_name}")), error: None,
        sources: Vec::new(), referenced_threads: Vec::new(), reply_to: None, synthesized_entry: synth,
        created_at: 10, finished_at: Some(12), duration_ms: Some(500), total_tokens: None, cost_usd: None,
        trusted: true, ask_every_time: false, started: true, action: None,
    };
    rt.update(|s, _| {
        let v = s.view_mut().unwrap();
        // Asked A (entry 10), then asked B (entry 11); B synthesized first (entry 12),
        // intervening incoming receipt from C (entry 13), then A synthesized second (entry 14).
        v.project_queries = vec![
            mk("pq-a", ProjectQueryDirection::Outgoing, "newsletter", "Newsletter", Some(14)),
            mk("pq-b", ProjectQueryDirection::Outgoing, "design-system", "Design System", Some(12)),
            mk("in-pq-c", ProjectQueryDirection::Incoming, "billing-audit", "Billing audit", None),
        ];
        v.conv = vec![
            ConvEntry { n: 10, ts: 1, body: ConvBody::ProjectQuery { query_id: "pq-a".into(), text: "Asked Newsletter".into() } },
            ConvEntry { n: 11, ts: 2, body: ConvBody::ProjectQuery { query_id: "pq-b".into(), text: "Asked Design System".into() } },
            ConvEntry { n: 12, ts: 3, body: ConvBody::Coordinator { text: "Design System says tokens freeze Thursday.".into(), turn: 2, event: "project_query_done".into(), ui: vec![] } },
            ConvEntry { n: 13, ts: 4, body: ConvBody::ProjectQuery { query_id: "in-pq-c".into(), text: "Billing audit asked".into() } },
            ConvEntry { n: 14, ts: 5, body: ConvBody::Coordinator { text: "Newsletter says send date is Jan 13; coordinate with @t-0001 and @t-9999.".into(), turn: 3, event: "project_query_done".into(), ui: vec![] } },
            ConvEntry { n: 15, ts: 6, body: ConvBody::Coordinator { text: "Unbound legacy project_query_done.".into(), turn: 4, event: "project_query_done".into(), ui: vec![] } },
        ];
    });
    // Replying to entry 14 (A) must target Newsletter (`pq-a`), NOT Design System (`pq-b`) or Billing audit (`in-pq-c`),
    // and expand/scrub local thread IDs in `quote` before display or remote send.
    rt.update(|s, _| s.reply_to_conv_entry(14));
    let ra = rt.state.coord_reply.clone().expect("reply to A");
    assert_eq!((ra.target_slug.as_deref(), ra.reply_to.as_deref()), (Some("newsletter"), Some("pq-a")));
    assert!(ra.quote.contains("Fix pricing table on mobile") && !ra.quote.contains("t-0001") && !ra.quote.contains("t-9999"), "{:?}", ra.quote);
    // Replying to entry 12 (B) must target Design System (`pq-b`).
    rt.update(|s, _| s.reply_to_conv_entry(12));
    let rb = rt.state.coord_reply.clone().expect("reply to B");
    assert_eq!((rb.target_slug.as_deref(), rb.reply_to.as_deref()), (Some("design-system"), Some("pq-b")));
    // Replying to unbound entry 15 must fall back to local Coordinator (never guess a remote target).
    rt.update(|s, _| s.reply_to_conv_entry(15));
    assert_eq!(rt.state.coord_reply.as_ref().and_then(|r| r.target_slug.as_deref()), None);

    // Finding #2: image attachments block remote reply without consuming `coord_reply` or draft.
    rt.update(|s, _| {
        s.reply_to_conv_entry(14);
        s.draft = rune::TextEdit::new("Follow-up with image");
        s.draft_images.push(std::path::PathBuf::from("/tmp/local.png"));
        s.submit(loom_core::hub::SendMode::Steer);
    });
    assert!(rt.state.coord_reply.is_some(), "must keep coord_reply when blocked by image attachment");
    assert_eq!(rt.state.draft.text, "Follow-up with image");
    assert_eq!(rt.state.draft_images.len(), 1);

    // Removing the image and submitting with `conv_notes` clears `conv_notes` and `coord_reply`,
    // and local `@t-NNNN` mentions expand to local thread titles with zero raw IDs.
    let scrubbed = loom_core::coordinator::envelope::scrub_thread_ids(
        &loom_app::view::mention::with_titles(&rt.state.view().unwrap().threads, "Coordinate with @t-0001 and @t-9999"),
        |_| None,
    );
    assert!(scrubbed.contains("Fix pricing table on mobile") && !scrubbed.contains("t-0001") && !scrubbed.contains("t-9999"), "{scrubbed}");
    rt.update(|s, _| {
        s.draft_images.clear();
        s.draft = rune::TextEdit::new("Coordinate with @t-0001 and @t-9999");
        s.conv_notes.push(loom_core::comments::ProseNote { id: 1, quote: "Jan 13".into(), note: "Confirm time zone?".into() });
        s.submit(loom_core::hub::SendMode::Steer);
    });
    assert!(rt.state.coord_reply.is_none());
    assert!(rt.state.conv_notes.is_empty());
    assert!(rt.state.draft.text.is_empty());
}
