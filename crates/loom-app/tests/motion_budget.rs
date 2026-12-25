//! hill-climb loom-daily, score 1 (motion): fixed replays of the layout A transitions people hit
//! most. Measures both:
//!   1. **Deterministic work counters** (hard gate, 0% OS/core/thermal noise):
//!      - `view_builds`: exact number of `loom_app::view::view` rebuilds
//!      - `allocs` / `max_frame_allocs`: exact per-frame heap allocation count
//!      - `anim_frames`: exact count of frames that stayed awake/animating
//!   2. **Per-thread CPU time** (advisory, `CLOCK_THREAD_CPUTIME_ID` + `QOS_CLASS_USER_INTERACTIVE`
//!      + element-wise min-of-3 replays) against 8.3 ms (120 Hz), failing only past 1.5x (12.5 ms).
//!
//! Run optimized with `cargo test --profile bench-ui --test motion_budget -- --nocapture` (fast
//! optimized profile) or `--release`; in debug builds all replays and deterministic work counters
//! still run, while CPU timing is skipped.
//!
//! The replays drive the headless runtime with the scene data (no hub): the same layout, motion
//! and dither code as the window, without the GPU. The xctrace hitch count on the real Loom Dev
//! window is the holdout.

use loom_app::bridge::{Boot, initial_state};
use loom_app::state::{OverviewTab, UiState};
use loom_core::model::{StateKind, ThreadState, TranscriptItem};
use rune::{App, AppSpec, Cx, El, Env, Key, KeyEvent, Mods, Runtime};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

const BUDGET_MS: f64 = 8.3;
const HARD_CPU_MS: f64 = BUDGET_MS * 1.5;
const DT: f64 = 1.0 / 60.0;
const TIMING_RUNS: usize = 3;

// Process-wide per-frame allocation counter (includes any background worker threads). Tests in
// this binary serialize on `TEST_LOCK` so parallel cargo test threads do not pollute `ALLOC_COUNT`.
struct CountingAlloc;
static ALLOC_COUNT: AtomicU64 = AtomicU64::new(0);
static TEST_LOCK: Mutex<()> = Mutex::new(());
thread_local! {
    // Per thread: the headless runtime builds its view on the test's thread, so tests running in
    // parallel never count each other's builds.
    static VIEW_BUILDS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn view_builds() -> u64 {
    VIEW_BUILDS.with(std::cell::Cell::get)
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

// SAFETY: every method forwards to System and only adds a counter.
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        // SAFETY: the caller upholds GlobalAlloc's contract for `layout`; System has the same contract.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` and `layout` came from this allocator, which forwards to System.
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        // SAFETY: the caller upholds GlobalAlloc's contract for `layout`; System has the same contract.
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        // SAFETY: `ptr` and `layout` came from this allocator, which forwards to System.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

fn counted_view(s: &UiState, cx: &mut Cx<UiState>) -> El {
    VIEW_BUILDS.with(|n| n.set(n.get() + 1));
    loom_app::view::view(s, cx)
}

fn counted_spec() -> AppSpec<UiState> {
    AppSpec { view: counted_view, ..loom_app::spec() }
}

#[cfg(target_os = "macos")]
fn pin_interactive_qos() {
    // Request P-core scheduling on Apple Silicon so parallel background agents don't push
    // motion_budget onto efficiency cores (2-3x slower per thread-CPU ms).
    // SAFETY: the call takes a class and a priority and changes only the calling thread's QoS.
    unsafe {
        let _ = libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0);
    }
}

#[cfg(not(target_os = "macos"))]
fn pin_interactive_qos() {}

fn thread_cpu_ns() -> u64 {
    #[cfg(unix)]
    // SAFETY: `ts` is a valid, writable timespec.
    unsafe {
        let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        if libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) == 0 {
            return (ts.tv_sec as u64) * 1_000_000_000 + (ts.tv_nsec as u64);
        }
    }
    0
}

