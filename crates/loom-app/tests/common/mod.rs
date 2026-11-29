//! Shared helpers for the driven UI tests: boot the real app headless, pump frames against wall
//! time (child processes and the hub run on real time; Rune's clock is virtual).
#![allow(dead_code)]

use loom_app::bridge::{Boot, initial_state};
use loom_app::state::UiState;
use loom_engine::Provider;
use rune::{App, Env, Key, KeyEvent, Mods, Runtime};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

pub fn temp_dir(tag: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let base = std::env::var("LOOM_TEST_TMP").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    let p = base.join(format!("loom-ui-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

pub fn boot(home: PathBuf, providers: Vec<Arc<dyn Provider>>) -> Runtime<UiState> {
    let mut rt = App::new(loom_app::spec()).chrome(loom_app::chrome()).init(move || initial_state(Boot { home: Some(home), providers: Some(providers), hub: true })).headless_runtime(loom_app::SIZE, Env::new(false, 2.0));
    rt.frame(0.0);
    rt
}

/// Step frames until `pred` holds, or panic with `what` after `secs`.
pub fn pump_until(rt: &mut Runtime<UiState>, secs: f64, what: &str, mut pred: impl FnMut(&mut Runtime<UiState>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs_f64(secs);
    loop {
        rt.frame(1.0 / 60.0);
        if pred(rt) {
            return;
        }
        if Instant::now() > deadline {
            let keys: Vec<String> = rt.elements().into_iter().filter_map(|e| e.key).collect();
            panic!("timed out waiting for: {what}\nkeys on screen: {}", keys.join(" "));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

pub fn has(rt: &Runtime<UiState>, key: &str) -> bool {
    rt.find(key).is_some()
}

pub fn click(rt: &mut Runtime<UiState>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element with key {key}"));
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

pub fn type_text(rt: &mut Runtime<UiState>, text: &str) {
    rt.key(KeyEvent { key: Key::Text(text.into()), mods: Mods::default() });
    rt.frame(1.0 / 60.0);
}

pub fn enter(rt: &mut Runtime<UiState>) {
    rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
    rt.frame(1.0 / 60.0);
}

/// Every text on screen, joined: for "is this string visible anywhere" assertions.
pub fn screen_text(rt: &Runtime<UiState>) -> String {
    rt.elements().into_iter().filter_map(|e| e.text).collect::<Vec<_>>().join("\n")
}

/// The text under one keyed element (its own and its descendants').
pub fn text_under(rt: &Runtime<UiState>, key: &str) -> String {
    let els = rt.elements();
    let needle = format!("/{key}");
    els.iter().filter(|e| e.path.ends_with(&needle) || e.path.contains(&format!("{needle}/")) || e.key.as_deref() == Some(key)).filter_map(|e| e.text.clone()).collect::<Vec<_>>().join("\n")
}

/// Create a project through the real dialog.
pub fn create_project(rt: &mut Runtime<UiState>, name: &str) {
    click(rt, "sidebar-new");
    pump_until(rt, 5.0, "new project dialog", |rt| has(rt, "np-name"));
    click(rt, "np-name");
    type_text(rt, name);
    click(rt, "np-create");
    pump_until(rt, 10.0, "project opened", |rt| has(rt, "composer-input") && rt.state.current.is_some());
}

pub fn send_message(rt: &mut Runtime<UiState>, text: &str) {
    click(rt, "composer-input");
    type_text(rt, text);
    enter(rt);
}
