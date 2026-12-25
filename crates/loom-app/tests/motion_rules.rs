//! hill-climb loom-daily, score 1 (motion): one test per broken DESIGN.md motion rule.
//! motion.py runs these with --include-ignored and adds the failures to the motion score.
//! Rules (DESIGN.md, The queue > Motion and The Still Surface Rule):
//! - "The floating panel fades in on POPOVER timing" (and leaves on its exit, 20% faster).
//! - "Rows have no press scale: the user presses them many times a day, and the press fill is
//!   the feedback." The Overview sheet's thread rows are the same rows as the queue's.

use loom_app::bridge::{Boot, initial_state};
use loom_app::state::UiState;
use loom_app::theme::motion::{CARD, EXIT_RATIO, POPOVER};
use rune::{App, Env, Runtime};

const DT: f64 = 1.0 / 120.0;

#[cfg(test)]
fn boot(scene: &'static str, size: (f32, f32)) -> Runtime<UiState> {
    let f = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == scene).expect("named scene").1;
    let mut rt = App::new(loom_app::spec())
        .chrome(loom_app::chrome())
        .init(move || {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            f(&mut s);
            s
        })
        .headless_runtime(size, Env::new(true, 2.0));
    rt.frame(0.0);
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    rt
}

fn pump(rt: &mut Runtime<UiState>, secs: f64) {
    for _ in 0..(secs / DT).ceil() as usize {
        rt.frame(DT);
    }
}

#[cfg(test)]
fn press(rt: &mut Runtime<UiState>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no {key}"));
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
}

fn in_tree(rt: &Runtime<UiState>, prefix: &str) -> Vec<(String, f32)> {
    rt.elements().into_iter().filter_map(|e| e.key.clone().filter(|k| k.starts_with(prefix)).map(|k| (k, e.opacity))).collect()
}

#[test]
fn the_floating_queue_opens_and_leaves_on_popover_timing() {
    let mut rt = boot("queue-worst", (900.0, 560.0));
    press(&mut rt, "needs-badge");
    pump(&mut rt, POPOVER as f64 + 2.0 * DT);
    let (_, opacity) = rt.presented("needs-float").expect("the floating queue is open");
    assert!(opacity > 0.99, "the floating queue is still fading in after POPOVER: opacity {opacity:.3}");
    press(&mut rt, "needs-badge");
    pump(&mut rt, (POPOVER * EXIT_RATIO) as f64 + 2.0 * DT);
    let left = in_tree(&rt, "needs-float");
    assert!(left.is_empty(), "the floating queue is still on screen after its POPOVER exit: {left:?}");
}

#[test]
fn the_rail_thread_rows_have_no_press_scale() {
    let mut rt = boot("queue", (1280.0, 690.0));
    let key = rt.elements().into_iter().filter_map(|e| e.key).find(|k| k.starts_with("needs-line:") && k.matches(':').count() == 1).expect("a thread row in the rail");
    let (x, y) = rt.find(&key).unwrap();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    pump(&mut rt, 0.2);
    let scale = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key.as_str())).map(|e| e.scale).unwrap();
    rt.pointer_up(x, y);
    assert!((scale - 1.0).abs() < 1e-3, "the rail row {key} shrinks to {scale:.3} while pressed; rows have no press scale");
}

#[test]
fn latest_pill_enters_and_leaves_on_card_timing() {
    let mut rt = boot("queue", (1280.0, 690.0));
    rt.update(|s, tx| {
        tx.animated();
        s.follow.conv = false;
    });
    pump(&mut rt, CARD as f64 + 2.0 * DT);
    let (_, opacity) = rt.presented("conv-latest-layer").expect("conv-latest-layer mounted");
    assert!(opacity > 0.99, "Latest pill still fading in after CARD: opacity {opacity:.3}");
    press(&mut rt, "conv-latest");
    pump(&mut rt, (CARD * EXIT_RATIO) as f64 + 2.0 * DT);
    let left = in_tree(&rt, "conv-latest");
    assert!(left.is_empty(), "Latest pill still on screen after CARD exit: {left:?}");
}

