#![cfg(test)]
//! Shared helpers for the driven UI tests: boot the real app headless, pump frames against wall
//! time (child processes and the hub run on real time; Rune's clock is virtual).
#![allow(dead_code, reason = "each test binary includes this module and uses part of it")]

use loom_app::bridge::{Boot, initial_state};
use loom_app::state::UiState;
use loom_engine::Provider;
use rune::{App, Env, Key, KeyEvent, Mods, Runtime};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

pub mod a11y;

/// Every wait deadline is multiplied by this: waits poll, so a passing test never waits longer,
/// but a loaded machine (the gate, parallel test binaries) no longer turns slowness into a
/// failure. `LOOM_TEST_TIMEOUT_SCALE` overrides it; set it to 1 to see the authored deadlines.
pub fn timeout_scale() -> f64 {
    std::env::var("LOOM_TEST_TIMEOUT_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(3.0)
}

pub fn temp_dir(tag: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let base = std::env::var("LOOM_TEST_TMP").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    let p = base.join(format!("loom-ui-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).expect("create temp UI test dir");
    p
}

pub fn boot(home: PathBuf, providers: Vec<Arc<dyn Provider>>) -> Runtime<UiState> {
    let mut rt = App::new(loom_app::spec()).chrome(loom_app::chrome()).on_focus(loom_app::bridge::on_focus).init(move || initial_state(Boot { home: Some(home), providers: Some(providers), hub: true })).headless_runtime(loom_app::SIZE, Env::new(false, 2.0));
    rt.frame(0.0);
    rt
}

/// Step frames until `pred` holds, or panic with `what` after `secs`.
pub fn pump_until(rt: &mut Runtime<UiState>, secs: f64, what: &str, mut pred: impl FnMut(&mut Runtime<UiState>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs_f64(secs * timeout_scale());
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
    // Commit what changed since the last frame, or the click aims at the layout from before it.
    rt.frame(1.0 / 60.0);
    // Let layout motion finish first: a click aimed at a moving element lands where it was. An
    // element in a scrolled box never reads as at its target, so ten frames in one place count too.
    let (mut last, mut still) = (None, 0);
    for _ in 0..180 {
        let Some(e) = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)) else { break };
        still = if last == Some(e.rect) { still + 1 } else { 0 };
        last = Some(e.rect);
        let at_target = !e.moving && (e.rect[0] - e.target[0]).abs() < 0.5 && (e.rect[1] - e.target[1]).abs() < 0.5;
        if at_target || still >= 10 {
            break;
        }
        rt.frame(1.0 / 60.0);
    }
    click_now(rt, key);
}

/// Click an element where the last frame drew it, for a test that must not let a hub update in first.
pub fn click_now(rt: &mut Runtime<UiState>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element with key {key}"));
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

/// Scroll an element into view before clicking it (a click outside the window reaches nothing).
pub fn reveal(rt: &mut Runtime<UiState>, key: &'static str) {
    rt.update(move |_, tx| tx.scroll_into_view(key));
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
}

pub fn type_text(rt: &mut Runtime<UiState>, text: &str) {
    rt.key(KeyEvent { key: Key::Text(text.into()), mods: Mods::default() });
    rt.frame(1.0 / 60.0);
}

/// Type one key at a time, as a person does. A field that loses the focus after a key fails here.
pub fn type_keys(rt: &mut Runtime<UiState>, text: &str) {
    for c in text.chars() {
        type_text(rt, c.encode_utf8(&mut [0; 4]));
    }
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
    // The project that was open stays on screen until the hub has made the new one.
    let before = rt.state.current.clone();
    click(rt, "sidebar-new");
    pump_until(rt, 5.0, "new project dialog", |rt| has(rt, "np-name"));
    click(rt, "np-name");
    type_text(rt, name);
    click(rt, "np-create");
    pump_until(rt, 10.0, "project opened", |rt| has(rt, "composer-input") && rt.state.current.is_some() && rt.state.current != before);
}

pub fn send_message(rt: &mut Runtime<UiState>, text: &str) {
    click(rt, "composer-input");
    type_text(rt, text);
    enter(rt);
}

// ---- fake-CLI backed app ---------------------------------------------------------------------

pub struct Fake {
    pub root: PathBuf,
    pub home: PathBuf,
    pub repo: PathBuf,
    pub log: PathBuf,
    pub scenario: PathBuf,
}

pub fn git(dir: &std::path::Path, args: &[&str]) -> String {
    // In the same process as a hub: spawns are serialized (`loom_engine::proc::spawn_locked`).
    let out = loom_engine::proc::output_locked(
        std::process::Command::new("git").arg("-C").arg(dir).args(args).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1"),
    )
    .expect("run git command");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

static TEMPLATE: OnceLock<PathBuf> = OnceLock::new();

/// A git repository with one commit, built once per test binary. `git` cuts off the user's git
/// config (`GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_NOSYSTEM=1`), so no signing dialog opens.
fn template_repo() -> &'static std::path::Path {
    TEMPLATE.get_or_init(|| {
        let repo = std::fs::canonicalize(temp_dir("template")).expect("canonicalize template dir").join("demo");
        std::fs::create_dir_all(&repo).expect("create template repo dir");
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.name", "Test"]);
        git(&repo, &["config", "user.email", "test@example.invalid"]);
        git(&repo, &["config", "commit.gpgsign", "false"]);
        // No background maintenance: it leaves `objects/maintenance.lock` for a moment, and a
        // copy that meets the file as it goes fails.
        git(&repo, &["config", "maintenance.auto", "false"]);
        git(&repo, &["config", "gc.auto", "0"]);
        std::fs::write(repo.join("README.md"), "hello\n").expect("write template README.md");
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "-m", "init"]);
        repo
    })
}

/// Copy a directory tree, keeping file modes and symlinks. Lock files stay behind: they belong
/// to a git process that is running now, not to the repository.
fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).expect("create destination dir");
    for entry in std::fs::read_dir(from).expect("read source dir") {
        let entry = entry.expect("read dir entry");
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        if src.extension().is_some_and(|e| e == "lock") {
            continue;
        }
        let kind = entry.file_type().expect("read entry file type");
        if kind.is_dir() {
            copy_dir(&src, &dst);
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(std::fs::read_link(&src).expect("read symlink target"), &dst).expect("recreate symlink");
        } else {
            std::fs::copy(&src, &dst).unwrap_or_else(|e| panic!("copy {} to {}: {e}", src.display(), dst.display()));
        }
    }
}