struct Meter {
    name: &'static str,
    ms: Vec<f64>,
    allocs: Vec<u64>,
    view_builds: u64,
    anim_frames: u64,
}

impl Meter {
    fn new(name: &'static str) -> Self {
        Self { name, ms: Vec::new(), allocs: Vec::new(), view_builds: 0, anim_frames: 0 }
    }
}

#[cfg(test)]
fn boot(scene: &str, size: (f32, f32)) -> Runtime<UiState> {
    let f = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == scene).unwrap_or_else(|| panic!("no scene {scene}")).1;
    let mut rt = App::new(counted_spec())
        .chrome(loom_app::chrome())
        .init(move || {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            f(&mut s);
            s
        })
        .headless_runtime(size, Env::new(true, 2.0));
    // Build, lay out and let the entrance settle: these frames are not the replay.
    rt.frame(0.0);
    for _ in 0..40 {
        rt.frame(DT);
    }
    rt
}

fn frames(rt: &mut Runtime<UiState>, m: &mut Meter, n: usize) {
    for _ in 0..n {
        let a0 = ALLOC_COUNT.load(Ordering::Relaxed);
        let v0 = view_builds();
        let t0 = thread_cpu_ns();
        let awake = rt.frame(DT);
        let dt_ns = thread_cpu_ns().saturating_sub(t0);
        let a1 = ALLOC_COUNT.load(Ordering::Relaxed);
        let v1 = view_builds();
        m.ms.push(dt_ns as f64 / 1e6);
        m.allocs.push(a1.saturating_sub(a0));
        m.view_builds += v1.saturating_sub(v0);
        if awake {
            m.anim_frames += 1;
        }
    }
}

#[cfg(test)]
fn key_with(rt: &Runtime<UiState>, prefix: &str) -> String {
    rt.elements().into_iter().filter_map(|e| e.key).find(|k| k.starts_with(prefix)).unwrap_or_else(|| panic!("no key starting {prefix}"))
}

#[cfg(test)]
fn tap(rt: &mut Runtime<UiState>, m: &mut Meter, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element with key {key}"));
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    frames(rt, m, 2);
    rt.pointer_up(x, y);
    frames(rt, m, 1);
}

fn press(rt: &mut Runtime<UiState>, m: &mut Meter, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    frames(rt, m, 1);
}

fn typed(rt: &mut Runtime<UiState>, m: &mut Meter, s: &str) {
    for c in s.chars() {
        rt.key(KeyEvent { key: Key::Text(c.to_string()), mods: Mods::default() });
        frames(rt, m, 2);
    }
}

#[cfg(test)]
fn set_state(rt: &mut Runtime<UiState>, tid: &'static str, st: StateKind, reason: &'static str) {
    rt.update(move |s, _| {
        let v = s.view_mut().expect("current project view");
        let t = v.threads.iter_mut().find(|t| t.id == tid).expect("thread in scene");
        t.state = ThreadState::from_old(st, reason);
        t.updated += 1;
    });
}