#[test]
fn queued_lists_enter_and_leave_on_popover_timing() {
    let mut rt = boot("queue", (1280.0, 690.0));
    rt.update(|s, tx| {
        tx.animated();
        s.view_mut().unwrap().held.push(loom_core::model::HeldMessage { id: 99, text: "Next".into(), ts: 1, attachments: Vec::new() });
    });
    pump(&mut rt, POPOVER as f64 + 2.0 * DT);
    let (_, opacity) = rt.presented("composer-queue").expect("composer-queue mounted");
    assert!(opacity > 0.99, "composer-queue still fading in after POPOVER: opacity {opacity:.3}");
    rt.update(|s, tx| {
        tx.animated();
        s.view_mut().unwrap().held.clear();
    });
    pump(&mut rt, (POPOVER * EXIT_RATIO) as f64 + 2.0 * DT);
    let left = in_tree(&rt, "composer-queue");
    assert!(left.is_empty(), "composer-queue still on screen after POPOVER exit: {left:?}");

    let mut rt = boot("thread-open", (1280.0, 690.0));
    rt.update(|s, tx| {
        tx.animated();
        s.view_mut().unwrap().transcripts.get_mut("t-0001").unwrap().push(loom_core::model::TranscriptItem { n: 999, ts: 1, body: loom_core::model::Item::User { text: "Queued follow-up".into(), status: loom_core::model::Delivery::Queued, steer: None } });
    });
    pump(&mut rt, POPOVER as f64 + 2.0 * DT);
    let (_, opacity) = rt.presented("thread-queue").expect("thread-queue mounted");
    assert!(opacity > 0.99, "thread-queue still fading in after POPOVER: opacity {opacity:.3}");
    rt.update(|s, tx| {
        tx.animated();
        s.view_mut().unwrap().transcripts.get_mut("t-0001").unwrap().retain(|i| i.n != 999);
    });
    pump(&mut rt, (POPOVER * EXIT_RATIO) as f64 + 2.0 * DT);
    let left = in_tree(&rt, "thread-queue");
    assert!(left.is_empty(), "thread-queue still on screen after POPOVER exit: {left:?}");
}

#[test]
fn anchored_menu_opens_and_leaves_on_popover_timing() {
    let mut rt = boot("thread-checkpoints", (1280.0, 690.0));
    rt.update(|s, tx| {
        tx.instant();
        s.view_mut().unwrap().revert_blocked = None;
        s.open_menu = None;
    });
    pump(&mut rt, 0.05);
    let overlay = |rt: &Runtime<UiState>| -> Vec<(String, f32)> {
        in_tree(rt, "checkpoint-menu:3").into_iter().filter(|(k, _)| k != "checkpoint-menu:3-trigger").collect()
    };
    rt.update(|s, tx| {
        tx.animated();
        s.open_menu = Some("checkpoint-menu:3".into());
    });
    pump(&mut rt, POPOVER as f64 + 2.0 * DT);
    let shown = overlay(&rt);
    assert!(!shown.is_empty() && shown.iter().all(|(_, o)| *o > 0.99), "anchored menu still fading in after POPOVER: {shown:?}");
    rt.update(|s, tx| {
        tx.animated();
        s.open_menu = None;
    });
    pump(&mut rt, (POPOVER * EXIT_RATIO) as f64 + 2.0 * DT);
    let left = overlay(&rt);
    assert!(left.is_empty(), "anchored menu or backdrop still on screen after POPOVER exit: {left:?}");
}

// Right rail Ready to land & hover-hold stability (Option A, t-0129): Coordinator mounts no board
// above the composer; nothing moves under the pointer in the rail, the card whose Details drawer
// opens stays anchored, and only one drawer is open at a time.

