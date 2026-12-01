//! L2 harness: a real hub, the real claude adapter, the `fakeagent` binary, a temp git repo and a
//! fake clock. Assertions read disk state (the source of truth) and the fake CLI's invocation log.
#![allow(dead_code)]

use loom_core::hub::{self, Command, HubHandle, HubOptions, UiEvent};
use loom_core::model::*;
use loom_core::store::Store;
use loom_engine::testing::WithEnv;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

pub const T0: i64 = 1_800_000_000;

pub struct H {
    pub home: PathBuf,
    pub repo: PathBuf,
    pub log: PathBuf,
    pub scenario: PathBuf,
    pub store: Store,
    pub hub: HubHandle,
    pub rx: Receiver<UiEvent>,
    pub events: Vec<UiEvent>,
    pub clock: Arc<AtomicI64>,
    pub slug: String,
    /// With [`H::with_presence`]: the fake clock's time of the person's last input.
    pub input: Option<Arc<AtomicI64>>,
}

pub fn temp_dir(tag: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let base = std::env::var("LOOM_TEST_TMP").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    let p = base.join(format!("loom-hub-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    std::fs::canonicalize(&p).unwrap()
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    // In the same process as a hub: spawns are serialized (`loom_engine::proc::spawn_locked`).
    let out = loom_engine::proc::output_locked(std::process::Command::new("git").arg("-C").arg(dir).args(args)).unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

pub fn init_repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["config", "user.name", "Test"]);
    git(dir, &["config", "user.email", "test@example.invalid"]);
    std::fs::write(dir.join("README.md"), "hello\n").unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "init"]);
}

/// A thread turn that edits, commits and reports done.
pub fn work_script(file: &str, summary: &str) -> Value {
    serde_json::json!([
        {"text": "Working on it.", "delay_ms": 5},
        {"fs": {"write": file, "content": "ok\n"}},
        {"git_commit": format!("add {file}")},
        {"report": {"status": "done", "summary": summary, "verify": "tests: ok"}}
    ])
}

impl H {
    /// Boot a hub over a fresh home with one project ("Demo") that has one repository ("demo").
    pub fn new(tag: &str, rules: Value) -> H {
        Self::with_config(tag, rules, |_| {})
    }

    pub fn with_config(tag: &str, rules: Value, tweak: impl FnOnce(&mut Config)) -> H {
        Self::boot(tag, rules, tweak, None)
    }

    /// A hub with an idle probe: the person's last input was at `input` on the fake clock (T0 to
    /// begin with). [`H::away`] and [`H::back`] move it.
    pub fn with_presence(tag: &str, rules: Value, tweak: impl FnOnce(&mut Config)) -> H {
        Self::boot(tag, rules, tweak, Some(Arc::new(AtomicI64::new(T0))))
    }

    /// The person leaves: the clock moves past the away threshold with no input.
    pub fn away(&self, secs: i64) {
        self.advance(secs);
    }

    /// The person is back: input now.
    pub fn back(&self) {
        if let Some(i) = &self.input {
            i.store(self.clock.load(Ordering::SeqCst), Ordering::SeqCst);
        }
    }

    fn boot(tag: &str, rules: Value, tweak: impl FnOnce(&mut Config), input: Option<Arc<AtomicI64>>) -> H {
        let root = temp_dir(tag);
        let (home, repo, log, scenario) = (root.join("home"), root.join("demo"), root.join("fakelog"), root.join("scenario.json"));
        init_repo(&repo);
        std::fs::create_dir_all(&log).unwrap();
        std::fs::write(&scenario, serde_json::to_string_pretty(&serde_json::json!({ "rules": rules })).unwrap()).unwrap();
        let store = Store::new(&home);
        let mut cfg = Config { worktree_root: Some(root.join("worktrees").to_string_lossy().into_owned()), keep_awake: false, coordinator_timeout_secs: 20, ..Config::default() };
        cfg.default_coordinator.model = "haiku".into();
        cfg.default_threads.model = "haiku".into();
        tweak(&mut cfg);
        store.save_config(&cfg).unwrap();
        let clock = Arc::new(AtomicI64::new(T0));
        let (hub, rx) = Self::spawn(&home, &scenario, &log, &clock, input.as_ref());
        let mut h = H { home, repo: repo.clone(), log, scenario, store, hub, rx, events: Vec::new(), clock, slug: "demo".into(), input };
        h.hub.send(Command::CreateProject { name: "Demo".into(), goal: "Test goal".into(), repos: vec![repo], files: vec![], explore: false });
        h.wait("project created", 10.0, |h| h.store.load_project("demo").is_ok());
        h
    }

