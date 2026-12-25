//! A thread's task list on screen: the queue's row says the step it is on and "1 of 3", and the
//! thread's strip has the whole list one press away, in a popover.

mod common;
use common::*;
use serde_json::json;

#[test]
fn a_working_threads_steps_show_in_the_queue_and_under_its_header() {
    // TodoWrite sends the whole list each time.
    let list = |a: &str, b: &str, c: &str| json!({"tool": "TodoWrite", "input": {"todos": [
        {"content": "Create a.txt", "activeForm": "Creating a.txt", "status": a},
        {"content": "Create b.txt", "activeForm": "Creating b.txt", "status": b},
        {"content": "Create c.txt", "activeForm": "Creating c.txt", "status": c}
    ]}, "result": "Task list saved"});
    let rules = json!([
        coord("three files", "Started.", json!([{"type": "start_thread", "title": "Three files", "prompt": "make three files", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "make three files"}, "script": [
            list("pending", "pending", "pending"),
            list("completed", "in_progress", "pending"),
            {"sleep_ms": 800},
            list("completed", "completed", "in_progress"),
            list("completed", "completed", "completed"),
            {"report": {"status": "done", "summary": "Made three files"}}
        ]},
    ]);
    let f = Fake::new("ui-steps", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "Make three files please");

    // Option A: In progress unfolds directly in the right rail on the Coordinator screen (no
    // board, no folded line), with the running step and count in Tech, and 1-click opens it.
    pump_until(&mut rt, 20.0, "the step on the unfolded queue row", |rt| {
        !has(rt, "board")
            && !has(rt, "needs-progress-folded")
            && text_under(rt, "needs-line:t-0001:steps") == "1 of 3"
            && text_under(rt, "needs-line:t-0001:sub").starts_with("Creating b.txt")
    });

    // Direct 1-click on the queue row opens the thread; its strip shows "Steps 1 of 3".
    click(&mut rt, "needs-line:t-0001");
    pump_until(&mut rt, 5.0, "the steps strip", |rt| has(rt, "thread-steps"));
    assert_eq!(text_under(&rt, "thread-steps-count"), "1 of 3");
    assert!(!has(&rt, "thread-steps-now"), "the folded strip says no step: the live line does");
    assert!(!has(&rt, "thread-steps-bar"), "the count says it; no bar");
    pump_until(&mut rt, 5.0, "the step on the live line", |rt| text_under(rt, "thread-working").starts_with("Creating b.txt · "));
    assert!(!has(&rt, "thread-steps-list"));
    let strip = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("thread-header")).map(|e| e.rect[3]);
    click(&mut rt, "thread-steps");
    pump_until(&mut rt, 2.0, "the steps popover list", |rt| has(rt, "thread-steps-popover") && has(rt, "thread-steps-list"));
    assert_eq!(rt.elements().into_iter().find(|e| e.key.as_deref() == Some("thread-header")).map(|e| e.rect[3]), strip, "the popover does not grow the strip");
    // The list always says what each step gets done, the running one too (never its gerund).
    for (id, words) in [("1", "Create a.txt"), ("2", "Create b.txt"), ("3", "Create c.txt")] {
        assert_eq!(text_under(&rt, &format!("thread-step:{id}")), words);
    }
    // The turn ends: thread-steps unmounts from the strip and the completed list stays accessible in Details.
    pump_until(&mut rt, 20.0, "turn finished", |rt| !has(rt, "thread-steps") && !has(rt, "thread-steps-popover"));
    click(&mut rt, "thread-details");
    pump_until(&mut rt, 2.0, "completed steps fallback in details", |rt| has(rt, "thread-details-popover") && text_under(rt, "thread-details-steps-count") == "3 of 3");
    assert!(!has(&rt, "thread-steps-list"), "fallback steps row starts collapsed in Details");
    click(&mut rt, "thread-details-steps-toggle");
    pump_until(&mut rt, 2.0, "expanded in details", |rt| has(rt, "thread-steps-list"));
    assert_eq!(text_under(&rt, "thread-step:2"), "Create b.txt");
    click(&mut rt, "thread-details-steps-toggle");
    pump_until(&mut rt, 2.0, "folded again", |rt| !has(rt, "thread-steps-list"));
    assert_eq!(rt.elements().into_iter().find(|e| e.key.as_deref() == Some("thread-header")).map(|e| e.rect[3]), strip, "the list does not grow the strip");
    click(&mut rt, "thread-state");
    pump_until(&mut rt, 2.0, "closed by a press outside", |rt| !has(rt, "thread-details-popover") && rt.state.open_menu.is_none());
    loom_app::bridge::shutdown(&mut rt.state);
}

#[cfg(test)]
fn set_t0002_progress(rt: &mut rune::Runtime<loom_app::state::UiState>, st: Option<(usize, usize)>) {
    use loom_core::steps::Glance;
    rt.update(|s, _| {
        let now = s.now();
        let v = s.view_mut().expect("project view");
        let list_and_glance = st.map(|(done, total)| {
            let todos: Vec<_> = (0..total)
                .map(|i| {
                    let status = if i < done { "completed" } else if i == done { "in_progress" } else { "pending" };
                    json!({"content": format!("Step {}", i + 1), "activeForm": format!("Running step {}", i + 1), "status": status})
                })
                .collect();
            let mut list = loom_core::steps::TaskList::default();
            list.apply("TodoWrite", &json!({"todos": todos}), now - 10);
            let g = Glance { done, total, step: (done < total).then(|| format!("Running step {}", done + 1)) };
            (list, g)
        });
        if let Some(t) = v.threads.iter_mut().find(|t| t.id == "t-0002") {
            t.steps = list_and_glance.as_ref().map(|(l, _)| l.clone());
        }
        for a in v.activity.iter_mut().filter(|a| a.tid == "t-0002") {
            a.steps = list_and_glance.as_ref().map(|(_, g)| g.clone());
        }
    });
    rt.frame(1.0 / 60.0);
}

#[cfg(test)]
fn rect_of_key(rt: &rune::Runtime<loom_app::state::UiState>, size: (f32, f32), key: &str) -> [f32; 4] {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("{size:?}: missing {key}")).rect
}