fn rect(rt: &Runtime<UiState>, key: &str) -> Option<[f32; 4]> {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).map(|e| e.rect)
}

#[cfg(test)]
fn add_ready_thread(rt: &mut Runtime<UiState>, id: &'static str) {
    rt.update(move |s, _| {
        let v = s.view_mut().expect("current project view");
        let mut t = v.threads.iter().find(|t| t.id == "t-0001").expect("t-0001 fixture").clone();
        t.id = id.into();
        t.title = "Bump the cart bundle budget to 180 kB".into();
        t.pr = None;
        v.threads.push(t);
    });
}

#[test]
fn an_opened_board_row_stays_where_it_was_pressed_and_only_one_is_open() {
    let mut rt = boot("board-ready-long", (1280.0, 800.0));
    assert!(rect(&rt, "board").is_none(), "Jakob's Law: Coordinator conversation mounts no board");
    let before = rect(&rt, "needs-ready:t-0007").expect("the second Ready to land card");
    press(&mut rt, "needs-ready-toggle:t-0007");
    pump(&mut rt, 0.5);
    assert!(rect(&rt, "board-ready-details:t-0007").is_some(), "the card's Details drawer opened");
    let after = rect(&rt, "needs-ready:t-0007").unwrap();
    assert!((after[1] - before[1]).abs() < 0.5, "the pressed card moved from y {} to {}: it is the scroll anchor", before[1], after[1]);
    // Opening the card above closes this one; the newly pressed card holds its place.
    let above = rect(&rt, "needs-ready:t-0001").unwrap();
    press(&mut rt, "needs-ready-toggle:t-0001");
    pump(&mut rt, 0.5);
    assert!((rect(&rt, "needs-ready:t-0001").unwrap()[1] - above[1]).abs() < 0.5, "the second pressed card moved");
    assert!(rect(&rt, "board-ready-details:t-0007").is_none(), "two Details drawers open at once");
    assert!(rect(&rt, "board-ready-details:t-0001").is_some());
}

#[test]
fn board_rows_wait_while_the_pointer_is_in_the_board() {
    let mut rt = boot("board-ready", (1728.0, 1117.0));
    let (x, y) = rt.find("needs-ready:t-0001").unwrap();
    rt.pointer_move(x, y);
    pump(&mut rt, 0.1);
    add_ready_thread(&mut rt, "t-0009");
    pump(&mut rt, 0.3);
    assert!(rect(&rt, "needs-ready:t-0009").is_none(), "a Ready to land card arrived under the pointer");
    assert!(rect(&rt, "needs-new").is_some(), "waiting Ready to land card surfaces behind N new");
    rt.pointer_move(100.0, 20.0);
    pump(&mut rt, 0.3);
    assert!(rect(&rt, "needs-ready:t-0009").is_some(), "the waiting card shows once the pointer leaves the rail");
}

#[test]
fn scrolled_up_the_transcript_holds_still_when_the_board_changes_below() {
    let mut rt = boot("board-ready-long", (1280.0, 800.0));
    let (x, y) = rt.find("conv").unwrap();
    for _ in 0..10 {
        rt.wheel(x, y, 120.0);
        rt.frame(DT);
    }
    pump(&mut rt, 1.0);
    assert!(!rt.state.follow.conv, "the transcript is scrolled up from its end");
    let seen = rt.elements().into_iter().filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("entry:")) && e.rect[1] > 60.0 && e.rect[1] < 500.0).map(|e| (e.key.unwrap(), e.rect[1])).next().expect("an entry in view");
    rt.pointer_move(x, 20.0);
    add_ready_thread(&mut rt, "t-0009");
    rt.update(|s, _| s.board.open = Some("t-0007".into()));
    pump(&mut rt, 0.6);
    let now = rect(&rt, &seen.0).unwrap()[1];
    assert!((now - seen.1).abs() < 0.5, "{} moved from y {} to {now} while the rail changed", seen.0, seen.1);
}

