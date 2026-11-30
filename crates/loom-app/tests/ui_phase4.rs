//! Phase 4 (design critique fixes) driven tests: the real app, headless. R1: one live
//! permission card and its mirror track one request; an enabled Pick is shown only when the
//! refusal prediction is empty; the fitted strip never cuts a word at 1280 or at 900.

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
    let second = keys(&rt, "mirror:")[0].clone();
    let req2 = second.trim_start_matches("mirror:").to_owned();
    assert_ne!(req1, req2);
    pump_until(&mut rt, 5.0, "the second live card", |rt| has(rt, &format!("perm:{req2}:allow")));
    assert_eq!(keys(&rt, "mirror:").len(), 1);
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