fn assert_progress_invariants(rt: &rune::Runtime<loom_app::state::UiState>, size: (f32, f32), st: Option<(usize, usize)>, baselines: &mut [Option<f32>; 3]) {
    let strip_r = rect_of_key(rt, size, "thread-header");
    let mist_r = rect_of_key(rt, size, "thread-header-mist");
    let card_r = rect_of_key(rt, size, "needs-line:t-0002");
    let plain_card_r = rect_of_key(rt, size, "needs-line:t-0004");
    let title_r = rect_of_key(rt, size, "needs-line:t-0002:title");

    assert!((strip_r[3] - 40.0).abs() < 0.01, "{size:?} {st:?}: strip must stay 40 pt, got {}", strip_r[3]);
    assert!((mist_r[3] - 6.0).abs() < 0.01, "{size:?} {st:?}: Strand edge must stay 6 pt, got {}", mist_r[3]);
    assert!((card_r[3] - 64.0).abs() < 0.01, "{size:?} {st:?}: In progress card must stay 64 pt, got {}", card_r[3]);
    assert!((plain_card_r[3] - 64.0).abs() < 0.01, "{size:?} {st:?}: plain In progress card must stay 64 pt, got {}", plain_card_r[3]);

    for (idx, (val, label)) in [(strip_r[3], "strip"), (card_r[3], "card"), (title_r[1], "title y")].into_iter().enumerate() {
        match baselines[idx] {
            None => baselines[idx] = Some(val),
            Some(prev) => assert!((val - prev).abs() < 0.01, "{size:?} {st:?}: {label} CLS detected ({prev} -> {val})"),
        }
    }

    assert!(!has(rt, "needs-selected-focus"), "{size:?} {st:?}: selected queue card must never mount focus_edge");
    if st.is_some() {
        assert!(has(rt, "needs-line:t-0002:progress"), "{size:?} {st:?}: expected inset pill progress bar");
        let bar_r = rect_of_key(rt, size, "needs-line:t-0002:progress");
        assert!((bar_r[3] - 3.0).abs() < 0.01, "{size:?} {st:?}: bar height must be 3 pt, got {}", bar_r[3]);
        assert!((bar_r[0] - (card_r[0] + 44.0)).abs() < 0.5, "{size:?} {st:?}: bar left {} vs {}", bar_r[0], card_r[0] + 44.0);
        assert!(((bar_r[0] + bar_r[2]) - (card_r[0] + card_r[2] - 14.0)).abs() < 0.5, "{size:?} {st:?}: bar right mismatch");
        assert!(((bar_r[1] + bar_r[3]) - (card_r[1] + card_r[3] - 7.0)).abs() < 0.5, "{size:?} {st:?}: bar bottom mismatch");
        assert!(title_r[2] >= 120.0, "{size:?} {st:?}: title width crowded: {}", title_r[2]);
    } else {
        assert!(!has(rt, "needs-line:t-0002:progress"), "{size:?}: None steps must mount zero progress bar");
    }
}