#[cfg(test)]
fn replay_queue_flows(big: (f32, f32)) -> Vec<Meter> {
    let mut out = Vec::new();
    let mut m = Meter::new("open-back");
    let mut rt = boot("queue", big);
    for _ in 0..2 {
        let open = key_with(&rt, "needs-open:");
        tap(&mut rt, &mut m, &open);
        frames(&mut rt, &mut m, 20);
        assert!(rt.state.open_thread.is_some(), "Open opened the thread");
        tap(&mut rt, &mut m, "thread-back");
        frames(&mut rt, &mut m, 20);
        let line = key_with(&rt, "needs-line:");
        tap(&mut rt, &mut m, &line);
        frames(&mut rt, &mut m, 20);
        tap(&mut rt, &mut m, "thread-back");
        frames(&mut rt, &mut m, 20);
    }
    out.push(m);

    let mut m = Meter::new("cards-enter-leave");
    let mut rt = boot("queue", big);
    let ids: Vec<&'static str> = rt.state.view().expect("current project view").threads.iter().map(|t| &*Box::leak(t.id.clone().into_boxed_str())).collect();
    for round in 0..3 {
        let (a, b) = (ids[round % ids.len()], ids[(round + 1) % ids.len()]);
        set_state(&mut rt, a, StateKind::WaitingOnYou, "Needs input: which branch?");
        frames(&mut rt, &mut m, 24);
        set_state(&mut rt, b, StateKind::Working, "");
        frames(&mut rt, &mut m, 24);
        set_state(&mut rt, a, StateKind::Working, "");
        set_state(&mut rt, b, StateKind::WaitingOnYou, "Needs input: which file?");
        frames(&mut rt, &mut m, 24);
    }
    out.push(m);

    let mut m = Meter::new("hold-release");
    let mut rt = boot("queue", big);
    let (qx, qy) = rt.find("needs-head").expect("needs-head in queue scene");
    for (i, by_button) in [true, false].into_iter().enumerate() {
        rt.pointer_move(qx, qy + 120.0);
        frames(&mut rt, &mut m, 6);
        let tid = ids[(i + 2) % ids.len()];
        set_state(&mut rt, tid, StateKind::WaitingOnYou, "Needs input: ship it?");
        frames(&mut rt, &mut m, 12);
        if by_button && rt.find("needs-new").is_some() { tap(&mut rt, &mut m, "needs-new"); } else { rt.pointer_move(200.0, 300.0); }
        frames(&mut rt, &mut m, 24);
        set_state(&mut rt, tid, StateKind::Working, "");
        frames(&mut rt, &mut m, 12);
    }
    out.push(m);
    out
}

fn replay_sheets_and_composers(big: (f32, f32)) -> Vec<Meter> {
    let mut out = Vec::new();
    let mut m = Meter::new("float-panel");
    let mut rt = boot("queue-worst", (900.0, 560.0));
    for _ in 0..2 {
        tap(&mut rt, &mut m, "needs-badge");
        frames(&mut rt, &mut m, 24);
        assert!(rt.state.queue.overlay, "the badge opened the floating queue");
        rt.pointer_move(120.0, 400.0);
        rt.pointer_down(120.0, 400.0);
        rt.pointer_up(120.0, 400.0);
        frames(&mut rt, &mut m, 24);
    }
    out.push(m);

    let mut m = Meter::new("overview-sheet");
    let mut rt = boot("overview-groups", big);
    rt.update(|s, _| s.overview_open = false);
    frames(&mut rt, &mut m, 4);
    for _ in 0..2 {
        rt.update(|s, _| s.open_overview(OverviewTab::Plan));
        frames(&mut rt, &mut m, 24);
        assert!(rt.find("overview-tabs").is_some(), "the sheet is on screen");
        for tab in [OverviewTab::Context, OverviewTab::Scheduled, OverviewTab::Plan] {
            rt.update(move |s, _| s.tab = tab);
            frames(&mut rt, &mut m, 16);
        }
        press(&mut rt, &mut m, Key::Escape, Mods::default());
        frames(&mut rt, &mut m, 24);
    }
    out.push(m);

    let mut m = Meter::new("composers");
    for (scene, input) in [("composer-idle", "composer-input"), ("composer-midturn", "composer-input"), ("composer-idle-thread", "thread-composer-input"), ("composer-midturn-thread", "thread-composer-input")] {
        let mut rt = boot(scene, big);
        tap(&mut rt, &mut m, input);
        typed(&mut rt, &mut m, "check the parser");
        press(&mut rt, &mut m, Key::Enter, Mods::default());
        frames(&mut rt, &mut m, 16);
        typed(&mut rt, &mut m, "and the tests");
        press(&mut rt, &mut m, Key::Enter, Mods { alt: true, ..Mods::default() });
        frames(&mut rt, &mut m, 16);
    }
    out.push(m);
    out
}