impl Fake {
    /// A temp home, a temp git repository and a fakeagent scenario.
    pub fn new(tag: &str, rules: serde_json::Value) -> Fake {
        let root = std::fs::canonicalize(temp_dir(tag)).expect("canonicalize fake test root");
        let (home, repo, log, scenario) = (root.join("home"), root.join("demo"), root.join("fakelog"), root.join("scenario.json"));
        std::fs::create_dir_all(&log).expect("create fakeagent log dir");
        copy_dir(template_repo(), &repo);
        std::fs::write(&scenario, serde_json::to_string_pretty(&serde_json::json!({ "rules": rules })).expect("serialize fakeagent scenario")).expect("write scenario.json");
        let store = loom_core::store::Store::new(&home);
        let cfg = loom_core::model::Config { worktree_root: Some(root.join("worktrees").to_string_lossy().into_owned()), keep_awake: false, ..Default::default() };
        store.save_config(&cfg).expect("save fake test config");
        Fake { root, home, repo, log, scenario }
    }

    pub fn provider(&self) -> Arc<dyn Provider> {
        let pi = Arc::new(loom_engine::pi::Pi::at(loom_fakeagent::bin_path()));
        Arc::new(loom_engine::testing::WithEnv::new(pi, &[("FAKEAGENT_SCENARIO", &self.scenario.to_string_lossy()), ("FAKEAGENT_LOG", &self.log.to_string_lossy())]))
    }

    pub fn boot(&self) -> Runtime<UiState> {
        boot(self.home.clone(), vec![self.provider()])
    }
}

/// Create a project with one repository through the real dialog and the (scripted) folder picker.
pub fn create_project_with_repo(rt: &mut Runtime<UiState>, name: &str, repo: &std::path::Path) {
    // The project that was open stays on screen until the hub has made the new one.
    let before = rt.state.current.clone();
    click(rt, "sidebar-new");
    pump_until(rt, 5.0, "new project dialog", |rt| has(rt, "np-name"));
    click(rt, "np-name");
    type_text(rt, name);
    click(rt, "np-add-repo");
    pump_until(rt, 5.0, "folder picker", |rt| rt.file_dialog().is_some());
    rt.resolve_file_dialog(Some(repo.to_path_buf())).expect("resolve scripted folder picker");
    pump_until(rt, 5.0, "the repository row", |rt| has(rt, "np-repo:0"));
    // Do not spend a turn on first-run exploration in tests.
    if has(rt, "np-explore") {
        click(rt, "np-explore");
    }
    click(rt, "np-create");
    pump_until(rt, 10.0, "project opened", |rt| has(rt, "composer-input") && rt.state.current.is_some() && rt.state.current != before);
}

/// Is the element keyed `child` inside an element keyed `ancestor`?
pub fn inside(rt: &Runtime<UiState>, ancestor: &str, child: &str) -> bool {
    rt.elements().iter().any(|e| e.key.as_deref() == Some(child) && e.path.split('/').any(|seg| seg == ancestor))
}

pub fn coord(contains: &str, say: &str, actions: serde_json::Value) -> serde_json::Value {
    serde_json::json!({"when": {"role": "coordinator", "event_contains": contains}, "envelope": {"say": say, "actions": actions}})
}