#[test]
fn hybrid_static_strand_progress_has_zero_cls_and_is_determinate_only() {
    use loom_app::bridge::{Boot, initial_state};
    use rune::{App, Env};

    for size in [(1440.0, 900.0), (1180.0, 820.0)] {
        let mut rt = App::new(loom_app::spec())
            .chrome(loom_app::chrome())
            .init(|| {
                let mut s = initial_state(Boot { home: None, providers: None, hub: false });
                (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "board-progress").unwrap().1)(&mut s);
                s
            })
            .headless_runtime(size, Env::new(true, 2.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        rt.update(|s, _| {
            s.inspector.set_open(true);
            s.open_thread = Some("t-0002".into());
        });
        rt.frame(1.0 / 60.0);

        assert!(!has(&rt, "needs-line:t-0004:progress"), "{size:?}: plain In progress row must not mount a progress bar");
        let mut baselines = [None; 3];
        for st in [None, Some((0, 7)), Some((4, 7)), Some((7, 7))] {
            set_t0002_progress(&mut rt, st);
            assert_progress_invariants(&rt, size, st, &mut baselines);
        }
    }
}

#[test]
fn stale_completed_progress_is_hidden_while_a_new_turn_is_starting() {
    use loom_app::bridge::{Boot, initial_state};
    use loom_app::state::UiState;
    use loom_core::steps::Glance;
    use rune::{App, Env, Runtime};

    let mut rt: Runtime<UiState> = App::new(loom_app::spec())
        .chrome(loom_app::chrome())
        .init(|| {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "board-progress").unwrap().1)(&mut s);
            s.inspector.set_open(true);
            s.open_thread = Some("t-0002".into());
            let now = s.now();
            let v = s.view_mut().unwrap();
            let todos: Vec<_> = (1..=4)
                .map(|i| json!({"content": format!("Step {i}"), "activeForm": format!("Step {i}"), "status": "completed"}))
                .collect();
            let mut list = loom_core::steps::TaskList::default();
            list.apply("TodoWrite", &json!({"todos": todos}), now - 120);
            if let Some(t) = v.threads.iter_mut().find(|t| t.id == "t-0002") {
                t.steps = Some(list);
            }
            for a in v.activity.iter_mut().filter(|a| a.tid == "t-0002") {
                a.action = loom_core::activity::STARTING.into();
                a.turn_started = now - 4;
                a.action_since = now - 4;
                a.steps = Some(Glance { done: 4, total: 4, step: None });
            }
            s
        })
        .headless_runtime((1280.0, 800.0), Env::new(true, 2.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    assert!(text_under(&rt, "needs-line:t-0002:sub").starts_with("starting"), "subtitle shows starting");
    assert!(!has(&rt, "needs-line:t-0002:steps"), "stale 4 of 4 count must be hidden while starting a new turn");
    assert!(!has(&rt, "needs-line:t-0002:progress"), "stale 100% progress bar must be hidden while starting a new turn");
    assert!(!has(&rt, "needs-selected-focus"), "selected queue card must never mount focus_edge");
    assert!(has(&rt, "thread-steps"), "thread strip Steps popover button stays accessible during the new turn");
    // Stale completed progress from an earlier turn stays hidden on the queue card even after
    // action advances past "starting", until the agent writes a fresh TodoWrite.
    rt.update(|s, _| {
        let v = s.view_mut().unwrap();
        for a in v.activity.iter_mut().filter(|a| a.tid == "t-0002") {
            a.action = loom_core::activity::THINKING.into();
        }
    });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "needs-line:t-0002:steps"), "stale 4 of 4 count stays hidden while thinking on the new turn");
    assert!(!has(&rt, "needs-line:t-0002:progress"), "stale 100% progress bar stays hidden while thinking on the new turn");
    assert!(has(&rt, "thread-steps"), "thread strip Steps popover button stays accessible while thinking");
}