#[test]
fn a_ticked_merge_check_shows_at_once_and_goes_back_when_its_save_fails() {
    let mut rt = boot("board-ready-expanded", (1728.0, 1117.0));
    let key = loom_core::hub::check_write_key("t-0007", 2);
    press(&mut rt, "board-check:t-0007:2:confirm");
    pump(&mut rt, 0.2);
    let slug = rt.state.current.clone().unwrap();
    assert_eq!(rt.state.board.ticks.get(&(slug, key)), Some(&true), "the confirm shows before the hub answers");
    assert!(loom_app::view::board::checks_shown(&rt.state, "t-0007").iter().find(|c| c.id == 2).unwrap().done());
    rt.update(|s, _| {
        s.apply(loom_core::hub::UiEvent::WriteError { key: loom_core::hub::check_write_key("t-0007", 2), message: "disk full.".into() });
    });
    pump(&mut rt, 0.2);
    assert!(!loom_app::view::board::checks_shown(&rt.state, "t-0007").iter().find(|c| c.id == 2).unwrap().done(), "the safeguard went back");
    assert!(rect(&rt, "board-check:t-0007:2:error").is_some(), "the row says why");
}

#[test]
fn an_in_progress_row_waits_under_the_pointer_then_flies_into_its_outcome_line() {
    // `board-turn-end` ends t-0002's turn at 1.0 s and lands its outcome line at 1.3 s; boot
    // only a few frames so the pointer is in the right rail before then.
    let f = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "board-turn-end").unwrap().1;
    let mut rt = App::new(loom_app::spec())
        .chrome(loom_app::chrome())
        .init(move || {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            f(&mut s);
            s
        })
        .headless_runtime((1728.0, 1117.0), Env::new(true, 2.0));
    rt.frame(0.0);
    pump(&mut rt, 0.2);
    let (x, y) = rt.find("needs-line:t-0002").expect("the unfolded In progress row in the right rail");
    rt.pointer_move(x, y);
    pump(&mut rt, 2.0);
    assert!(rect(&rt, "needs-line:t-0002").is_some(), "the In progress row left under the pointer");
    assert!(rect(&rt, "needs-ready:t-0002").is_none(), "a Ready to land card arrived under the pointer");
    rt.pointer_move(100.0, 20.0);
    pump(&mut rt, 0.6);
    assert!(rect(&rt, "needs-line:t-0002").is_none(), "the finished row stays after the pointer left");
    assert!(rect(&rt, "needs-ready:t-0002").is_some(), "the finished turn's Ready to land card shows once the pointer leaves");
}

#[cfg(test)]
/// The activity rail (DESIGN.md, Activity rail): a new entry that arrives from the hub (a poll,
/// not input) draws its segment on and pops its dot in once; the rows above never move, and a
/// later commit does not replay it. Under Reduce Motion it just appears, without pulse or sweep.
fn rail_boot(reduced: bool) -> (Runtime<UiState>, loom_core::model::TranscriptItem) {
    let mut rt = boot("thread-activity-rail", (1280.0, 1400.0));
    let mut last = None;
    rt.update(|s, tx| {
        tx.instant();
        s.motion.force_reduced = reduced;
        last = s.view_mut().expect("current project view").transcripts.get_mut("t-0001").expect("t-0001 transcript").pop();
    });
    pump(&mut rt, 0.5);
    (rt, last.expect("popped rail item"))
}

fn arrive(rt: &mut Runtime<UiState>, item: loom_core::model::TranscriptItem) {
    rt.update(|s, _| s.inbox.lock().unwrap_or_else(|e| e.into_inner()).push_back(loom_core::hub::UiEvent::TranscriptItem { slug: "checkout-redesign".into(), tid: "t-0001".into(), item }));
    rt.frame(DT);
}

#[cfg(test)]
fn opacity(rt: &Runtime<UiState>, key: &str) -> f32 {
    rt.presented(key).unwrap_or_else(|| panic!("no {key}")).1
}