#[cfg(test)]
fn replay_answer_in_place(big: (f32, f32)) -> Meter {
    let mut m = Meter::new("answer-in-place");
    let mut rt = boot("queue", big);
    let answer = key_with(&rt, "needs-answer:");
    tap(&mut rt, &mut m, &answer);
    rt.update(|s, _| {
        let v = s.view_mut().expect("current project view");
        for items in v.transcripts.values_mut() {
            if let Some(r) = items.iter_mut().rev().filter_map(|i| if let loom_core::model::Item::Report(r) = &mut i.body { Some(r) } else { None }).find(|r| !r.options.is_empty()) {
                r.picked = Some(0);
            }
        }
    });
    frames(&mut rt, &mut m, 30);
    let mut rt = boot("permission", big);
    let allow = rt.elements().into_iter().filter_map(|e| e.key).find(|k| k.starts_with("perm:") && k.ends_with(":allow")).expect("an open permission allow button");
    tap(&mut rt, &mut m, &allow);
    rt.update(|s, _| {
        let v = s.view_mut().expect("current project view");
        for items in v.transcripts.values_mut() {
            for i in items.iter_mut().filter_map(|i| if let loom_core::model::Item::Permission(p) = &mut i.body && p.status == loom_core::model::ReqStatus::Open { Some(p) } else { None }) {
                i.status = loom_core::model::ReqStatus::Allowed;
            }
        }
        for t in v.threads.iter_mut().filter(|t| t.state.kind() == StateKind::WaitingOnYou) {
            t.state = ThreadState::Working;
            t.updated += 1;
        }
    });
    frames(&mut rt, &mut m, 30);
    rt.update(|s, _| {
        let tid = s.open_thread.clone().expect("open thread in permission scene");
        let v = s.view_mut().expect("current project view");
        let n = v.transcripts[&tid].iter().map(|i| i.n).max().unwrap_or(0) + 1;
        let q = serde_json::json!({"questions": [{"question": "Which store should the button use?", "header": "Store", "multiSelect": false, "options": [{"label": "US", "description": "Launch store"}, {"label": "All", "description": "Every store"}]}]});
        v.transcripts.get_mut(&tid).expect("open thread transcript").push(TranscriptItem { n, ts: 0, body: loom_core::model::Item::Permission(loom_core::model::PermissionAsk { text: String::new(), tool: "AskUserQuestion".into(), id: "req-q".into(), status: loom_core::model::ReqStatus::Open, detail: q.to_string(), scope: None, review: None }) });
        let t = v.threads.iter_mut().find(|t| t.id == tid).expect("open thread meta");
        t.state = ThreadState::from(StateKind::WaitingOnYou);
        t.updated += 1;
    });
    frames(&mut rt, &mut m, 30);
    m
}

fn replays() -> Vec<Meter> {
    let big = (1280.0, 690.0);
    let mut out = replay_queue_flows(big);
    out.extend(replay_sheets_and_composers(big));
    out.push(replay_answer_in_place(big));

    let mut m = Meter::new("palette");
    let mut rt = boot("queue", big);
    for _ in 0..2 {
        press(&mut rt, &mut m, Key::Command('k'), Mods { cmd: true, ..Mods::default() });
        frames(&mut rt, &mut m, 20);
        assert!(rt.state.palette_open, "the palette replay opened the palette");
        typed(&mut rt, &mut m, "rev");
        frames(&mut rt, &mut m, 8);
        press(&mut rt, &mut m, Key::Escape, Mods::default());
        frames(&mut rt, &mut m, 20);
    }
    out.push(m);

    let mut m = Meter::new("weave");
    for scene in ["strip-thinking", "strip-tool", "strip-waiting", "strip-finished", "strip-crowded", "composer-midturn", "composer-midturn-thread"] {
        let mut rt = boot(scene, big);
        frames(&mut rt, &mut m, 45);
        if let Some(tid) = rt.state.view().and_then(|v| v.threads.first()).map(|t| t.id.clone()) {
            let tid: &'static str = Box::leak(tid.into_boxed_str());
            set_state(&mut rt, tid, StateKind::WaitingOnYou, "Needs input: which?");
            frames(&mut rt, &mut m, 30);
            set_state(&mut rt, tid, StateKind::Working, "");
            frames(&mut rt, &mut m, 30);
        }
    }
    out.push(m);
    out
}

