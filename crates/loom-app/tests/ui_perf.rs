//! A long conversation and a long transcript must stay cheap to draw: the app redraws on every
//! streamed delta, so the cost of a frame cannot grow with history.

use loom_app::bridge::{Boot, initial_state};
use loom_app::state::UiState;
use rune::{App, Env};
use std::time::Instant;

#[cfg(test)]
fn long_state(entries: u64) -> impl FnOnce() -> UiState {
    move || {
        let mut s = initial_state(Boot { home: None, providers: None, hub: false });
        (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "thread-open").expect("thread-open scene").1)(&mut s);
        let v = s.view_mut().expect("current project view");
        let (base_conv, base_items) = (v.conv.clone(), v.transcripts["t-0001"].clone());
        for n in 0..entries {
            let mut e = base_conv[(n % 2) as usize + 4].clone();
            e.n = 100 + n;
            let said = format!("{} (message {n}) with `code`, **bold** and a list:\n\n- one\n- two", e.text());
            *e.body.text_mut().expect("conversation entry text") = said;
            v.conv.push(e);
            let mut it = base_items[(n % base_items.len() as u64) as usize].clone();
            it.n = 100 + n;
            v.transcripts.get_mut("t-0001").expect("t-0001 transcript").push(it);
        }
        s
    }
}

#[test]
fn a_frame_does_not_get_slower_as_history_grows() {
    let time = |entries: u64| {
        let mut rt = App::new(loom_app::spec()).init(long_state(entries)).headless_runtime(loom_app::SIZE, Env::new(false, 2.0));
        rt.frame(0.0);
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        // A streamed delta arrives: state changes, the view rebuilds.
        let t0 = Instant::now();
        for i in 0..20 {
            rt.update(move |s, _| s.view_mut().unwrap().stream = format!("streaming {i}"));
            rt.frame(1.0 / 60.0);
        }
        t0.elapsed().as_secs_f64() * 1000.0 / 20.0
    };
    let (small, large) = (time(20), time(600));
    eprintln!("frame with 20 extra entries: {small:.2} ms; with 600: {large:.2} ms");
    // Debug builds are slow in absolute terms; what matters is that 30x the history is not 30x the frame.
    assert!(large < small * 6.0 + 15.0, "frame cost grows with history: {small:.2} ms -> {large:.2} ms");
    // Both lists are virtualized: only rows near the viewport are laid out, so even 150x the
    // history stays a few milliseconds (before virtualization, 600 entries alone took ~4 ms).
    let huge = time(3000);
    eprintln!("with 3000: {huge:.2} ms");
    assert!(huge < small * 12.0 + 6.0, "a 3000-entry history is not windowed: {small:.2} ms -> {huge:.2} ms");
}

#[test]
#[ignore = "many-thread frame benchmark, run on demand with --profile bench-ui"]
fn bench_frame_with_many_threads() {
    for threads in [100usize, 200, 500, 1000, 2000] {
        let init = move || {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "conversation").expect("conversation scene").1)(&mut s);
            let v = s.view_mut().expect("current project view");
            let base = v.threads.clone();
            for i in 0..threads {
                let mut t = base[i % base.len()].clone();
                t.id = format!("t-{:05}", 5000 + i);
                t.title = format!("Thread {i}");
                t.after.clear();
                t.waits.clear();
                // Most threads in an old project are done.
                if i % 10 != 0 {
                    t.state = loom_core::model::ThreadState::from(loom_core::model::StateKind::Resolved);
                }
                v.threads.push(t);
            }
            s
        };
        let mut rt = App::new(loom_app::spec()).init(init).headless_runtime(loom_app::SIZE, Env::new(false, 2.0));
        for i in 0..30 {
            rt.frame(if i == 0 { 0.0 } else { 1.0 / 60.0 });
        }
        let mut ms: Vec<f64> = (0..30)
            .map(|i| {
                let t0 = Instant::now();
                rt.update(move |s, _| s.view_mut().unwrap().stream = format!("streaming {i}"));
                rt.frame(1.0 / 60.0);
                t0.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        ms.sort_by(f64::total_cmp);
        println!("MANY_THREADS threads={threads} median={:.2} min={:.2}", ms[ms.len() / 2], ms[0]);
    }
}