#[test]
fn a_new_rail_entry_animates_once_and_old_rows_stay_still() {
    use loom_app::theme::motion::{DOT_DELAY, DOT_POP, RAIL_DRAW};
    let (mut rt, last) = rail_boot(false);
    assert!(rt.presented("rail:11:ring").is_some(), "the newest entry is the head while the thread works");
    arrive(&mut rt, last);
    pump(&mut rt, 0.1);
    let dot = opacity(&rt, "rail:12:dot");
    assert!(dot < 0.5, "the new dot waits for its line: opacity {dot:.3} 100 ms in");
    assert!(rt.presented("rail:11:out").is_some(), "the line goes on from the row above to the new entry");
    assert!((opacity(&rt, "rail:11:dot") - 1.0).abs() < 1e-3, "the row above does not move");
    pump(&mut rt, (DOT_DELAY + DOT_POP).max(RAIL_DRAW) as f64 + 0.1);
    assert!(opacity(&rt, "rail:12:dot") > 0.99, "the new dot is in once its pop ends");
    assert!(rt.presented("rail:11:ring").is_none() && rt.presented("rail:12:ring").is_some(), "the head moves to the new entry");
    // A later commit (another poll) replays nothing.
    rt.update(|s, tx| {
        tx.animated();
        s.follow.thread = true;
    });
    rt.frame(DT);
    assert!(opacity(&rt, "rail:12:dot") > 0.99 && opacity(&rt, "rail:11:dot") > 0.99, "an entry animates only once");
}

#[test]
fn under_reduce_motion_a_new_rail_entry_just_appears() {
    let (mut rt, last) = rail_boot(true);
    arrive(&mut rt, last);
    rt.frame(DT);
    assert!(opacity(&rt, "rail:12:dot") > 0.99, "no pop under Reduce Motion");
    assert!(opacity(&rt, "rail:12") > 0.99, "no blur-in under Reduce Motion");
    let moving: Vec<String> = rt.elements().into_iter().filter_map(|e| e.key).filter(|k| k.starts_with("rail:") && (k.ends_with(":ring") || k.ends_with(":sweep"))).collect();
    assert!(moving.is_empty(), "no pulse or sweep under Reduce Motion: {moving:?}");
}

/// A pointer open of the terminal pane fades and rises 6 pt over CARD. Under Reduce Motion Rune
/// keeps only a short crossfade: the pane never moves, and nothing in it animates at rest (the
/// cursor is a still block or outline).
#[test]
fn the_terminal_pane_rises_on_a_pointer_open_but_only_crossfades_under_reduce_motion() {
    for reduced in [false, true] {
        let mut rt = boot("thread-open", (1280.0, 800.0));
        rt.update(|s, tx| {
            tx.instant();
            s.motion.force_reduced = reduced;
        });
        pump(&mut rt, 0.5);
        press(&mut rt, "terminal-toggle");
        pump(&mut rt, 2.0 * DT);
        let y_early = rt.presented("terminal-card").expect("the terminal pane is open").0[1];
        pump(&mut rt, CARD as f64 + 0.5);
        let (rect, opacity) = rt.presented("terminal-card").unwrap();
        assert!(opacity > 0.99, "the pane is in once CARD has passed (reduced={reduced}): {opacity}");
        let rise = y_early - rect[1];
        if reduced {
            assert!(rise.abs() < 0.01, "Reduce Motion: the pane never moves, it was {rise} pt off");
        } else {
            assert!(rise > 3.0, "the pane rises into place, it was {rise} pt off after two frames");
        }
        // Nothing in the pane animates at rest (the entrance's tail has long gone).
        pump(&mut rt, 1.5);
        let before = rt.presented("terminal-card").map(|p| (p.0, p.1));
        pump(&mut rt, 0.25);
        assert_eq!(before, rt.presented("terminal-card").map(|p| (p.0, p.1)), "the pane is still at rest (reduced={reduced})");
    }
}