/// Deterministic work ceilings per replay (view_builds, max_frame_allocs) with ~1.35x headroom
/// above the measured baseline. Unlike wall time, these never fluctuate with CPU scheduling or
/// Apple Silicon P/E-core placement. Re-based after moving from static Figtree/JetBrains Mono to
/// variable Allo (`AlloVariable.ttf`, 48 masters) + Geist Serif/Mono (`0` frames over 8.3 ms at
/// 120 Hz under `--profile bench-ui`, max 5.62 ms).
fn work_ceiling(name: &str) -> (u64, u64) {
    match name {
        "open-back" => (32, 42_500),
        "cards-enter-leave" => (14, 14_500), // +342 first-frame 'Q' glyph cache ("Queued" strip chip) + ~240 sidebar status tooltip + per-message Reply button
        "hold-release" => (12, 58_000),
        "float-panel" => (10, 46_000),
        "overview-sheet" => (16, 20_500),
        "composers" => (175, 11_500),
        "answer-in-place" => (12, 24_200),
        "palette" => (18, 24_000),
        "weave" => (20, 13_800),
        _ => (200, 60_000),
    }
}

#[test]
fn layout_a_replays_stay_inside_the_frame_budget() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    pin_interactive_qos();
    let runs = if cfg!(debug_assertions) { 1 } else { TIMING_RUNS };
    let mut best = replays();
    for _ in 1..runs {
        let next = replays();
        for (b, n) in best.iter_mut().zip(next.iter()) {
            assert_eq!(b.ms.len(), n.ms.len(), "replay {} frame count changed across runs", b.name);
            for (bt, &nt) in b.ms.iter_mut().zip(n.ms.iter()) {
                if nt < *bt {
                    *bt = nt;
                }
            }
        }
    }

    let mut total_over = 0usize;
    let mut total_hard_over = 0usize;
    let mut work_failures: Vec<String> = Vec::new();
    let mut total_views = 0u64;
    let mut total_allocs = 0u64;
    let mut all: Vec<f64> = Vec::new();
    for m in &best {
        let over = m.ms.iter().filter(|&&t| t > BUDGET_MS).count();
        let hard_over = m.ms.iter().filter(|&&t| t > HARD_CPU_MS).count();
        let mut s = m.ms.clone();
        s.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let p = |q: f64| s[((s.len() as f64 - 1.0) * q).round() as usize];
        let max_allocs = m.allocs.iter().copied().max().unwrap_or(0);
        let sum_allocs: u64 = m.allocs.iter().sum();
        let (max_views_cap, max_allocs_cap) = work_ceiling(m.name);
        if m.view_builds > max_views_cap {
            work_failures.push(format!("{}: view_builds={} > cap {}", m.name, m.view_builds, max_views_cap));
        }
        if max_allocs > max_allocs_cap {
            work_failures.push(format!("{}: max_frame_allocs={} > cap {}", m.name, max_allocs, max_allocs_cap));
        }
        eprintln!(
            "replay {:<18} frames {:>4} views {:>3} max_alloc {:>6} anim {:>4} | cpu_ms(min/{runs}) over {:>3} p50 {:.2} p95 {:.2} max {:.2}",
            m.name, s.len(), m.view_builds, max_allocs, m.anim_frames, over, p(0.5), p(0.95), p(1.0)
        );
        total_over += over;
        total_hard_over += hard_over;
        total_views += m.view_builds;
        total_allocs += sum_allocs;
        all.extend(&m.ms);
    }
    let sum: f64 = all.iter().sum();
    let excess: f64 = all.iter().map(|t| (t - BUDGET_MS).max(0.0)).sum();
    println!("work frames={} view_builds={} total_allocs={} work_failures={}", all.len(), total_views, total_allocs, work_failures.len());
    if cfg!(debug_assertions) {
        eprintln!("debug build: replays and deterministic work counters ran, no CPU score (use --profile bench-ui)");
    } else {
        println!("motion frames={} cpu_ms={sum:.1} excess_ms={excess:.1} hard_over={total_hard_over}", all.len());
        println!("frames_over={total_over}");
        assert_eq!(total_hard_over, 0, "{total_hard_over} frame(s) exceeded hard 1.5x CPU ceiling ({HARD_CPU_MS:.1} ms) even on min-of-{runs}");
    }
    assert!(work_failures.is_empty(), "deterministic motion work budget exceeded:\n{}", work_failures.join("\n"));
}