#[test]
fn autopilot_in_progress_card_with_pause_button_clears_progress_bar_inside_64pt() {
    use loom_app::bridge::{Boot, initial_state};
    use loom_app::state::UiState;
    use loom_core::steps::Glance;
    use rune::{App, Env, Runtime};

    for size in [(1440.0, 900.0), (1180.0, 820.0)] {
        let mut rt: Runtime<UiState> = App::new(loom_app::spec())
            .chrome(loom_app::chrome())
            .init(|| {
                let mut s = initial_state(Boot { home: None, providers: None, hub: false });
                (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "board-progress").unwrap().1)(&mut s);
                s.inspector.set_open(true);
                s.projects[0].autopilot = Some(true);
                let v = s.view_mut().unwrap();
                for a in v.activity.iter_mut().filter(|a| a.tid == "t-0002") {
                    a.steps = Some(Glance { done: 4, total: 7, step: Some("Running tests".into()) });
                }
                s
            })
            .headless_runtime(size, Env::new(true, 2.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        let rect_of = |key: &str| {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("{size:?}: missing {key}"))
                .rect
        };

        let card = rect_of("needs-line:t-0002");
        let title = rect_of("needs-line:t-0002:title");
        let sub = rect_of("needs-line:t-0002:sub");
        let pause = rect_of("needs-line:t-0002:pause-autopilot");
        let bar = rect_of("needs-line:t-0002:progress");

        assert!((card[3] - 64.0).abs() < 0.01, "{size:?}: Auto-pilot In progress card must stay 64 pt, got {card:?}");
        assert!(
            pause[1] + pause[3] <= bar[1] - 2.0,
            "{size:?}: Turn off button {pause:?} must clear 3 pt progress bar {bar:?} (title={title:?}, sub={sub:?}, card={card:?})"
        );
        assert!(
            sub[1] + sub[3] <= bar[1] - 2.0,
            "{size:?}: Subtitle {sub:?} must clear 3 pt progress bar {bar:?} (card={card:?})"
        );
        assert!(
            pause[1] + pause[3] <= card[1] + card[3],
            "{size:?}: Turn off button {pause:?} must stay inside 64 pt card {card:?}"
        );
        assert!(
            title[1] + title[3] <= pause[1] + 1.0,
            "{size:?}: Title {title:?} must not overlap Turn off button {pause:?}"
        );
    }
}