    fn spawn(home: &Path, scenario: &Path, log: &Path, clock: &Arc<AtomicI64>, input: Option<&Arc<AtomicI64>>) -> (HubHandle, Receiver<UiEvent>) {
        let claude = Arc::new(loom_engine::claude::Claude::at(loom_fakeagent::bin_path()));
        let provider = Arc::new(WithEnv::new(claude, &[("FAKEAGENT_SCENARIO", &scenario.to_string_lossy()), ("FAKEAGENT_LOG", &log.to_string_lossy())]));
        let env = [("FAKEAGENT_SCENARIO", &*scenario.to_string_lossy()), ("FAKEAGENT_LOG", &*log.to_string_lossy())];
        let pi: Arc<dyn loom_engine::Provider> = Arc::new(WithEnv::new(Arc::new(loom_engine::pi::Pi::at(loom_fakeagent::bin_path())), &env));
        let (sink, rx) = hub::channel_sink();
        let mut opts = HubOptions::new(home, sink);
        let mut providers: Vec<Arc<dyn loom_engine::Provider>> = vec![provider, pi];
        if Store::new(home).load_config().default_threads.provider == "codex" {
            let codex = Arc::new(loom_engine::codex::Codex::at(loom_fakeagent::bin_path()));
            providers.push(Arc::new(WithEnv::new(codex, &env)));
        }
        opts.providers = Some(providers);
        opts.tick = Duration::from_millis(20);
        let c = clock.clone();
        opts.clock = Some(Arc::new(move || c.load(Ordering::SeqCst)));
        if let Some(input) = input {
            let (c, i) = (clock.clone(), input.clone());
            opts.idle = Some(Arc::new(move || Some((c.load(Ordering::SeqCst) - i.load(Ordering::SeqCst)).max(0) as u64)));
        }
        (hub::spawn(opts), rx)
    }

    /// Stop the hub (as quitting the app does) and start a new one over the same home.
    pub fn restart(&mut self) {
        self.hub.shutdown();
        let (hub, rx) = Self::spawn(&self.home, &self.scenario, &self.log, &self.clock, self.input.as_ref());
        self.hub = hub;
        self.rx = rx;
        self.events.clear();
    }

    /// Use the real time as the clock's base (for checks against times the fake CLI reports).
    pub fn wall_clock(&self) {
        self.clock.store(loom_core::now(), Ordering::SeqCst);
    }

    pub fn advance(&self, secs: i64) {
        self.clock.fetch_add(secs, Ordering::SeqCst);
    }

