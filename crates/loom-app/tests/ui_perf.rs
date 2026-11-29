//! A long conversation and a long transcript must stay cheap to draw: the app redraws on every
//! streamed delta, so the cost of a frame cannot grow with history.

use loom_app::bridge::{Boot, initial_state};
use loom_app::state::UiState;
use rune::{App, Env};
use std::time::Instant;

fn long_state(entries: u64) -> impl FnOnce() -> UiState {
    move || {
        let mut s = initial_state(Boot { home: None, providers: None, hub: false });
        (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "thread-open").unwrap().1)(&mut s);
        let v = s.view_mut().unwrap();
        let (base_conv, base_items) = (v.conv.clone(), v.transcripts["t-0001"].clone());
        for n in 0..entries {
            let mut e = base_conv[(n % 2) as usize + 4].clone();
            e.n = 100 + n;
            e.text = format!("{} (message {n}) with `code`, **bold** and a list:\n\n- one\n- two", e.text);
            v.conv.push(e);
            let mut it = base_items[(n % base_items.len() as u64) as usize].clone();
            it.n = 100 + n;
            v.transcripts.get_mut("t-0001").unwrap().push(it);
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
}