#[test]
fn steps_popover_spatial_continuity_dark_and_light_and_escape_focus_return() {
    use loom_app::bridge::{Boot, initial_state};
    use loom_app::state::UiState;
    use rune::{App, Env, Key, KeyEvent, Mods, Runtime};

    for dark in [true, false] {
        let mut rt: Runtime<UiState> = App::new(loom_app::spec())
            .chrome(loom_app::chrome())
            .init(move || {
                let mut s = initial_state(Boot { home: None, providers: None, hub: false });
                (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "thread-steps").unwrap().1)(&mut s);
                if let Some(a) = s.app_settings.as_mut() {
                    a.cfg.appearance = if dark { loom_core::model::Appearance::Dark } else { loom_core::model::Appearance::Light };
                }
                s
            })
            .headless_runtime((1280.0, 800.0), Env::new(dark, 2.0));
        rt.frame(0.0);
        rt.frame(0.5);

        assert!(has(&rt, "thread-steps") && has(&rt, "thread-steps-popover") && has(&rt, "thread-steps-list"), "dark={dark}: thread-steps scene must show thread-steps-popover");
        assert!(!has(&rt, "thread-details-popover"), "dark={dark}: thread-steps scene must not open thread-details-popover");

        let trig = rect_of_key(&rt, (1280.0, 800.0), "thread-steps");
        let pop = rect_of_key(&rt, (1280.0, 800.0), "thread-steps-popover");
        let pane = rect_of_key(&rt, (1280.0, 800.0), "main-pane");
        assert!((pop[2] - 320.0).abs() < 1.0, "dark={dark}: thread-steps-popover must be 320 pt wide, got {}", pop[2]);
        assert!((pop[0] - trig[0]).abs() <= 1.5, "dark={dark}: popover x={} must align to thread-steps x={}", pop[0], trig[0]);
        assert!(pop[1] >= trig[1] + trig[3] + 4.0 && pop[1] <= trig[1] + trig[3] + 8.0, "dark={dark}: popover y={} must sit ~6 pt below thread-steps bottom={}", pop[1], trig[1] + trig[3]);
        assert!(pop[0] >= pane[0] - 0.5 && pop[0] + pop[2] <= pane[0] + pane[2] + 0.5 && pop[1] + pop[3] <= pane[1] + pane[3] + 0.5,
            "dark={dark}: thread-steps-popover {pop:?} spilled outside main-pane {pane:?}");

        // Esc closes thread-steps-popover and returns focus to thread-steps.
        rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "thread-steps-popover"), "dark={dark}: Esc must close thread-steps-popover");
        let trig_el = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("thread-steps")).unwrap();
        assert!(trig_el.focused, "dark={dark}: Esc must return focus to thread-steps");

        // Reopen and close via × button.
        click(&mut rt, "thread-steps");
        rt.frame(0.5);
        assert!(has(&rt, "thread-steps-popover") && has(&rt, "thread-steps-close"));
        click(&mut rt, "thread-steps-close");
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "thread-steps-popover"), "dark={dark}: Close (×) must close thread-steps-popover");
    }

    // Long list stays inside main-pane and mounts thread-steps-scroll.
    let mut long_rt: Runtime<UiState> = App::new(loom_app::spec())
        .chrome(loom_app::chrome())
        .init(|| {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "thread-steps-long").unwrap().1)(&mut s);
            s
        })
        .headless_runtime((1280.0, 800.0), Env::new(true, 2.0));
    long_rt.frame(0.0);
    long_rt.frame(0.5);
    assert!(has(&long_rt, "thread-steps-popover") && has(&long_rt, "thread-steps-scroll"));
    let pop = rect_of_key(&long_rt, (1280.0, 800.0), "thread-steps-popover");
    let pane = rect_of_key(&long_rt, (1280.0, 800.0), "main-pane");
    assert!(pop[1] + pop[3] <= pane[1] + pane[3] + 0.5, "long steps popover {pop:?} spilled below main-pane {pane:?}");
}

