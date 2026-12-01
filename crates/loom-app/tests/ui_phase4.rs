//! Phase 4 (design critique fixes) driven tests: the real app, headless. R1: one live
//! permission card and its mirror track one request; an enabled Pick is shown only when the
//! refusal prediction is empty; the fitted strip never cuts a word at 1280 or at 900. R3: the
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
use loom_core::model::ThreadState;
use rune::{App, Env, Runtime};
use serde_json::json;

fn scene(name: &'static str, size: (f32, f32)) -> Runtime<UiState> {
    let mut rt = App::new(loom_app::spec())
        .chrome(loom_app::chrome())
        .init(move || {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == name).unwrap().1)(&mut s);
            s
        })
        .headless_runtime(size, Env::new(false, 2.0));
    rt.frame(0.0);
    for _ in 0..90 {
        rt.frame(1.0 / 60.0);
    }
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    rt
}

fn keys(rt: &Runtime<UiState>, prefix: &str) -> Vec<String> {
    rt.elements().into_iter().filter_map(|e| e.key).filter(|k| k.starts_with(prefix)).collect()
}

#[test]
fn the_mirror_and_the_live_card_track_one_request() {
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

    // First request: a mirror line, no decision buttons outside the thread.
    pump_until(&mut rt, 20.0, "the first mirror", |rt| !keys(rt, "mirror:").is_empty());
    let first = keys(&rt, "mirror:")[0].clone();
    let req1 = first.trim_start_matches("mirror:").to_owned();
    assert!(keys(&rt, "perm:").is_empty() && keys(&rt, "cperm:").is_empty(), "the thread is closed: no live card anywhere");
    assert!(text_under(&rt, &first).contains("Bash wants permission in Fix tests: waiting on your answer in the thread"));

    // The mirror opens the thread: now there is exactly one live card, for the same request.
    click(&mut rt, &first);
    pump_until(&mut rt, 5.0, "the live card", |rt| has(rt, &format!("perm:{req1}:allow")));
    assert_eq!(keys(&rt, "perm:").iter().filter(|k| k.ends_with(":allow")).count(), 1);
    assert!(has(&rt, &first), "the mirror stays while the request is open");
    assert_eq!(screen_text(&rt).matches("Allow once").count(), 1, "Allow once is on screen once");

    // Answer in the thread: card and mirror close in the same update.
    click(&mut rt, &format!("perm:{req1}:allow"));
    pump_until(&mut rt, 5.0, "the card closes", |rt| !has(rt, &format!("perm:{req1}:allow")));
    assert!(!has(&rt, &first), "the mirror closes with the card");

    // A second request: both appear again, for the new request id.
    pump_until(&mut rt, 20.0, "the second request", |rt| keys(rt, "mirror:").iter().any(|k| *k != first));
    // The first mirror may still be on its way out (its exit runs a few frames): take the new one.
    let second = keys(&rt, "mirror:").into_iter().find(|k| *k != first).unwrap();
    let req2 = second.trim_start_matches("mirror:").to_owned();
    assert_ne!(req1, req2);
    pump_until(&mut rt, 5.0, "the second live card", |rt| has(rt, &format!("perm:{req2}:allow")));
    pump_until(&mut rt, 5.0, "one mirror line, the second request's", |rt| keys(rt, "mirror:") == [second.clone()]);
    click(&mut rt, &format!("perm:{req2}:deny"));
    pump_until(&mut rt, 5.0, "both gone", |rt| keys(rt, "mirror:").is_empty() && !has(rt, &format!("perm:{req2}:allow")));
    pump_until(&mut rt, 20.0, "the thread settles", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state != ThreadState::WaitingOnYou));
    loom_app::bridge::shutdown(&mut rt.state);
}

/// Every Pick on the compare page: enabled exactly when the one prediction says it would go
/// through, and a reason line exactly when it is disabled.
fn picks_follow_the_prediction(rt: &Runtime<UiState>) -> usize {
    let v = rt.state.view().unwrap();
    let gid = rt.state.compare.clone().unwrap();
    let blocking = loom_core::todos::blockers(&v.todos).len();
    let els = rt.elements();
    let mut checked = 0;
    for c in &v.candidates[&gid] {
        let key = format!("compare-card:{}:pick", c.tid);
        let Some(pick) = els.iter().find(|e| e.key.as_deref() == Some(key.as_str())) else { continue };
        let state = v.threads.iter().find(|t| t.id == c.tid).map_or(c.state, |t| t.state);
        let refusal = loom_core::fanout::pick_refusal(c, state, blocking);
        let note = els.iter().find(|e| e.key.as_deref() == Some(format!("compare-card:{}:merge-note", c.tid).as_str()));
        assert_eq!(pick.focusable, refusal.is_none(), "{}: enabled Pick only when the prediction is None ({refusal:?})", c.tid);
        assert_eq!(note.is_some(), refusal.is_some(), "{}: a reason line exactly when refused", c.tid);
        if let Some(why) = &refusal {
            let shown = text_under(rt, &format!("compare-card:{}:merge-note", c.tid));
            assert_eq!(&shown, why, "the line says the prediction");
            // Directly above the button, inside the same group.
            assert!(inside(rt, &format!("compare-card:{}:actions", c.tid), &format!("compare-card:{}:merge-note", c.tid)));
            assert!(note.unwrap().rect[1] + note.unwrap().rect[3] <= pick.rect[1] + 0.5);
        }
        checked += 1;
    }
    checked
}

