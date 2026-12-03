//! A deterministic work budget for the app's key transitions.
//!
//! Wall-clock frame timing on a laptop is noise: thermals, other apps, the OS. This replays key
//! transitions in a headless `Runtime<UiState>` and counts work that does not depend on the
//! machine:
//!
//! - `view_builds`: how many times the root view function ran,
//! - `allocs` / `max_frame_allocs`: heap allocations on this thread across the transition and in
//!   its worst frame (a custom `GlobalAlloc` that counts only while a replay is measuring, and only
//!   on the measuring thread, so parallel tests do not pollute each other),
//! - `anim_frames`: frames until the runtime stops asking for another one.
//!
//! These are a hard gate against `tests/motion_budget.json`: going over a budget fails (view builds
//! and animation frames exactly; allocations with 10% headroom for platform text stacks). A change
//! that does less work prints the new numbers; tighten the budget with
//! `LOOM_BUDGET_WRITE=1 cargo test -p loom-app --test motion_budget`.
//!
//! In optimized builds (`cargo test --profile bench-ui -p loom-app --test motion_budget`) it also
//! measures per-thread CPU time per frame (`CLOCK_THREAD_CPUTIME_ID`, min of 3 replays) against
//! the 8.3 ms a 120 Hz display allows, failing past 1.5x (12.5 ms). That check is advisory in the
//! sense that it is skipped in debug builds, where absolute times mean nothing.

use loom_app::bridge::{Boot, initial_state};
use loom_app::state::UiState;
use rune::{App, Cx, El, Env, Key, KeyEvent, Mods, Runtime};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::BTreeMap;

// ---- counting allocator --------------------------------------------------------------------

struct Counting;

thread_local! {
    static MEASURING: Cell<bool> = const { Cell::new(false) };
    static ALLOCS: Cell<u64> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // `try_with`: a thread being torn down has no locals left; it is not measuring.
        let _ = MEASURING.try_with(|m| {
            if m.get() {
                let _ = ALLOCS.try_with(|a| a.set(a.get() + 1));
            }
        });
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let _ = MEASURING.try_with(|m| {
            if m.get() {
                let _ = ALLOCS.try_with(|a| a.set(a.get() + 1));
            }
        });
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

fn allocs() -> u64 {
    ALLOCS.with(Cell::get)
}

// ---- counting view -------------------------------------------------------------------------

thread_local! {
    // Per thread: tests run in parallel and each measures its own runtime.
    static VIEW_BUILDS: Cell<u64> = const { Cell::new(0) };
}

fn counted_view(s: &UiState, cx: &mut Cx<UiState>) -> El {
    if MEASURING.with(Cell::get) {
        VIEW_BUILDS.with(|v| v.set(v.get() + 1));
    }
    loom_app::view::view(s, cx)
}

const DT: f64 = 1.0 / 60.0;
const MAX_FRAMES: u32 = 240;

fn runtime(scene: &'static str) -> Runtime<UiState> {
    let mut spec = loom_app::spec();
    spec.view = counted_view;
    let mut rt = App::new(spec)
        .chrome(loom_app::chrome())
        .init(move || {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == scene).unwrap().1)(&mut s);
            s
        })
        .headless_runtime(loom_app::SIZE, Env::new(false, 2.0));
    rt.frame(0.0);
    for _ in 0..90 {
        rt.frame(DT);
    }
    rt.settle_all();
    rt.frame(DT);
    rt
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Work {
    view_builds: u64,
    allocs: u64,
    max_frame_allocs: u64,
    anim_frames: u64,
}

/// Per-thread CPU time, in milliseconds.
fn thread_cpu_ms() -> f64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: a valid out-pointer to a timespec on this stack frame.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    ts.tv_sec as f64 * 1000.0 + ts.tv_nsec as f64 / 1e6
}

/// Run `act` then frames until the runtime is at rest; count the work. Returns the work and the
/// worst frame's CPU time in ms.
fn measure(rt: &mut Runtime<UiState>, act: impl FnOnce(&mut Runtime<UiState>)) -> (Work, f64) {
    VIEW_BUILDS.with(|v| v.set(0));
    let a0 = allocs();
    MEASURING.with(|m| m.set(true));
    let mut worst_cpu: f64 = 0.0;
    let c0 = thread_cpu_ms();
    act(rt);
    let mut max_frame = allocs() - a0;
    let mut anim_frames = 0;
    worst_cpu = worst_cpu.max(thread_cpu_ms() - c0);
    for _ in 0..MAX_FRAMES {
        let (f0, c0) = (allocs(), thread_cpu_ms());
        let more = rt.frame(DT);
        worst_cpu = worst_cpu.max(thread_cpu_ms() - c0);
        max_frame = max_frame.max(allocs() - f0);
        if !more {
            break;
        }
        anim_frames += 1;
    }
    MEASURING.with(|m| m.set(false));
    let w = Work { view_builds: VIEW_BUILDS.with(Cell::get), allocs: allocs() - a0, max_frame_allocs: max_frame, anim_frames };
    (w, worst_cpu)
}