#[test]
fn steps_and_details_separation_one_click_swap_and_displaced_fallback() {
    use loom_app::bridge::{Boot, initial_state};
    use loom_app::state::UiState;
    use loom_core::checks::{Check, Origin, Status};
    use loom_core::pr::{Mergeable, PrState, PullRequest};
    use rune::{App, Env, Key, KeyEvent, Mods, Runtime};

    let mut rt: Runtime<UiState> = App::new(loom_app::spec())
        .chrome(loom_app::chrome())
        .init(|| {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "thread-steps").unwrap().1)(&mut s);
            let v = s.view_mut().unwrap();
            v.checks.insert("t-0002".into(), vec![Check { status: Status::Open, ..Check::new(1, "Run cart tests", Origin::Agent, 100) }]);
            s
        })
        .headless_runtime((1280.0, 800.0), Env::new(true, 2.0));
    rt.frame(0.0);
    rt.frame(0.5);

    let strip_h0 = rect_of_key(&rt, (1280.0, 800.0), "thread-header")[3];
    assert!((strip_h0 - 40.0).abs() < 0.01);
    assert!(has(&rt, "thread-steps") && has(&rt, "thread-steps-popover"));

    // 1-click swap: thread-steps-popover -> thread-details-popover.
    click(&mut rt, "thread-details");
    rt.frame(0.5);
    assert!(!has(&rt, "thread-steps-popover") && has(&rt, "thread-details-popover"), "1-click on Details must swap directly from Steps popover");
    assert!(!has(&rt, "thread-details-steps"), "Details must omit duplicate Steps block when thread-steps is mounted on the strip");
    let details_txt = text_under(&rt, "thread-details-popover");
    assert!(details_txt.contains("PR & safeguards") && !details_txt.contains("PR, safeguards & steps"), "section heading must be 'PR & safeguards': {details_txt}");
    assert!((rect_of_key(&rt, (1280.0, 800.0), "thread-header")[3] - strip_h0).abs() < 0.01, "0 px strip CLS on swap to Details");

    // 1-click swap back: thread-details-popover -> thread-steps-popover.
    click(&mut rt, "thread-steps");
    rt.frame(0.5);
    assert!(has(&rt, "thread-steps-popover") && !has(&rt, "thread-details-popover"), "1-click on Steps must swap directly from Details popover");
    assert!((rect_of_key(&rt, (1280.0, 800.0), "thread-header")[3] - strip_h0).abs() < 0.01, "0 px strip CLS on swap to Steps");

    // Ctrl+Cmd+I always toggles thread-details (even when thread-steps-popover is open).
    rt.key(KeyEvent { key: Key::Command('i'), mods: Mods { cmd: true, ctrl: true, ..Mods::default() } });
    rt.frame(0.5);
    assert!(has(&rt, "thread-details-popover") && !has(&rt, "thread-steps-popover"), "Ctrl+Cmd+I must switch to thread-details-popover");
    rt.key(KeyEvent { key: Key::Command('i'), mods: Mods { cmd: true, ctrl: true, ..Mods::default() } });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "thread-details-popover"), "second Ctrl+Cmd+I must close thread-details-popover");
    assert!(rt.elements().into_iter().find(|e| e.key.as_deref() == Some("thread-details")).unwrap().focused);

    // Displace thread-steps with a CI-failing PR -> Details shows compact collapsed Steps fallback row.
    rt.update(|s, _| {
        let t = s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0002").unwrap();
        t.pr = Some(PullRequest {
            comments: Vec::new(),
            number: 401, url: "https://github.com/derektraini/loom/pull/401".into(),
            state: PrState::Open, review: None, head: None, checked: 100,
            mergeable: Some(Mergeable::Mergeable), base_ref: Some("main".into()), head_ref: None,
            failing_checks: vec!["clippy".into()], pending_checks: Vec::new(), passed_checks: 2, unresolved_threads: 0,
        });
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "thread-pr") && !has(&rt, "thread-steps") && text_under(&rt, "thread-details-badge").trim() == "+1",
        "failing PR wins Slot #2 over deferred open safeguard while Working with Steps and counts safeguard in Details +1");
    click(&mut rt, "thread-details");
    rt.frame(0.5);
    assert!(has(&rt, "thread-details-popover") && has(&rt, "thread-details-steps") && !has(&rt, "thread-steps-list"),
        "Details must show collapsed Steps fallback row when thread-steps is displaced");
    click(&mut rt, "thread-details-steps-toggle");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "thread-steps-list"), "fallback Steps row must expand inline");
}