#[cfg(test)]
fn large_tool_run_state() -> UiState {
    use loom_core::model::{Item, ToolCall, ToolStatus, TranscriptItem};
    let mut s = initial_state(Boot { home: None, providers: None, hub: false });
    (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "thread-open").expect("thread-open scene").1)(&mut s);
    let v = s.view_mut().expect("current project view");
    let items = v.transcripts.get_mut("t-0001").expect("t-0001 transcript");
    let base_n = items.iter().map(|i| i.n).max().unwrap_or(10) + 1;
    // 73-call run with 8 failed calls (matching the reported regression).
    for i in 0..73u64 {
        let status = if i < 8 { ToolStatus::Error } else { ToolStatus::Ok };
        let (tool, detail) = match i % 4 {
            0 => ("Read", format!("crates/loom-app/src/view/file_{i}.rs")),
            1 => ("Grep", format!("merge check|safeguard_{i}")),
            2 => ("codemode", format!("script_{i}")),
            _ => ("Bash", format!("git status --short #{i}")),
        };
        items.push(TranscriptItem {
            n: base_n + i,
            body: Item::Tool(ToolCall {
                text: String::new(),
                tool: tool.into(),
                id: format!("call-{i}"),
                status,
                detail,
                step: "Auditing S5 Coordinator integration".into(),
                duration_ms: None,
                exit_code: None,
            }),
            ts: 0,
        });
    }
    // A second folded run below it, so the 73-call run sits near the bottom of the
    // stick_bottom viewport (the exact geometry that used to flash a blank viewport).
    for i in 0..24u64 {
        items.push(TranscriptItem {
            n: base_n + 100 + i,
            body: Item::Tool(ToolCall {
                text: String::new(),
                tool: "Read".into(),
                id: format!("call2-{i}"),
                status: ToolStatus::Ok,
                detail: format!("crates/loom-core/src/mod_{i}.rs"),
                step: "Updating user-facing strings".into(),
                duration_ms: None,
                exit_code: None,
            }),
            ts: 0,
        });
    }
    s
}

fn find_rect(rt: &rune::Runtime<UiState>, key: &str) -> Option<[f32; 4]> {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).map(|e| e.rect)
}

#[cfg(test)]
fn click_key(rt: &mut rune::Runtime<UiState>, key: &str) {
    let (cx, cy) = rt.find(key).unwrap_or_else(|| panic!("{key} clickable"));
    rt.pointer_move(cx, cy);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
}

#[test]
fn expanding_a_large_tool_run_stays_anchored_and_opens_within_doherty_threshold() {
    let mut rt = App::new(loom_app::spec()).init(large_tool_run_state).headless_runtime(loom_app::SIZE, Env::new(false, 2.0));
    rt.frame(0.0);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }

    let scroll_rect = find_rect(&rt, "thread-scroll").expect("thread-scroll");
    let (vp_top, vp_bot) = (scroll_rect[1], scroll_rect[1] + scroll_rect[3]);
    let mut multi_runs: Vec<(u64, f32)> = rt
        .elements()
        .into_iter()
        .filter_map(|e| {
            let n = e.key.as_deref()?.strip_prefix("run:")?.strip_suffix(":count")?.parse::<u64>().ok()?;
            Some((n, e.rect[1]))
        })
        .collect();
    multi_runs.sort_by_key(|(n, _)| *n);
    assert!(multi_runs.len() >= 2, "expected at least two multi-call runs");
    let big_run_n = multi_runs[multi_runs.len() - 2].0;
    let (head_key, rail_key, first_call_key) = (format!("run:{big_run_n}"), format!("rail:{big_run_n}"), format!("item:{big_run_n}"));
    let head_before = find_rect(&rt, &head_key).expect("73-call head before click");

    // 1. Immediately after click, header stays anchored and first expanded call sits directly below it.
    click_key(&mut rt, &head_key);
    rt.frame(1.0 / 60.0);
    let head_f1 = find_rect(&rt, &head_key).expect("head on frame 1");
    assert!((head_f1[1] - head_before[1]).abs() < 0.5, "head drifted on frame 1: before={} after={}", head_before[1], head_f1[1]);
    let first_call = find_rect(&rt, &first_call_key).expect("first expanded call on frame 1");
    assert!(first_call[1] >= head_f1[1] + head_f1[3] - 1.0 && first_call[1] < vp_bot, "first call must appear directly under the header inside viewport [{vp_top}, {vp_bot}], got {first_call:?}");

    // 2. Across the fold glide, header never drifts and full 73-call row opens within 400 ms Doherty threshold.
    let mut reached_full_frame = None;
    for f in 1..=60 {
        let head = find_rect(&rt, &head_key).expect("head during expand");
        assert!((head[1] - head_before[1]).abs() < 0.5, "frame {f}: head drifted from {} to {}", head_before[1], head[1]);
        if reached_full_frame.is_none() && find_rect(&rt, &rail_key).is_some_and(|rail| rail[3] >= 2300.0) {
            reached_full_frame = Some(f);
        }
        rt.frame(1.0 / 60.0);
    }
    let full_f = reached_full_frame.expect("73-call run did not reach full height within 1 s");
    assert!(full_f <= 24, "73-call run took {} ms to reach full height (must stay within 400 ms Doherty threshold)", full_f * 1000 / 60);

    // 3. Collapsing it back also keeps the header anchored with no jump.
    click_key(&mut rt, &head_key);
    for f in 1..=60 {
        rt.frame(1.0 / 60.0);
        let head = find_rect(&rt, &head_key).expect("head during collapse");
        assert!((head[1] - head_before[1]).abs() < 0.5, "collapse frame {f}: head drifted from {} to {}", head_before[1], head[1]);
    }
    assert!(find_rect(&rt, &first_call_key).is_none(), "collapsed run should unmount child calls");
}