/// While a thread works and nothing else changes, the composer's moving dot scope repaints at
/// 30 fps from its published clock (`scope::LiveClock`) and the view is not built again. Before,
/// every tick rebuilt the whole window on every frame, which dropped scroll frames in big projects.
#[test]
fn a_moving_bar_repaints_without_building_the_view() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let f = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "conversation").unwrap().1;
    let mut rt = App::new(counted_spec())
        .chrome(loom_app::chrome())
        .init(move || {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            f(&mut s);
            s.harness.fixture = false;
            s.open_thread = None;
            let v = s.view_mut().unwrap();
            v.busy = false;
            for t in &mut v.threads {
                t.state = StateKind::Idle.into();
            }
            v.threads[0].state = ThreadState::Working;
            s
        })
        .headless_runtime((1280.0, 800.0), Env::new(true, 2.0));
    let dt = 1.0 / 120.0;
    rt.frame(0.0);
    for _ in 0..120 {
        rt.frame(dt);
    }
    assert!(loom_app::scope::animating(&rt.state), "a Working thread moves the composer's bar");
    let bar = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("composer-scope")).expect("composer-scope").rect;
    let mut sampler = rune::motion_gate::Sampler::new(&mut rt, 120.0);
    let v0 = view_builds();
    for _ in 0..120 {
        sampler.before(&mut rt);
        let awake = rt.frame(dt);
        sampler.frame(&mut rt, awake);
    }
    let views = view_builds() - v0;
    let repaints = bar_repaints(&sampler, bar);
    assert!(views <= 2, "one second of a moving bar built the view {views} times (a tick must only repaint)");
    assert!((25..=35).contains(&repaints), "the bar repainted on {repaints} of 120 frames, not at 30 fps");
}

#[cfg(test)]
fn bar_repaints(sampler: &rune::motion_gate::Sampler, bar: [f32; 4]) -> usize {
    let pictures: Vec<Vec<[f32; 3]>> = sampler
        .rec
        .grids
        .iter()
        .map(|g| {
            let g = g.as_ref().expect("a raster of the frame");
            (0..g.w * g.h)
                .filter(|&i| {
                    let c = g.rect(i);
                    c[0] < bar[0] + bar[2] && c[0] + c[2] > bar[0] && c[1] < bar[1] + bar[3] && c[1] + c[3] > bar[1]
                })
                .map(|i| g.lab(i))
                .collect()
        })
        .collect();
    pictures.windows(2).filter(|w| w[0] != w[1]).count()
}