#[test]
fn working_priority_keeps_steps_over_open_safeguards_and_narrow_containment() {
    use loom_app::bridge::{Boot, initial_state};
    use loom_app::state::UiState;
    use loom_core::checks::{Check, Origin, Status};
    use loom_core::model::ThreadState;
    use rune::{App, Env, Runtime};

    // 1. Working priority: unsettled safeguards do NOT displace Steps while Working; they escalate once paused/finished.
    let mut rt: Runtime<UiState> = App::new(loom_app::spec())
        .chrome(loom_app::chrome())
        .init(|| {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "thread-steps").unwrap().1)(&mut s);
            s.open_menu = None;
            let v = s.view_mut().unwrap();
            v.checks.insert("t-0002".into(), vec![
                Check { status: Status::Open, ..Check::new(1, "Verify dark mode", Origin::Agent, 100) },
                Check { status: Status::NeedsYou, ..Check::new(2, "Confirm on device", Origin::Agent, 101) },
            ]);
            s
        })
        .headless_runtime((1280.0, 800.0), Env::new(true, 2.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "thread-steps") && !has(&rt, "thread-safeguards"), "Steps must stay visible while Working even with unsettled safeguards");
    assert!(has(&rt, "thread-details-dot") && text_under(&rt, "thread-details-badge").trim() == "+1", "unsettled safeguards must still count in Details badge while deferred for Steps");
    let details_lbl = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("thread-details")).and_then(|e| e.label).unwrap_or_default();
    assert!(details_lbl.contains("2 safeguards unsettled"), "Details a11y summary must keep unsettled safeguard count: {details_lbl:?}");

    // Without active Steps while Working, unsettled safeguards are NOT held back from Slot #2.
    let saved_steps = rt.state.view().unwrap().threads.iter().find(|t| t.id == "t-0002").and_then(|t| t.steps.clone());
    rt.update(|s, _| { s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0002").unwrap().steps = None; });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "thread-safeguards") && !has(&rt, "thread-details-dot"), "without active Steps, unsettled safeguards take Slot #2 even while Working");
    rt.update(|s, _| { s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0002").unwrap().steps = saved_steps; });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "thread-steps") && has(&rt, "thread-details-dot"));

    // Once the turn finishes (ReadyForReview), unsettled safeguards escalate into the Escalator slot.
    rt.update(|s, _| {
        let t = s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0002").unwrap();
        t.state = ThreadState::ReadyForReview { why: String::new() };
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "thread-safeguards") && !has(&rt, "thread-steps") && !has(&rt, "thread-details-dot"), "unsettled safeguards must escalate when the turn pauses");

    // 2. Narrow containment: centre_w = 420 -> trigger compacts to "2/5" and 320 pt popover stays inside main-pane.
    let mut narrow_rt: Runtime<UiState> = App::new(loom_app::spec())
        .chrome(loom_app::chrome())
        .init(|| {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "thread-steps").unwrap().1)(&mut s);
            s
        })
        .headless_runtime((676.0, 720.0), Env::new(true, 2.0));
    narrow_rt.frame(0.0);
    narrow_rt.frame(0.5);
    let thread_pane = rect_of_key(&narrow_rt, (676.0, 720.0), "thread");
    let pane = rect_of_key(&narrow_rt, (676.0, 720.0), "main-pane");
    assert!((thread_pane[2] - 420.0).abs() <= 40.0, "expected narrow centre_w around 420 pt, got {}", thread_pane[2]);
    assert_eq!(text_under(&narrow_rt, "thread-steps").trim(), "2/5", "narrow trigger must compact to X/Y");
    let pop = rect_of_key(&narrow_rt, (676.0, 720.0), "thread-steps-popover");
    assert!(pop[0] >= pane[0] - 0.5 && pop[0] + pop[2] <= pane[0] + pane[2] + 0.5 && pop[1] + pop[3] <= pane[1] + pane[3] + 0.5,
        "narrow thread-steps-popover {pop:?} must stay inside main-pane {pane:?}");
}

#[test]
fn resting_thread_context_chip_trims_cache_below_60_pct_fill() {
    use loom_app::bridge::{Boot, initial_state};
    use loom_app::state::UiState;
    use rune::{App, Env, Runtime};

    let mut rt: Runtime<UiState> = App::new(loom_app::spec())
        .chrome(loom_app::chrome())
        .init(|| {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "thread-context-popover").unwrap().1)(&mut s);
            s.inspector.set_open(false);
            s.open_menu = None;
            if let Some(v) = s.view_mut()
                && let Some(row) = v.usage.iter_mut().rev().find(|r| r.thread.as_deref() == Some("t-0001"))
            {
                // 42% fill (84k / 200k), 85% cache hit (71.4k / 84k).
                row.context_window = Some(200_000);
                row.context_tokens = Some(84_000);
                row.input = 12_600;
                row.cache_read = 71_400;
                row.cache_write = 0;
            }
            s
        })
        .headless_runtime((1440.0, 800.0), Env::new(true, 2.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    let chip_low = text_under(&rt, "thread-context");
    assert_eq!(chip_low.trim(), "42% ctx", "fill < 60% must trim '· N% cache' from resting chip");

    // Cache hit % is still inside the Context popover.
    click(&mut rt, "thread-context");
    rt.frame(0.5);
    let pop = text_under(&rt, "thread-context-popover");
    assert!(pop.contains("Latest cache hit") && pop.contains("85%"), "Context popover must keep cache hit %: {pop}");

    // At >= 60% fill (72% fill, 85% cache hit), resting chip includes '· 85% cache'.
    rt.update(|s, _| {
        s.open_menu = None;
        if let Some(v) = s.view_mut()
            && let Some(row) = v.usage.iter_mut().rev().find(|r| r.thread.as_deref() == Some("t-0001"))
        {
            row.context_window = Some(200_000);
            row.context_tokens = Some(144_000);
            row.input = 21_600;
            row.cache_read = 122_400;
            row.cache_write = 0;
        }
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(text_under(&rt, "thread-context").trim(), "72% · 85% cache");
}