    pub fn drain(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            self.events.push(ev);
        }
    }

    pub fn wait(&mut self, what: &str, secs: f64, pred: impl Fn(&H) -> bool) {
        let deadline = Instant::now() + Duration::from_secs_f64(secs);
        loop {
            self.drain();
            if pred(self) {
                return;
            }
            if Instant::now() > deadline {
                panic!("timed out waiting for: {what}\n{}", self.dump());
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    pub fn dump(&self) -> String {
        let threads: Vec<String> = self.threads().iter().map(|t| format!("{} {:?} [{}] turns={} report={:?}", t.id, t.state, t.reason, t.turns, t.last_report)).collect();
        let conv: Vec<String> = self.conv().iter().map(|e| format!("{} {} {:?} {} items={}", e.n, e.kind, e.text, e.status, e.items.len())).collect();
        let calls: Vec<String> = self.calls().iter().map(|c| format!("#{} role={} resume={} turns={}", c["n"], c["role"], c["resume"], c["turns"])).collect();
        format!("threads:\n  {}\nconversation:\n  {}\nfakeagent calls:\n  {}", threads.join("\n  "), conv.join("\n  "), calls.join("\n  "))
    }

    pub fn send(&self, text: &str) {
        self.hub.send(Command::SendUser { slug: self.slug.clone(), text: text.into() });
    }
    pub fn send_thread(&self, tid: &str, text: &str) {
        self.hub.send(Command::SendThread { slug: self.slug.clone(), tid: tid.into(), text: text.into() });
    }
    pub fn cmd(&self, c: Command) {
        self.hub.send(c);
    }

    pub fn project(&self) -> Project {
        self.store.load_project(&self.slug).unwrap()
    }
    pub fn threads(&self) -> Vec<ThreadMeta> {
        self.store.list_threads(&self.slug)
    }
    pub fn thread(&self, tid: &str) -> Option<ThreadMeta> {
        self.store.load_thread(&self.slug, tid).ok()
    }
    pub fn state(&self, tid: &str) -> Option<ThreadState> {
        self.thread(tid).map(|t| t.state)
    }
    pub fn conv(&self) -> Vec<ConvEntry> {
        self.store.conversation(&self.slug)
    }
    pub fn conv_has(&self, kind: &str, needle: &str) -> bool {
        self.conv().iter().any(|e| e.kind == kind && e.text.contains(needle))
    }
    pub fn transcript(&self, tid: &str) -> Vec<TranscriptItem> {
        self.store.transcript(&self.slug, tid)
    }
    pub fn usage(&self) -> Vec<UsageRow> {
        self.store.usage(&self.slug)
    }
    /// What the app actually sent to the CLI.
    pub fn calls(&self) -> Vec<Value> {
        loom_fakeagent::invocations(&self.log)
    }
    pub fn thread_calls(&self, tid: &str) -> Vec<Value> {
        self.calls().into_iter().filter(|c| c["env"]["LOOM_THREAD_ID"] == tid).collect()
    }
    pub fn coordinator_prompts(&self) -> Vec<String> {
        self.calls().into_iter().filter(|c| c["role"] == "coordinator").filter_map(|c| c["prompt"].as_str().map(str::to_owned)).collect()
    }
    pub fn toasts(&self) -> Vec<String> {
        self.events.iter().filter_map(|e| if let UiEvent::Toast(t) = e { Some(t.clone()) } else { None }).collect()
    }
    pub fn memory(&self) -> loom_core::memory::Memory {
        loom_core::memory::Memory::new(self.store.memory_dir(&self.slug))
    }
    /// Wait until the coordinator has nothing running or queued.
    pub fn settle(&mut self) {
        std::thread::sleep(Duration::from_millis(60));
        self.wait("coordinator idle", 15.0, |h| !h.events.iter().rev().find_map(|e| if let UiEvent::CoordState { busy, .. } = e { Some(*busy) } else { None }).unwrap_or(false));
    }
}

impl Drop for H {
    fn drop(&mut self) {
        self.hub.shutdown();
    }
}

pub fn start(title: &str, prompt: &str) -> Value {
    serde_json::json!({"type": "start_thread", "title": title, "prompt": prompt, "repo": "demo", "kind": "code"})
}

pub fn coord(contains: &str, say: &str, actions: Value) -> Value {
    // Matches the event body only: the prompt also carries earlier messages as history.
    serde_json::json!({"when": {"role": "coordinator", "event_contains": contains}, "envelope": {"say": say, "actions": actions}})
}

pub fn quiet_reports() -> Value {
    serde_json::json!({"when": {"role": "coordinator", "event": "thread_reports"}, "envelope": {"say": "", "actions": []}})
}

pub fn thread_rule(contains: &str, script: Value) -> Value {
    serde_json::json!({"when": {"role": "thread", "contains": contains}, "script": script})
}