pub fn quiet_reports() -> serde_json::Value {
    serde_json::json!({"when": {"role": "coordinator", "event": "thread_reports"}, "envelope": {"say": "", "actions": []}})
}

/// The user messages the processes in `calls` received on stdin, in order: the text of pi's
/// `prompt`, `steer` and `follow_up` records.
pub fn sent_texts(calls: &[serde_json::Value]) -> Vec<String> {
    calls.iter().flat_map(|c| c["stdin"].as_array().cloned().unwrap_or_default()).filter(|l| matches!(l["type"].as_str(), Some("prompt" | "steer" | "follow_up"))).map(|l| l["message"].as_str().unwrap_or_default().to_owned()).collect()
}

impl Fake {
    /// What the app sent the fake CLI, one entry per process.
    pub fn calls(&self) -> Vec<serde_json::Value> {
        loom_fakeagent::invocations(&self.log)
    }
    /// [`sent_texts`] over every process.
    pub fn sent_texts(&self) -> Vec<String> {
        sent_texts(&self.calls())
    }
}

/// A composer's send control as the user meets it: the word on it and its tooltip (R4.12: the
/// label says what Enter does now, the tooltip what Enter and the modifiers do).
pub fn send_control(rt: &Runtime<UiState>, key: &str) -> (String, String) {
    let e = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key) && !e.exiting).unwrap_or_else(|| panic!("no {key}"));
    (text_under(rt, key).trim().to_owned(), e.help.unwrap_or_default())
}

/// Open a checkpoint's Revert menu and wait until it has finished entering (R4.13).
pub fn open_revert_menu(rt: &mut Runtime<UiState>, id: u64) {
    click(rt, &format!("checkpoint:{id}:revert"));
    let item = format!("checkpoint:{id}:both");
    pump_until(rt, 5.0, "the revert menu", |rt| rt.elements().iter().any(|e| e.key.as_deref() == Some(item.as_str()) && !e.exiting && e.opacity > 0.99));
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
}

/// Revert through a checkpoint's one Revert control: open its menu, choose files, chat or both.
pub fn revert_via_menu(rt: &mut Runtime<UiState>, id: u64, what: &str) {
    open_revert_menu(rt, id);
    click(rt, &format!("checkpoint:{id}:{what}"));
    pump_until(rt, 5.0, "the menu closed", |rt| rt.state.open_menu.is_none());
    // The surface plays its exit for a few frames: let it go before the next press.
    let item = format!("checkpoint:{id}:{what}");
    pump_until(rt, 5.0, "the menu gone", |rt| !has(rt, &item));
}

/// How wide the rail (the Overview pane) is drawn: its slot springs to 0 when it closes while its
/// contents stay mounted, so "shown" is read from the slot, not from a key being present.
pub fn rail_width(rt: &Runtime<UiState>) -> f32 {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some("inspector-pane") && !e.exiting).map_or(0.0, |e| e.rect[2])
}

/// Open the rail with the toolbar toggle if it is closed (R6.23: a project with no threads opens
/// with it hidden), and wait until it is drawn. Re-clicks if the empty-project `Threads([])` event
/// arrives mid-wait and auto-hides the rail after the initial check.
pub fn open_rail(rt: &mut Runtime<UiState>) {
    pump_until(rt, 5.0, "the rail open", |rt| {
        if !rt.state.inspector.is_open() {
            click(rt, "needs-toggle");
        }
        rt.state.inspector.is_open() && rail_width(rt) >= rt.state.inspector.min_width() - 0.5
    });
}

/// Close the rail by hand (open it first if a project without threads hid it), so it stays closed
/// for the rest of the session.
pub fn close_rail_by_hand(rt: &mut Runtime<UiState>) {
    open_rail(rt);
    click(rt, "needs-toggle");
    pump_until(rt, 5.0, "the rail closed by hand", |rt| !rt.state.inspector.is_open() && rt.state.rail.closed_by_hand && rail_width(rt) < 1.0);
}

pub fn el(rt: &Runtime<UiState>, key: &str) -> rune::ElementInfo {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key) && !e.exiting).unwrap_or_else(|| panic!("no element {key}"))
}

pub fn keys(rt: &Runtime<UiState>, prefix: &str) -> Vec<String> {
    rt.elements().into_iter().filter_map(|e| e.key).filter(|k| k.starts_with(prefix)).collect()
}

/// A fixture scene, headless and without a hub, changed by `tweak` and drawn for one frame.
pub fn boot_scene(name: &'static str, size: (f32, f32), dark: bool, tweak: impl Fn(&mut UiState) + 'static) -> Runtime<UiState> {
    let scene = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == name).expect("named scene").1;
    let mut rt = App::new(loom_app::spec())
        .chrome(loom_app::chrome())
        .init(move || {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            scene(&mut s);
            tweak(&mut s);
            s
        })
        .headless_runtime(size, Env::new(dark, 2.0));
    rt.frame(0.0);
    rt
}