#[test]
fn an_enabled_pick_is_only_ever_shown_when_the_prediction_is_none() {
    let mut rt = scene("compare", loom_app::SIZE);
    assert_eq!(picks_follow_the_prediction(&rt), 3);
    let enabled = |rt: &Runtime<UiState>| rt.elements().into_iter().filter(|e| e.key.as_deref().is_some_and(|k| k.ends_with(":pick")) && e.focusable).count();
    assert_eq!(enabled(&rt), 1, "only the finished, clean attempt");

    // Every change that moves the prediction moves the button with it.
    rt.update(|s, _| {
        let v = s.view_mut().unwrap();
        v.candidates.get_mut("f-001").unwrap()[2].dirty = false;
        v.candidates.get_mut("f-001").unwrap()[2].merge_note = None;
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(picks_follow_the_prediction(&rt), 3);
    assert_eq!(enabled(&rt), 2, "committed: attempt 3 can be picked");
    rt.update(|s, _| s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0007").unwrap().state = ThreadState::Working);
    rt.frame(1.0 / 60.0);
    assert_eq!(picks_follow_the_prediction(&rt), 3);
    assert_eq!(enabled(&rt), 1, "attempt 1 working again");

    // Two blocking todos refuse every pick, and say so.
    let rt = scene("compare-todos", loom_app::SIZE);
    assert_eq!(picks_follow_the_prediction(&rt), 3);
    assert_eq!(enabled(&rt), 0);
    assert_eq!(text_under(&rt, "compare-card:t-0007:merge-note"), "2 blocking todos unchecked");
}

#[test]
fn compare_cards_size_to_their_content() {
    let rt = scene("compare", loom_app::SIZE);
    let els = rt.elements();
    for tid in ["t-0007", "t-0008", "t-0009"] {
        let key = format!("compare-card:{tid}");
        let card = els.iter().find(|e| e.key.as_deref() == Some(key.as_str())).unwrap();
        let path = card.path.clone();
        let bottom = els.iter().filter(|e| e.path.starts_with(&format!("{path}/")) && e.rect[3] > 0.0).map(|e| e.rect[1] + e.rect[3]).fold(card.rect[1], f32::max);
        let content = bottom - card.rect[1];
        assert!(card.rect[3] <= content * 1.4, "{tid}: card {} tall for {content} of content", card.rect[3]);
        assert!(text_under(&rt, &format!("{key}:diff-summary")).contains("changed"), "{tid}: the one-line diff summary");
    }
}

#[test]
fn the_fitted_strip_never_cuts_a_word_at_either_width() {
    for size in [loom_app::SIZE, (900.0, 600.0)] {
        let rt = scene("strip-crowded", size);
        let els = rt.elements();
        let line = els.iter().find(|e| e.key.as_deref() == Some("strip-line")).unwrap();
        let path = line.path.clone();
        let under: Vec<_> = els.iter().filter(|e| e.path.starts_with(&format!("{path}/"))).collect();
        let texts: Vec<_> = under.iter().filter(|e| e.text.is_some()).collect();
        assert!(!texts.is_empty());
        for t in &texts {
            assert!(!t.text_cut, "{size:?}: strip text cut: {:?}", t.text);
            // Clear of the right-edge fade (28 pt): the fade is the last resort, never used here.
            assert!(t.rect[0] + t.rect[2] <= line.rect[0] + line.rect[2] - 28.0 + 0.5, "{size:?}: {:?} reaches under the fade", t.text);
        }
        assert!(has(&rt, "strip-waiting"), "{size:?}: the waiting segment never drops");
        let shown = keys(&rt, "strip-chip:").len() + usize::from(has(&rt, "strip-coordinator")) + 1;
        let more = text_under(&rt, "strip-more");
        let dropped: usize = more.trim_start_matches('+').split(' ').next().and_then(|n| n.parse().ok()).unwrap_or(0);
        assert_eq!(shown + dropped, 7, "{size:?}: every segment is shown or counted ({more:?})");
        if size.0 < 1000.0 {
            assert!(dropped > 0 && more.ends_with("more"), "{size:?}: +N more at 900");
        }
    }
}

// ---- R2: text integrity ------------------------------------------------------------------

fn el(rt: &Runtime<UiState>, key: &str) -> rune::ElementInfo {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key) && !e.exiting).unwrap_or_else(|| panic!("no element {key}"))
}

/// The content byte drawn at a point just inside the text's left and right edges.
fn ends(rt: &Runtime<UiState>, key: &str) -> (usize, usize) {
    let e = el(rt, key);
    let [x, y, w, h] = e.rect;
    let (l, r) = (x + e.inset[0], x + w - e.inset[2]);
    let mid = y + h / 2.0;
    (rt.text_offset_at(key, l + 1.0, mid).unwrap(), rt.text_offset_at(key, r - 1.0, mid).unwrap())
}

#[test]
fn middle_mode_keeps_the_head_and_the_tail() {
    use loom_app::scenes::phase4::{DEEP_FILE, LONG_BRANCH};
    let rt = scene("long-values", loom_app::SIZE);
    // The header's branch: cut, the whole value as tooltip, and what is drawn starts at the
    // value's first byte and ends at its last.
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
    // The id and the model never shrink.
    for key in ["thread-meta-id", "thread-meta-model"] {
        assert!(!el(&rt, key).text_cut, "{key} is never cut");
    }
    assert_eq!(text_under(&rt, "thread-meta-id"), "t-0001");
    assert_eq!(text_under(&rt, "thread-meta-model"), "opus");
    // A path outside every root: the home folder is "~", and the file name survives the cut.
    let outside = el(&rt, "item:10:detail");
    assert!(outside.text.as_deref().unwrap().starts_with("~/Library/Application Support/"));
    let (_, tail) = ends(&rt, "item:10:detail");
    assert!(tail + 2 >= outside.text.unwrap().len(), "conversion-2026.csv stays readable");
}

#[test]
fn end_mode_has_the_full_text_in_its_tooltip() {
    use loom_app::scenes::phase4::LONG_DESCRIPTION;
    let rt = scene("long-values", loom_app::SIZE);
    let els = rt.elements();
    let desc = els.iter().find(|e| e.text.as_deref() == Some(LONG_DESCRIPTION)).expect("the long prompt description");
    assert!(desc.text_cut, "the description does not fit its picker row");
    assert_eq!(desc.help.as_deref(), Some(LONG_DESCRIPTION), "end mode: the whole description is the tooltip");
    // Cut at the end: the drawn text starts at the start and stops short of the end.
    let [x, y, w, h] = desc.rect;
    // Read just left of the ellipsis (about one em wide): the byte drawn there is short of the end.
    let em = desc.text_style.as_ref().unwrap().size;
    let tail = rt.text_offset_at(&desc.path, x + w - desc.inset[2] - 1.5 * em, y + h / 2.0).unwrap();
    assert!(tail < LONG_DESCRIPTION.len() - 10, "the end is what is cut ({tail})");
    // A preview that fits carries no tooltip.
    let short = els.iter().find(|e| e.text.as_deref() == Some("The cart suite with the right timezone")).unwrap();
    assert!(!short.text_cut && short.help.is_none(), "no tooltip on a value that fits");
}

#[test]
fn wrap_mode_occupies_two_lines() {
    use loom_app::scenes::phase4::LONG_TITLE;
    let mut rt = scene("long-values", loom_app::SIZE);
    let lines = |rt: &Runtime<UiState>| {
        let t = el(rt, "thread-title");
        (t.rect[3] / t.text_style.as_ref().unwrap().line_height).round() as usize
    };
    // The 90-character title wraps to two lines in the thread header and fits there whole.
    assert_eq!(el(&rt, "thread-title").text.as_deref(), Some(LONG_TITLE));
    assert_eq!(lines(&rt), 2, "the long title takes two lines");
    // Longer still: two lines, then the ellipsis, with the whole title as tooltip.
    let longer = format!("{LONG_TITLE}, and the second rounding bug that shows up only in the Swiss franc price table");
    rt.update(|s, _| s.view_mut().unwrap().threads[0].title = longer.clone());
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(lines(&rt), 2, "never more than two lines");
    let t = el(&rt, "thread-title");
    assert!(t.text_cut, "past two lines it is cut");
    assert_eq!(t.help.as_deref(), Some(longer.as_str()));
    // A short title: one line, no tooltip.
    rt.update(|s, _| s.view_mut().unwrap().threads[0].title = "Fix tests".into());
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(lines(&rt), 1);
    assert!(el(&rt, "thread-title").help.is_none());
}

#[test]
fn context_chips_cut_the_path_and_never_the_remove_control() {
    let short = scene("new-project", loom_app::SIZE);
    let remove_w = el(&short, "np-repo:0-remove").rect[2];
    let rt = scene("long-values-dialog", loom_app::SIZE);
    for chip in ["np-repo:0", "np-file:0", "np-file:1"] {
        let c = el(&rt, chip);
        let path = el(&rt, &format!("{chip}:path"));
        let remove = el(&rt, &format!("{chip}-remove"));
        assert!(c.rect[2] <= loom_app::view::new_project::CHIP_MAX + 0.5, "{chip}: at most the chip's max width");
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

/// Generated counts: 0, 1, 2 and 100 of a thing, through every counted phrase on screen.
#[test]
fn counted_phrases_read_right_at_0_1_2_and_100() {
    let mut rt = scene("overview-groups", loom_app::SIZE);
    let template = rt.state.thread("t-0003").unwrap().clone();
    assert_eq!(template.state, ThreadState::WaitingOnYou);
    for n in [0usize, 1, 2, 100] {
        let template = template.clone();
        rt.update(move |s, _| {
            let v = s.view_mut().unwrap();
            v.threads.retain(|t| !matches!(t.state, ThreadState::WaitingOnYou | ThreadState::Working | ThreadState::Queued));
            for i in 0..n {
                let mut t = template.clone();
                t.id = format!("t-9{i:03}");
                t.title = format!("Waiting thread {i}");
                v.threads.push(t);
                let mut w = template.clone();
                w.id = format!("t-8{i:03}");
                w.title = format!("Working thread {i}");
                w.state = ThreadState::Working;
                w.reason.clear();
                w.origin = "coordinator".into();
                v.threads.push(w);
            }
            v.activity.clear();
            v.busy = false;
            v.outcome = None;
        });
        // Let a group that left at 0 finish leaving and come back as a fresh element.
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        rt.settle_all();
        rt.frame(1.0 / 60.0);
        let words = |n: usize, one: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") };
        if n == 0 {
            assert!(!has(&rt, "group:waiting_on_you"), "an empty group is hidden");
        } else {
            // The header: the label and the count are separate elements; it reads as words.
            assert_eq!(text_under(&rt, "group:waiting_on_you:label"), "Waiting on you");
            assert_eq!(text_under(&rt, "group:waiting_on_you:count"), n.to_string());
            assert_eq!(el(&rt, "group:waiting_on_you").label.as_deref(), Some(format!("Waiting on you, {}", words(n, "thread")).as_str()));
            assert_eq!(el(&rt, "group:working:head").label.as_deref(), Some(format!("Working, {}", words(n, "thread")).as_str()));
        }
        // The strip: the waiting count and the coordinator's "waiting on n threads".
        let strip = el(&rt, "strip").label.unwrap_or_default();
        if n == 0 {
            assert!(!strip.contains("waiting on you") && !strip.contains("Coordinator is waiting"), "{strip}");
        } else {
            assert!(strip.contains(&format!("{n} waiting on you: question in Waiting thread 0")), "{n}: {strip}");
            assert!(strip.contains(&format!("Coordinator is waiting on {}", words(n, "thread"))), "{n}: {strip}");
        }
    }

    // The checkpoint "files changed" pill.
    let mut rt = scene("thread-checkpoints", loom_app::SIZE);
    for (n, want) in [(0u32, "0 files changed"), (1, "1 file changed"), (2, "2 files changed"), (100, "100 files changed")] {
        rt.update(move |s, _| s.view_mut().unwrap().checkpoints.get_mut("t-0001").unwrap().items[1].files_changed = n);
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(text_under(&rt, "checkpoint:2:changed"), want);
    }
}

// ---- R3: say it once ----

fn strip(rt: &Runtime<UiState>) -> String {
    text_under(rt, "strip")
}

#[test]
fn the_thinking_sentence_is_said_once_and_the_card_is_a_dispatch_record() {
    let mut rule = coord("tests", "Started **Fix tests**.", json!([{"type": "start_thread", "title": "Fix tests", "prompt": "Pin the clock and make the total test pass", "repo": "demo", "kind": "code"}]));
    // The coordinator thinks for a while before anything streams.
    rule["delay_ms"] = json!(2500);
    let rules = json!([
        rule,
        quiet_reports(),
        {"when": {"role": "thread", "contains": "Pin the clock"}, "delay_ms": 2500, "script": [{"report": {"status": "done", "summary": "Pinned it"}}]},
    ]);
    let f = Fake::new("r3-once", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    let goal_before = text_under(&rt, "project:demo:goal");
    send_message(&mut rt, "The tests need fixing");

    // Thinking: the strip says it, and nothing else does.
    pump_until(&mut rt, 10.0, "coordinator thinking in the strip", |rt| strip(rt).contains("Coordinator is thinking…"));
    assert_eq!(screen_text(&rt).matches("Coordinator is thinking").count(), 1, "the sentence is on screen once");
    assert!(!has(&rt, "conv-stream"), "nothing has streamed: the conversation adds nothing");
    assert!(keys(&rt, "dither-field").is_empty(), "no second dither field (the strip's is strip-field)");
    assert!(has(&rt, "strip-field"));
    assert_eq!(text_under(&rt, "project:demo:goal"), goal_before, "the sidebar row keeps its second line");
    assert!(!inside(&rt, "project:demo", "status-mark"), "no busy mark on the row");

    // The card lands: title, id and what was asked; no state, while the rail has it.
    pump_until(&mut rt, 20.0, "the thread card", |rt| has(rt, "thread-card:t-0001"));
    pump_until(&mut rt, 10.0, "the thread working", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state == ThreadState::Working));
    rt.update(|s, _| s.inspector.set_open(true));
    pump_until(&mut rt, 5.0, "the rail row", |rt| has(rt, "thread:t-0001"));
    let card = text_under(&rt, "thread-card:t-0001");
    assert!(card.contains("Fix tests") && card.contains("t-0001"), "{card}");
    assert_eq!(text_under(&rt, "thread-card:t-0001:asked"), "Pin the clock and make the total test pass");
    for state in ["Working", "Queued", "Ready for review", "Waiting on you", "Parked on limit", "Merging", "Done", "Idle"] {
        assert!(!card.contains(state), "the card shows no state ({state}): {card}");
    }
    assert!(!card.contains("loom/"), "no branch line: {card}");
    let rail = el(&rt, "thread:t-0001");
    assert!(rail.label.as_deref().is_some_and(|l| l.ends_with("Working")), "the rail carries the live state: {:?}", rail.label);
    // The sidebar never says what is busy.
    let side = text_under(&rt, "project:demo");
    assert!(!side.contains("working") && !side.contains("thinking"), "{side}");

    // One press still opens the thread.
    click(&mut rt, "thread-card:t-0001");
    pump_until(&mut rt, 5.0, "the thread opens", |rt| rt.state.open_thread.as_deref() == Some("t-0001"));
    pump_until(&mut rt, 20.0, "the thread settles", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state != ThreadState::Working));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn the_sidebar_goal_wraps_to_two_lines_in_rows_of_one_height() {
    use loom_app::scenes::phase4::LONG_GOAL;
    let mut rt = scene("say-once", loom_app::SIZE);
    let lines = |rt: &Runtime<UiState>, key: &str| {
        let t = el(rt, key);
        (t.rect[3] / t.text_style.as_ref().unwrap().line_height).round() as usize
    };
    // The long goal: two lines, cut at the end of the second, the whole goal as tooltip.
    let g = el(&rt, "project:search-ranking:goal");
    assert_eq!(g.text.as_deref(), Some(LONG_GOAL));
    assert_eq!(lines(&rt, "project:search-ranking:goal"), 2);
    assert!(g.text_cut, "the long goal is cut past two lines");
    assert_eq!(g.help.as_deref(), Some(LONG_GOAL));
    // A goal that fits has no tooltip; a project without a goal says how many threads are open.
    assert!(el(&rt, "project:design-system:goal").help.is_none());
    assert_eq!(text_under(&rt, "project:billing-audit:goal"), "1 open thread");
    // Paused is a word beside the name; the goal stays.
    assert_eq!(text_under(&rt, "project:design-system:paused"), "Paused");
    assert_eq!(text_under(&rt, "project:design-system:goal"), "Tokens, type scale and the button family.");
    // The coordinator is busy in the open project: the row still shows its goal.
    assert!(text_under(&rt, "project:checkout-redesign:goal").starts_with("Ship the new checkout flow"));
    // Every project row has the same height.
    let heights: Vec<f32> = rt.elements().into_iter().filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("project:") && k.matches(':').count() == 1)).map(|e| e.rect[3]).collect();
    assert_eq!(heights.len(), 4);
    assert!(heights.iter().all(|h| (*h - heights[0]).abs() < 0.5), "{heights:?}");
    // The row is a list item with the kit row's name and description, and a press selects it.
    let row = el(&rt, "project:search-ranking");
    assert_eq!(row.role, "listitem");
    assert_eq!(row.label.as_deref(), Some(format!("Search ranking, {LONG_GOAL}").as_str()));
    assert_eq!(el(&rt, "project:design-system").description.as_deref(), Some("Paused"));
    click(&mut rt, "project:billing-audit");
    pump_until(&mut rt, 5.0, "selected", |rt| rt.state.current.as_deref() == Some("billing-audit"));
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
        {"when": {"role": "thread", "contains": "do the long job"}, "script": [{"text": "Starting.", "delay_ms": 5}, {"tool": "Bash", "input": {"command": "sleep 3"}, "run_ms": 3000, "result": "ok"}, {"report": {"status": "done", "summary": "Long job done"}}]},
        {"when": {"role": "coordinator", "event_contains": "slow question"}, "delay_ms": 6000, "envelope": {"say": "Slow answer.", "actions": []}},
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
    assert!(!rt.state.view().unwrap().conv.iter().any(|e| e.text == "held one"), "queued, not in the conversation yet");
    // Stop ends the turn; the queued message goes next and the label is Send again.
    click(&mut rt, "composer-stop");
    pump_until(&mut rt, 15.0, "the held message answered", |rt| screen_text(rt).contains("Held answer."));
    pump_until(&mut rt, 10.0, "Send again", |rt| !rt.state.view().unwrap().busy && send_control(rt, "composer-send").0 == "Send");
    pump_until(&mut rt, 5.0, "Stop gone", |rt| !has(rt, "composer-stop"));

    // The thread composer: "Send" idle, "Steer" mid-turn, never a hint paragraph or an inline label.
    send_message(&mut rt, "A long job please");
    pump_until(&mut rt, 20.0, "the thread card", |rt| has(rt, "thread-card:t-0001"));
    click(&mut rt, "thread-card:t-0001");
    pump_until(&mut rt, 20.0, "Steer while the turn runs", |rt| has(rt, "thread-composer-send") && send_control(rt, "thread-composer-send").0 == "Steer");
    assert_eq!(send_control(&rt, "thread-composer-send").1, "Enter steers the running turn · Cmd+Enter stops it and sends · Option+Enter queues for after");
    assert!(!has(&rt, "thread-composer-hint") && !screen_text(&rt).contains("Goes straight to this thread"));
    pump_until(&mut rt, 20.0, "Send once idle", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state != ThreadState::Working) && send_control(rt, "thread-composer-send").0 == "Send");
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
    // "Revert both" is in the warning colour, the others are not.
    let both = el(&rt, "checkpoint:3:both:label");
    let files = rt.elements().into_iter().find(|e| e.path.contains("/checkpoint:3:files/") && e.text.as_deref() == Some("Revert files")).unwrap();
    assert_ne!(both.text_color, files.text_color);
    let warn = loom_app::theme::kit(false).c.warning.icon;
    assert_eq!(both.text_color, Some(warn));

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
fn the_picker_is_attached_to_the_composer_that_summoned_it() {
    let gap = loom_app::view::prompts::GAP;
    for (size, composer, button) in [((900.0, 600.0), "composer", "composer-library"), ((900.0, 600.0), "thread-composer", "thread-composer-library"), ((1280.0, 800.0), "composer", "composer-library"), ((1280.0, 800.0), "thread-composer", "thread-composer-library")] {
        let mut rt = scene("composer-idle", size);
        click(&mut rt, button);
        frames(&mut rt, 2);
        let p = el(&rt, "picker");
        assert!(p.opacity < 0.99, "button-opened: the appear motion ({composer} at {size:?})");
        frames(&mut rt, 40);
        let (p, c) = (el(&rt, "picker").rect, el(&rt, composer).rect);
        assert!(((p[1] + p[3] + gap) - c[1]).abs() < 1.0, "its bottom edge meets the composer's top: {p:?} {c:?}");
        assert!((p[0] - c[0]).abs() < 1.0 && (p[2] - c[2]).abs() < 1.0, "the composer's horizontal extent, never wider: {p:?} {c:?}");
        assert!(p[0] + p[2] <= size.0, "inside the window");
    }
    // Opened from the keyboard: the same place, and no entrance at all.
    let mut rt = scene("composer-idle", (900.0, 600.0));
    click(&mut rt, "composer-input");
    rt.key(rune::KeyEvent { key: rune::Key::Command('p'), mods: rune::Mods { cmd: true, ..rune::Mods::default() } });
    rt.frame(1.0 / 60.0);
    assert!(el(&rt, "picker").opacity > 0.99, "keyboard-opened is instant");
    let (p, c) = (el(&rt, "picker").rect, el(&rt, "composer").rect);
    assert!(((p[1] + p[3] + gap) - c[1]).abs() < 1.0 && (p[2] - c[2]).abs() < 1.0, "{p:?} {c:?}");
}

#[test]
fn icon_only_controls_show_their_label_after_a_short_delay_then_at_once() {
    let mut rt = scene("composer-idle", (1280.0, 800.0));
    let (x, y) = centre(&rt, "settings-open");
    rt.pointer_move(x, y);
    frames(&mut rt, 6);
    assert!(rt.help_tooltip().is_none(), "not at once: a short delay first");
    frames(&mut rt, 40);
    assert_eq!(rt.help_tooltip().map(|(t, _)| t.to_owned()).as_deref(), Some("Project settings"));
    // The next icon along the toolbar: its label at once, no second wait.
    let (x, y) = centre(&rt, "overview-toggle");
    rt.pointer_move(x, y);
    frames(&mut rt, 3);
    assert_eq!(rt.help_tooltip().map(|(t, _)| t.to_owned()).as_deref(), Some("Hide overview"));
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
    // No Save or Discard anywhere on the page.
    assert!(keys(&rt, "settings-").iter().all(|k| !k.contains("save") && !k.contains("discard")), "{:?}", keys(&rt, "settings-"));

    // Edit the name, leave the field: the hub stores it and "Saved" shows beside it.
    click(&mut rt, "settings-name");
    type_text(&mut rt, " v2");
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert!(!has(&rt, "settings-saved:settings-name"), "nothing is saved while typing");
    assert!(!project_json(&f).contains("Demo v2"));
    rt.update(|_, tx| tx.blur());
    pump_until(&mut rt, 5.0, "the hub has the name", |rt| rt.state.project().is_some_and(|p| p.name == "Demo v2") && project_json(&f).contains("\"Demo v2\""));
    pump_until(&mut rt, 2.0, "Saved beside the field", |rt| has(rt, "settings-saved:settings-name"));
    assert_eq!(text_under(&rt, "settings-saved:settings-name"), "Saved");
    // It goes after a moment.
    pump_until(&mut rt, 5.0, "the mark goes", |rt| !has(rt, "settings-saved:settings-name"));

    // Escape in the field puts back the saved value and stays on the page; the hub is untouched.
    click(&mut rt, "settings-name");
    type_text(&mut rt, " draft");
    pump_until(&mut rt, 2.0, "typed", |rt| rt.state.name_edit.text == "Demo v2 draft");
    esc(&mut rt);
    pump_until(&mut rt, 2.0, "restored", |rt| rt.state.name_edit.text == "Demo v2");
    assert_eq!(rt.state.screen, Screen::Settings, "Escape with something to restore stays on the page");
    rt.update(|_, tx| tx.blur());
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
    assert!(project_json(&f).contains("\"Demo v2\"") && !project_json(&f).contains("draft"));

    // Enter commits a one-line field.
    click(&mut rt, "settings-name");
    type_text(&mut rt, "!");
    enter(&mut rt);
    pump_until(&mut rt, 5.0, "Enter saved it", |rt| rt.state.project().is_some_and(|p| p.name == "Demo v2!"));
    pump_until(&mut rt, 2.0, "Saved", |rt| has(rt, "settings-saved:settings-name"));

    // A switch applies at once and says so.
    reveal(&mut rt, "settings-go-ahead");
    click(&mut rt, "settings-go-ahead");
    pump_until(&mut rt, 5.0, "the switch applied", |rt| rt.state.project().is_some_and(|p| p.require_go_ahead));
    pump_until(&mut rt, 2.0, "Saved beside the switch", |rt| has(rt, "settings-saved:settings-go-ahead"));

    // Leaving the page with a half-typed goal still saves it (a removed field gets no blur).
    reveal(&mut rt, "settings-goal");
    click(&mut rt, "settings-goal");
    type_text(&mut rt, "Ship it");
    click(&mut rt, "settings-back");
    pump_until(&mut rt, 5.0, "back on the main screen", |rt| rt.state.screen == Screen::Main);
    pump_until(&mut rt, 5.0, "the goal saved", |rt| rt.state.project().is_some_and(|p| p.goal.ends_with("Ship it")));

    // With nothing to restore, Escape does what it did before: the field lets go of focus
    // (the kit's own handling), and the next Escape leaves the page.
    click(&mut rt, "settings-open");
    pump_until(&mut rt, 5.0, "settings again", |rt| rt.state.screen == Screen::Settings && has(rt, "settings-name"));
    click(&mut rt, "settings-name");
    esc(&mut rt);
    for _ in 0..5 {
        rt.frame(1.0 / 60.0);
    }
    if rt.state.screen == Screen::Settings {
        esc(&mut rt);
    }
    pump_until(&mut rt, 2.0, "Escape went back", |rt| rt.state.screen == Screen::Main);
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn the_overview_groups_by_the_seven_display_states() {
    let rt = scene("overview-states", (1280.0, 1100.0));
    let groups: Vec<String> = keys(&rt, "group:").into_iter().filter(|k| k.matches(':').count() == 1).collect();
    assert_eq!(groups, ["group:waiting_on_you", "group:ready_for_review", "group:parked_on_limit", "group:working", "group:queued", "group:merging", "group:done"]);
    let labels: Vec<String> = groups.iter().map(|g| text_under(&rt, &format!("{g}:label"))).collect();
    assert_eq!(labels, ["Waiting on you", "Ready for review", "Parked on limit", "Working", "Queued", "Merging", "Done"]);
    // The parked thread has its own group, not Waiting on you; idle and resolved both read Done.
    assert!(inside(&rt, "group:parked_on_limit", "thread:t-0008") && !inside(&rt, "group:waiting_on_you", "thread:t-0008"));
    assert!(inside(&rt, "group:done", "thread:t-0005") && inside(&rt, "group:done", "thread:t-0006"));
    assert!(inside(&rt, "group:merging", "thread:t-0007"));
    let screen = screen_text(&rt);
    for word in ["Landing", "Idle", "Resolved"] {
        assert!(!screen.contains(word), "{word} on screen");
    }
    // What counts as waiting on you is unchanged: the strip still counts the park with the question.
    assert!(text_under(&rt, "strip").contains("2 waiting on you"), "{}", text_under(&rt, "strip"));
}

// ---- R6: space and navigation ----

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
    let mut rt = rune::Runtime::new(St { src: text, words, width }, view, (width + 40.0, 800.0), Env::new(false, 2.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let els = rt.elements();
    let y = |i: usize| els.iter().find(|e| e.key.as_deref() == Some(format!("w{i}").as_str())).map(|e| e.rect[1]).unwrap_or_else(|| panic!("no mark for word {i}"));
    let mut lines: Vec<usize> = Vec::new();
    let mut last = f32::NEG_INFINITY;
    for i in 0..n {
        let wy = y(i);
        if wy > last + 1.0 {
            lines.push(lens[i]);
            last = wy;
        } else {
            *lines.last_mut().unwrap() += 1 + lens[i];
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
    assert!(wide.len() >= 2 && wide.iter().all(|&n| n >= 45), "{wide:?} characters per line at 1280");
    // Narrowed by hand as far as it goes: still about 45.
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
    assert!(mean >= 44.0 && narrow.iter().all(|&n| n >= 40), "{narrow:?} characters per line at the minimum");
    // Before R6 the panel opened at 380 points.
    rt.update(|s, _| s.inspector.set_width(380.0));
    frames(&mut rt, 60);
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    eprintln!("before R6 (380 pt panel): characters per full line {:?}", chars_per_line(KNOWN, prose_width(&rt, "item:5")));
}

#[test]
fn the_coordinator_yields_before_the_thread_panel() {
    let rt = scene("thread-open", (1000.0, 700.0));
    let (main, rail) = (el(&rt, "main-pane").rect[2], el(&rt, "inspector-pane").rect[2]);
    assert_eq!(main.round(), loom_app::rail::MAIN_MIN, "the coordinator gives way first, to its minimum");
    assert!(rail >= loom_app::rail::RAIL.1 && rail < loom_app::rail::RAIL.0, "then the panel: {rail}");
    let rt = scene("thread-open", (900.0, 560.0));
    let (side, main, rail) = (el(&rt, "sidebar-pane").rect[2], el(&rt, "main-pane").rect[2], el(&rt, "inspector-pane").rect[2]);
    assert_eq!(rail, loom_app::rail::RAIL.1, "at the minimum window the panel is at its minimum");
    assert_eq!(main.round(), loom_app::rail::MAIN_MIN);
    assert!(side < loom_app::rail::SIDEBAR.0 && side >= loom_app::rail::SIDEBAR.1, "the sidebar gives the rest: {side}");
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
    for name in ["conversation", "thread-open", "overview-groups", "permission", "composer-midturn", "context", "scheduled", "long-values", "code-wrap", "rail-empty", "rail-empty-opened", "compare", "review", "settings-general", "strip-crowded"] {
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
    pump_until(&mut rt, 10.0, "the rail hidden", |rt| rt.state.view().is_some_and(|v| v.threads_loaded) && !rt.state.inspector.is_open() && rail_width(rt) < 1.0);
    // The conversation has the width the rail would take.
    assert!(el(&rt, "main-pane").rect[2] > 900.0, "the conversation uses the width: {}", el(&rt, "main-pane").rect[2]);
    // The toggle still opens it: Context and Scheduled are there.
    click(&mut rt, "overview-toggle");
    pump_until(&mut rt, 5.0, "the Overview by hand", |rt| rail_width(rt) >= loom_app::rail::RAIL.1 && has(rt, "overview-tabs"));
    click(&mut rt, "overview-toggle");
    pump_until(&mut rt, 5.0, "closed again", |rt| rail_width(rt) < 1.0);
    loom_app::bridge::shutdown(&mut rt.state);
    drop(rt);

    // Untouched, the first thread opens the rail by itself.
    let f = Fake::new("r6-rail-first", rules.clone());
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    pump_until(&mut rt, 10.0, "the rail hidden", |rt| rt.state.view().is_some_and(|v| v.threads_loaded) && rail_width(rt) < 1.0);
    send_message(&mut rt, "start it");
    pump_until(&mut rt, 20.0, "the rail opens at the first thread", |rt| rt.state.inspector.is_open() && rail_width(rt) >= loom_app::rail::RAIL.1 && has(rt, "thread:t-0001"));
    loom_app::bridge::shutdown(&mut rt.state);
    drop(rt);

    // Closed by hand in this session, it stays closed.
    let f = Fake::new("r6-rail-closed", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    pump_until(&mut rt, 10.0, "the rail hidden", |rt| rt.state.view().is_some_and(|v| v.threads_loaded) && rail_width(rt) < 1.0);
    click(&mut rt, "overview-toggle");
    pump_until(&mut rt, 5.0, "opened by hand", |rt| rail_width(rt) >= loom_app::rail::RAIL.1 && has(rt, "overview-tabs"));
    click(&mut rt, "overview-toggle");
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
    for (name, back) in [("compare", "compare-back"), ("review", "review-back"), ("settings-general", "settings-back")] {
        let mut rt = scene(name, loom_app::SIZE);
        let row = titlebar_keys(&rt);
        let extra: Vec<_> = row.difference(&main).collect();
        assert!(extra.is_empty(), "{name}: the titlebar row has {extra:?}, which the main screen does not");
        assert_eq!(text_under(&rt, "title"), rt.state.project().unwrap().name, "{name}: the project's name in the middle, as on the main screen");
        assert!(!row.iter().any(|k| k.ends_with("-back")), "{name}: no Back in the titlebar row");
        let b = el(&rt, back);
        assert!(b.rect[1] >= band - 0.5, "{name}: Back is below the titlebar row: {:?}", b.rect);
        assert!(inside(&rt, "page-header", back) && inside(&rt, "page-header", "page-title"), "{name}: Back and the title share the content header");
        // Escape still goes back.
        esc(&mut rt);
        pump_until(&mut rt, 5.0, "back on the main screen", |rt| rt.state.screen == Screen::Main);
    }
}

/// The Scheduled tab's switch asks the hub to run schedules while Loom is closed. In a test
/// there is no `loomctl` beside the binary, so nothing is installed and the switch stays off.
#[test]
fn the_scheduled_tab_offers_running_while_closed() {
    let fake = Fake::new("p4-background", json!([]));
    let mut rt = fake.boot();
    create_project(&mut rt, "Demo");
    rt.update(|s, _| {
        s.inspector.set_open(true);
        s.tab = loom_app::state::OverviewTab::Scheduled;
    });
    pump_until(&mut rt, 5.0, "the background switch", |rt| has(rt, "sched-background"));
    assert!(screen_text(&rt).contains("Runs only while Loom is open"));
    click(&mut rt, "sched-background");
    pump_until(&mut rt, 5.0, "the hub's answer", |rt| rt.state.toasts.iter().any(|t| t.text.contains("Background schedules were not turned on")));
    assert!(!rt.state.background_schedules);
    assert!(!loom_core::store::Store::new(&fake.home).load_config().background_schedules);
}