/// Median and best frame time with the Tooling notes list open, in milliseconds.
#[cfg(test)]
fn tooling_notes_frame(root: &std::path::Path, notes: usize, repos: usize) -> (f64, f64) {
    let mut paths = Vec::new();
    for i in 0..repos {
        let dir = root.join(format!("r{i}"));
        std::fs::create_dir_all(dir.join("docs")).expect("repo folder");
        for doc in ["AGENTS.md", "CLAUDE.md", "docs/DESIGN.md"] {
            std::fs::write(dir.join(doc), "# Rules\n\nUse tabs.\n").expect("repo document");
        }
        paths.push(dir.to_string_lossy().into_owned());
    }
    let init = move || {
        let mut s = initial_state(Boot { home: None, providers: None, hub: false });
        (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "overview-groups").expect("overview-groups scene").1)(&mut s);
        let slug = s.current.clone().expect("current project");
        let p = s.projects.iter_mut().find(|p| p.slug == slug).expect("project");
        let proto = p.repos[0].clone();
        p.repos = paths
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let mut r = proto.clone();
                r.name = format!("r{i}");
                r.path.clone_from(path);
                r
            })
            .collect();
        s.view_mut().expect("project view").friction = (0..notes)
            .map(|i| loom_core::model::FrictionEntry {
                ts: i as i64,
                thread: "t-1003".into(),
                turn: 1,
                what: format!("The browser helper lost its window on attempt {i}"),
                evidence: "A retry worked after a restart".into(),
            })
            .collect();
        s.open_menu = Some(loom_app::view::overview::FRICTION_MENU.to_owned());
        s
    };
    let mut rt = App::new(loom_app::spec()).init(init).headless_runtime(loom_app::SIZE, Env::new(false, 2.0));
    for i in 0..30 {
        rt.frame(if i == 0 { 0.0 } else { 1.0 / 60.0 });
    }
    assert!(rt.find("overview-friction-item:0").is_some(), "the Tooling notes list is open");
    let mut ms: Vec<f64> = (0..60)
        .map(|i| {
            let t0 = Instant::now();
            rt.update(move |s, _| s.view_mut().unwrap().stream = format!("streaming {i}"));
            rt.frame(1.0 / 60.0);
            t0.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    ms.sort_by(f64::total_cmp);
    (ms[ms.len() / 2], ms[0])
}

#[test]
#[ignore = "Tooling notes frame benchmark, run on demand with --profile bench-ui"]
fn bench_tooling_notes_frame() {
    let root = std::env::temp_dir().join(format!("loom-notes-bench-{}", std::process::id()));
    for (notes, repos) in [(5, 1), (20, 1), (20, 5), (200, 1), (200, 5)] {
        let (median, min) = tooling_notes_frame(&root, notes, repos);
        println!("TOOLING_NOTES notes={notes} repos={repos} median={median:.2} min={min:.2}");
    }
    let _ = std::fs::remove_dir_all(&root);
}