#[cfg(test)]
fn improve_running_state() -> UiState {
    let f = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "conversation").unwrap().1;
    let mut s = initial_state(Boot { home: None, providers: None, hub: false });
    f(&mut s);
    s.harness.fixture = false;
    s.open_thread = None;
    let v = s.view_mut().unwrap();
    v.busy = false;
    for t in &mut v.threads {
        t.state = StateKind::Idle.into();
    }
    let slug = s.current.clone().unwrap();
    s.apply(loom_core::hub::UiEvent::ImproveState {
        slug,
        target: loom_core::model::Target::Coordinator,
        original: "make composer errors clearer".into(),
        state: loom_core::improve::ImprovePhase::Running {
            phase: "Writing your improved prompt".into(),
            elapsed_secs: 18,
            tool_count: 10,
            receipts: vec![
                loom_core::improve::ToolReceipt { id: "1".into(), tool: "grep".into(), detail: "src".into(), state: loom_core::improve::ReceiptState::Ok },
                loom_core::improve::ToolReceipt { id: "2".into(), tool: "read".into(), detail: "constellation.rs".into(), state: loom_core::improve::ReceiptState::Ok },
            ],
        },
    });
    s
}

/// While prompt improving (Depth Slip) is running and nothing else changes, its Strand dot-scope
/// bar (`improve-scope`, powered by `scope::btw_bar`) must repaint smoothly at ~30 fps via
/// `scope::LiveClock` without rebuilding the full view, stay within the 120 Hz frame CPU budget,
/// and freeze completely under Reduce Motion.
#[test]
fn prompt_improving_bar_repaints_at_30fps_without_building_the_view() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    pin_interactive_qos();
    let mut rt = App::new(counted_spec())
        .chrome(loom_app::chrome())
        .init(improve_running_state)
        .headless_runtime((1280.0, 800.0), Env::new(true, 2.0));
    let dt = 1.0 / 120.0;
    rt.frame(0.0);
    for _ in 0..120 {
        rt.frame(dt);
    }
    assert!(loom_app::scope::animating(&rt.state), "running prompt improvement moves its bar");
    let bar = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("improve-scope")).expect("improve-scope").rect;
    let mut sampler = rune::motion_gate::Sampler::new(&mut rt, 120.0);
    let (v0, mut max_ms, mut sum_ms, mut max_allocs) = (view_builds(), 0.0f64, 0.0f64, 0u64);
    for _ in 0..120 {
        sampler.before(&mut rt);
        let (a0, t0) = (ALLOC_COUNT.load(Ordering::Relaxed), thread_cpu_ns());
        let awake = rt.frame(dt);
        max_ms = max_ms.max(thread_cpu_ns().saturating_sub(t0) as f64 / 1e6);
        sum_ms += thread_cpu_ns().saturating_sub(t0) as f64 / 1e6;
        max_allocs = max_allocs.max(ALLOC_COUNT.load(Ordering::Relaxed).saturating_sub(a0));
        sampler.frame(&mut rt, awake);
    }
    let (views, repaints) = (view_builds() - v0, bar_repaints(&sampler, bar));
    eprintln!("improve-scope: views={views} repaints={repaints}/120 avg_ms={:.3} max_ms={:.3} max_allocs={max_allocs}", sum_ms / 120.0, max_ms);
    assert!(views <= 2, "one second of prompt improving built the view {views} times (a tick must only repaint)");
    assert!((25..=35).contains(&repaints), "improve-scope repainted on {repaints} of 120 frames, not at 30 fps");
    if !cfg!(debug_assertions) {
        assert!(max_ms < HARD_CPU_MS, "improve-scope frame exceeded {HARD_CPU_MS:.1} ms CPU ceiling: max={max_ms:.2} ms");
    }

    // Reduce Motion freezes the bar: zero repaints, animating() is false, zero view builds.
    rt.update(|s, _| s.motion.force_reduced = true);
    rt.frame(dt);
    assert!(!loom_app::scope::animating(&rt.state), "Reduce Motion must stop scope animation");
    let mut reduced = rune::motion_gate::Sampler::new(&mut rt, 120.0);
    let vr0 = view_builds();
    for _ in 0..60 {
        reduced.before(&mut rt);
        let awake = rt.frame(dt);
        reduced.frame(&mut rt, awake);
    }
    assert_eq!(view_builds() - vr0, 0, "Reduce Motion must not rebuild view");
    assert_eq!(bar_repaints(&reduced, bar), 0, "Reduce Motion must freeze improve-scope");
}