fn key(rt: &mut Runtime<UiState>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
}

fn cmd() -> Mods {
    Mods { cmd: true, ..Mods::default() }
}

type Transition = (&'static str, &'static str, fn(&mut Runtime<UiState>));

/// The transitions a person does all day. Each starts from a settled scene.
const TRANSITIONS: &[Transition] = &[
    ("open-thread", "conversation", |rt| rt.update(|s, _| s.open_thread("t-0001"))),
    ("toggle-rail-key", "thread-open", |rt| key(rt, Key::Command('i'), Mods { cmd: true, alt: true, ..Mods::default() })),
    ("open-settings-key", "conversation", |rt| key(rt, Key::Command(','), cmd())),
    ("leave-settings-key", "settings-general", |rt| key(rt, Key::Escape, Mods::default())),
    ("stream-delta", "thread-open", |rt| {
        for i in 0..10 {
            rt.update(move |s, _| s.view_mut().unwrap().stream = format!("streaming word {i} of a reply"));
            rt.frame(DT);
        }
    }),
];

fn budget_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/motion_budget.json")
}

#[test]
fn key_transitions_stay_within_their_work_budget() {
    let budget: BTreeMap<String, Work> = std::fs::read_to_string(budget_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let optimized = !cfg!(debug_assertions);
    let mut measured = BTreeMap::new();
    let mut over = Vec::new();
    let mut slow = Vec::new();
    for (name, scene, act) in TRANSITIONS {
        // Counters are deterministic; CPU time is the min of three replays.
        let mut cpu = f64::MAX;
        let mut work = None;
        for _ in 0..if optimized { 3 } else { 1 } {
            let mut rt = runtime(scene);
            let (w, c) = measure(&mut rt, act);
            if let Some(prev) = work {
                assert_eq!(prev, w, "{name}: the work counters must be deterministic across replays");
            }
            work = Some(w);
            cpu = cpu.min(c);
        }
        let w = work.unwrap();
        eprintln!("{name}: {w:?} worst-frame cpu {cpu:.2} ms");
        if let Some(b) = budget.get(*name) {
            // View builds and animation frames are exact. Allocation counts get 10% headroom:
            // text shaping and font fallback allocate a little differently on macOS and Linux.
            let over_allocs = |m: u64, b: u64| m * 10 > b * 11;
            if w.view_builds > b.view_builds || over_allocs(w.allocs, b.allocs) || over_allocs(w.max_frame_allocs, b.max_frame_allocs) || w.anim_frames > b.anim_frames {
                over.push(format!("{name}: measured {w:?}, budget {b:?}"));
            }
        } else {
            over.push(format!("{name}: no budget recorded (measured {w:?})"));
        }
        if optimized && cpu > 12.5 {
            slow.push(format!("{name}: worst frame {cpu:.2} ms CPU (target 8.3 ms at 120 Hz, limit 12.5 ms)"));
        }
        measured.insert(name.to_string(), w);
    }
    if std::env::var("LOOM_BUDGET_WRITE").as_deref() == Ok("1") {
        std::fs::write(budget_path(), serde_json::to_string_pretty(&measured).unwrap() + "\n").unwrap();
        eprintln!("wrote {}", budget_path().display());
        return;
    }
    assert!(over.is_empty(), "over the motion work budget (LOOM_BUDGET_WRITE=1 re-records it after a deliberate change):\n{}", over.join("\n"));
    assert!(slow.is_empty(), "{}", slow.join("\n"));
}

#[test]
fn keyboard_transitions_do_not_animate() {
    // `tx.instant()` on every keyboard action: a shortcut lands in the frame it was pressed.
    for (name, scene, act) in TRANSITIONS.iter().filter(|(n, _, _)| n.ends_with("-key")) {
        let mut rt = runtime(scene);
        let (w, _) = measure(&mut rt, act);
        assert!(w.anim_frames <= 2, "{name} animated for {} frames after a key press", w.anim_frames);
    }
}
