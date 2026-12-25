#![cfg(test)]
//! L2 harness: a real hub, the real pi adapter (the only provider), the `fakeagent` binary, a temp
//! git repo and a fake clock. Assertions read disk state (the source of truth) and the fake CLI's
//! invocation log.
#![allow(dead_code, reason = "each test binary includes this module and uses part of it")]

use loom_core::clock::{Clock, MonoInstant};
use loom_core::hub::{self, Command, HubHandle, HubOptions, SendMode, UiEvent};
use loom_core::model::*;
use loom_core::store::Store;
use loom_engine::testing::WithEnv;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

pub const T0: i64 = 1_800_000_000;

/// Wall-overridden clock for existing L2 integration tests that advance Unix seconds via
/// `Arc<AtomicI64>` while letting short monotonic debounces tick naturally.
pub struct WallClock {
    unix: Arc<AtomicI64>,
    epoch: Instant,
}

impl WallClock {
    pub fn new(unix: Arc<AtomicI64>) -> WallClock {
        WallClock { unix, epoch: Instant::now() }
    }
}

impl Clock for WallClock {
    fn now_unix(&self) -> i64 {
        self.unix.load(Ordering::SeqCst)
    }

    fn monotonic(&self) -> MonoInstant {
        MonoInstant::from_duration(self.epoch.elapsed())
    }
}

/// Every wait deadline is multiplied by this: waits poll, so a passing test never waits longer,
/// but a loaded machine (the gate, parallel test binaries) no longer turns slowness into a
/// failure. `LOOM_TEST_TIMEOUT_SCALE` overrides it; set it to 1 to see the authored deadlines.
pub fn timeout_scale() -> f64 {
    std::env::var("LOOM_TEST_TIMEOUT_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(3.0)
}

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
    /// With [`H::with_gh_bin`]: explicit `gh` binary path injected into `HubOptions`.
    pub gh_bin: Option<PathBuf>,
    /// With [`H::with_caffeinate_bin`]: explicit `caffeinate` binary path injected into `HubOptions`.
    pub caffeinate_bin: Option<PathBuf>,
    /// Set by [`H::send`]: the event index when the last user message went out, so [`H::settle`]
    /// waits for that message's coordinator turn instead of guessing with a sleep.
    pub sent_mark: Option<usize>,
}

pub fn temp_dir(tag: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let base = std::env::var("LOOM_TEST_TMP").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    let p = base.join(format!("loom-hub-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).expect("create temp test dir");
    std::fs::canonicalize(&p).expect("canonicalize temp test dir")
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    // In the same process as a hub: spawns are serialized (`loom_engine::proc::spawn_locked`).
    let out = loom_engine::proc::output_locked(
        std::process::Command::new("git").arg("-C").arg(dir).args(args).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1"),
    )
    .expect("run git command");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// A repository with one commit, built once per test binary. Each test copies it instead of
/// spawning six git processes.
fn template_repo() -> &'static Path {
    static TEMPLATE: OnceLock<PathBuf> = OnceLock::new();
    TEMPLATE.get_or_init(|| {
        let dir = temp_dir("template");
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["config", "user.name", "Test"]);
        git(&dir, &["config", "user.email", "test@example.invalid"]);
        git(&dir, &["config", "commit.gpgsign", "false"]);
        // No background maintenance: it leaves `objects/maintenance.lock` for a moment, and a
        // copy that meets the file as it goes fails.
        git(&dir, &["config", "maintenance.auto", "false"]);
        git(&dir, &["config", "gc.auto", "0"]);
        std::fs::write(dir.join("README.md"), "hello\n").expect("write template README.md");
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "init"]);
        dir
    })
}

/// Copy a directory tree. Lock files stay behind: they belong to a git process that is running
/// now, not to the repository.
fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create target dir");
    for entry in std::fs::read_dir(from).expect("read source dir") {
        let entry = entry.expect("read dir entry");
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        if src.extension().is_some_and(|e| e == "lock") {
            continue;
        }
        if entry.file_type().expect("read entry file type").is_dir() {
            copy_dir(&src, &dst);
        } else {
            std::fs::copy(&src, &dst).expect("copy file");
        }
    }
}

pub fn init_repo(dir: &Path) {
    copy_dir(template_repo(), dir);
}

/// Holds a fake CLI turn open until the test says so, instead of for a guessed time: a passing test
/// waits only as long as it needs, and a loaded machine cannot end the turn early. Give
/// [`Gate::path`] to a `wait_for` rule or step, or to a tool's `run_until`.
pub struct Gate(PathBuf);

impl Gate {
    pub fn new(tag: &str) -> Gate {
        Gate(temp_dir(tag).join("open"))
    }

    pub fn path(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }

    pub fn open(&self) {
        std::fs::write(&self.0, "").expect("open the gate");
    }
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
        Self::boot(tag, rules, tweak, None, None, None, None)
    }

    /// A hub that uses an explicit `gh` binary path instead of process-wide `LOOM_GH_BIN`.
    pub fn with_gh_bin(tag: &str, rules: Value, gh_bin: PathBuf) -> H {
        Self::boot(tag, rules, |_| {}, None, Some(gh_bin), None, None)
    }

    /// A hub that uses an explicit `pi` binary path (e.g. a wrapper script).
    pub fn with_pi_bin(tag: &str, rules: Value, pi_bin: PathBuf) -> H {
        Self::boot(tag, rules, |_| {}, None, None, Some(pi_bin), None)
    }

    /// A hub that uses an explicit `caffeinate` binary path (sandbox-safe keep-awake tests).
    pub fn with_caffeinate_bin(tag: &str, rules: Value, tweak: impl FnOnce(&mut Config), caffeinate_bin: PathBuf) -> H {
        Self::boot(tag, rules, tweak, None, None, None, Some(caffeinate_bin))
    }

    /// A hub with an idle probe: the person's last input was at `input` on the fake clock (T0 to
    /// begin with). [`H::away`] and [`H::back`] move it.
    pub fn with_presence(tag: &str, rules: Value, tweak: impl FnOnce(&mut Config)) -> H {
        Self::boot(tag, rules, tweak, Some(Arc::new(AtomicI64::new(T0))), None, None, None)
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

    fn boot(tag: &str, rules: Value, tweak: impl FnOnce(&mut Config), input: Option<Arc<AtomicI64>>, gh_bin: Option<PathBuf>, pi_bin: Option<PathBuf>, caffeinate_bin: Option<PathBuf>) -> H {
        let root = temp_dir(tag);
        let (home, repo, log, scenario) = (root.join("home"), root.join("demo"), root.join("fakelog"), root.join("scenario.json"));
        init_repo(&repo);
        std::fs::create_dir_all(&log).expect("create fakeagent log dir");
        std::fs::write(&scenario, serde_json::to_string_pretty(&serde_json::json!({ "rules": rules })).expect("serialize scenario")).expect("write scenario.json");
        let store = Store::new(&home);
        let mut cfg = Config { worktree_root: Some(root.join("worktrees").to_string_lossy().into_owned()), keep_awake: false, coordinator_timeout_secs: 20, ..Config::default() };
        cfg.default_coordinator.model = "haiku".into();
        cfg.default_threads.model = "haiku".into();
        cfg.default_advisor_review = AdvisorReview::Off;
        tweak(&mut cfg);
        store.save_config(&cfg).expect("save test config");
        let clock = Arc::new(AtomicI64::new(T0));
        let (hub, rx) = Self::spawn(&home, &scenario, &log, &clock, input.as_ref(), gh_bin.clone(), pi_bin.as_deref(), caffeinate_bin.clone());
        let mut h = H { home, repo: repo.clone(), log, scenario, store, hub, rx, events: Vec::new(), clock, slug: "demo".into(), input, gh_bin, caffeinate_bin, sent_mark: None };
        h.hub.send(Command::CreateProject { name: "Demo".into(), goal: "Test goal".into(), repos: vec![repo], files: vec![], explore: false });
        h.wait("project created", 10.0, |h| h.store.load_project("demo").is_ok());
        h
    }

    #[expect(clippy::too_many_arguments, reason = "each argument is an independent input; a parameter type comes with the type cuts")]
    fn spawn(home: &Path, scenario: &Path, log: &Path, clock: &Arc<AtomicI64>, input: Option<&Arc<AtomicI64>>, gh_bin: Option<PathBuf>, pi_bin: Option<&Path>, caffeinate_bin: Option<PathBuf>) -> (HubHandle, Receiver<UiEvent>) {
        let env = [("FAKEAGENT_SCENARIO", &*scenario.to_string_lossy()), ("FAKEAGENT_LOG", &*log.to_string_lossy())];
        let pi_path = pi_bin.map(Path::to_path_buf).unwrap_or_else(loom_fakeagent::bin_path);
        let pi: Arc<dyn loom_engine::Provider> = Arc::new(WithEnv::new(Arc::new(loom_engine::pi::Pi::at(pi_path)), &env));
        let (sink, rx) = hub::channel_sink();
        let mut opts = HubOptions::new(home, sink);
        opts.providers = Some(vec![pi]);
        opts.tick = Duration::from_millis(10);
        opts.report_debounce = Duration::from_millis(50);
        opts.mergeable_poll_delays = vec![Duration::from_millis(25), Duration::from_millis(25), Duration::from_millis(25)];
        opts.gh_bin = gh_bin;
        opts.caffeinate_bin = caffeinate_bin;
        opts.clock = Some(Arc::new(WallClock::new(clock.clone())));
        if let Some(input) = input {
            let (c, i) = (clock.clone(), input.clone());
            opts.idle = Some(Arc::new(move || Some((c.load(Ordering::SeqCst) - i.load(Ordering::SeqCst)).max(0) as u64)));
        }
        (hub::spawn(opts), rx)
    }

    /// Stop the hub (as quitting the app does) and start a new one over the same home.
    pub fn restart(&mut self) {
        self.hub.shutdown();
        let (hub, rx) = Self::spawn(&self.home, &self.scenario, &self.log, &self.clock, self.input.as_ref(), self.gh_bin.clone(), None, self.caffeinate_bin.clone());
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
        let deadline = Instant::now() + Duration::from_secs_f64(secs * timeout_scale());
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
        let threads: Vec<String> = self.threads().iter().map(|t| format!("{} {:?} [{}] turns={} report={:?}", t.id, t.state, t.reason(), t.turns, t.last_report)).collect();
        let conv: Vec<String> = self.conv().iter().map(|e| format!("{} {} {:?} {} items={}", e.n, e.kind(), e.text(), e.status(), e.items().len())).collect();
        let calls: Vec<String> = self.calls().iter().map(|c| format!("#{} role={} resume={} turns={}", c["n"], c["role"], c["resume"], c["turns"])).collect();
        format!("threads:\n  {}\nconversation:\n  {}\nfakeagent calls:\n  {}", threads.join("\n  "), conv.join("\n  "), calls.join("\n  "))
    }

    pub fn send(&mut self, text: &str) {
        self.drain();
        self.sent_mark = Some(self.events.len());
        self.hub.send(Command::Send { slug: self.slug.clone(), target: Target::Coordinator, text: text.into(), mode: SendMode::Now });
    }
    pub fn send_thread(&self, tid: &str, text: &str) {
        self.hub.send(Command::Send { slug: self.slug.clone(), target: Target::Thread(tid.into()), text: text.into(), mode: SendMode::Now });
    }
    pub fn cmd(&self, c: Command) {
        self.hub.send(c);
    }

    pub fn project(&self) -> Project {
        self.store.load_project(&self.slug).expect("load test project")
    }
    /// The project's settings with the Loom defaults (`config.json`) filled in.
    pub fn eff(&self) -> loom_core::model::Settings {
        self.project().effective(&self.store.load_config().project_defaults())
    }
    pub fn threads(&self) -> Vec<ThreadMeta> {
        self.store.list_threads(&self.slug)
    }
    pub fn thread(&self, tid: &str) -> Option<ThreadMeta> {
        self.store.load_thread(&self.slug, tid).ok()
    }
    pub fn state(&self, tid: &str) -> Option<StateKind> {
        self.thread(tid).map(|t| t.state.kind())
    }
    pub fn conv(&self) -> Vec<ConvEntry> {
        self.store.conversation(&self.slug)
    }
    pub fn conv_has(&self, kind: &str, needle: &str) -> bool {
        self.conv().iter().any(|e| e.kind() == kind && e.text().contains(needle))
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
    /// The text of every turn a thread was sent, across its processes.
    pub fn thread_turns(&self, tid: &str) -> Vec<String> {
        self.thread_calls(tid).iter().flat_map(|c| c["turns"].as_array().cloned().unwrap_or_default()).filter_map(|s| s["text"].as_str().map(str::to_owned)).collect()
    }
    pub fn coordinator_prompts(&self) -> Vec<String> {
        self.calls()
            .into_iter()
            .filter(|c| c["role"] == "coordinator")
            .filter_map(|c| {
                let prompt = c["prompt"].as_str()?;
                Some(match c["system_prompt"].as_str() {
                    Some(sys) => {
                        let ctx = sys
                            .strip_prefix(loom_core::coordinator::prompt::SYSTEM)
                            .map(|s| s.trim_start_matches('\n'))
                            .unwrap_or(sys);
                        if ctx.is_empty() { prompt.to_owned() } else { format!("{ctx}{prompt}") }
                    }
                    None => prompt.to_owned(),
                })
            })
            .collect()
    }
    pub fn toasts(&self) -> Vec<String> {
        self.events.iter().filter_map(|e| if let UiEvent::Toast(t) = e { Some(t.clone()) } else { None }).collect()
    }
    pub fn memory(&self) -> loom_core::memory::Memory {
        loom_core::memory::Memory::new(self.store.memory_dir(&self.slug))
    }
    /// Wait until the hub has finished reacting: after [`H::send`], the coordinator went busy and
    /// idle again since that message; in every case the coordinator is idle and no event arrived
    /// for 60 ms. (A fixed sleep here returned before a loaded hub had even started the turn.)
    pub fn settle(&mut self) {
        fn busy(e: &UiEvent) -> Option<bool> {
            if let UiEvent::CoordState { busy, .. } = e { Some(*busy) } else { None }
        }
        if let Some(mark) = self.sent_mark.take() {
            self.wait("the coordinator turn for the last message", 15.0, |h| {
                let after = &h.events[mark.min(h.events.len())..];
                after.iter().position(|e| busy(e) == Some(true)).is_some_and(|i| after[i..].iter().any(|e| busy(e) == Some(false)))
            });
        }
        let deadline = Instant::now() + Duration::from_secs_f64(15.0 * timeout_scale());
        let (mut seen, mut quiet_since) = (usize::MAX, Instant::now());
        loop {
            self.drain();
            if self.events.len() != seen {
                seen = self.events.len();
                quiet_since = Instant::now();
            }
            let idle = !self.events.iter().rev().find_map(busy).unwrap_or(false);
            if idle && quiet_since.elapsed() >= Duration::from_millis(60) {
                return;
            }
            if Instant::now() > deadline {
                panic!("timed out waiting for: the hub to settle\n{}", self.dump());
            }
            std::thread::sleep(Duration::from_millis(15));
        }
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

/// The user messages the processes in `calls` received on stdin, in order: pi's `prompt`, `steer`
/// and `follow_up` records (`type` says which; `message` is the text).
pub fn sent_records(calls: &[Value]) -> Vec<Value> {
    calls.iter().flat_map(|c| c["stdin"].as_array().cloned().unwrap_or_default()).filter(|l| matches!(l["type"].as_str(), Some("prompt" | "steer" | "follow_up"))).collect()
}

/// The text of each user message in [`sent_records`].
pub fn sent_texts(calls: &[Value]) -> Vec<String> {
    sent_records(calls).iter().map(|l| l["message"].as_str().unwrap_or_default().to_owned()).collect()
}

/// What Loom answered to each gate (tool permission or AskUserQuestion) in `calls`, in order: the
/// decoded JSON `value` of pi's `extension_ui_response` (`{"allow":bool,"reason"?}` for a tool,
/// `{"answers":{..}}` or `{"skipped":true,"message"}` for a question), or `{"cancelled":true}`.
/// Each also carries `tool`, the gated tool's name.
pub fn gate_responses(calls: &[Value]) -> Vec<Value> {
    calls
        .iter()
        .flat_map(|c| c["permissions"].as_array().cloned().unwrap_or_default())
        .map(|p| {
            let r = &p["response"];
            let mut v = match r["value"].as_str() {
                Some(s) => serde_json::from_str::<Value>(s).unwrap_or_else(|_| serde_json::json!({ "raw": s })),
                None => serde_json::json!({ "cancelled": r["cancelled"].as_bool().unwrap_or(false) }),
            };
            if let Some(o) = v.as_object_mut() {
                o.insert("tool".into(), p["tool"].clone());
            }
            v
        })
        .collect()
}

impl H {
    /// [`sent_texts`] for one thread's processes.
    pub fn thread_sent(&self, tid: &str) -> Vec<String> {
        sent_texts(&self.thread_calls(tid))
    }
    /// [`gate_responses`] for one thread's processes.
    pub fn thread_gates(&self, tid: &str) -> Vec<Value> {
        gate_responses(&self.thread_calls(tid))
    }
}

/// What an earlier Loom's session import left on disk: thread `t-0001` bound to the CLI's own
/// session, working in a folder Loom did not create, with its copied transcript and the closing
/// `import` row. Seed it while the hub is stopped, then restart the hub.
pub fn seed_imported_thread(store: &Store, slug: &str, provider: &str, session_id: &str, cwd: &Path, session_file: Option<&Path>, read_only: Option<&str>) {
    let imported = serde_json::json!({
        "provider": provider, "session_id": session_id, "source": session_file.map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(),
        "at": T0, "items": 2, "read_only": read_only.is_some(), "note": read_only.unwrap_or(""),
        "session_file": session_file.map(|f| f.to_string_lossy().into_owned()),
    });
    let meta: ThreadMeta = serde_json::from_value(serde_json::json!({
        "id": "t-0001", "title": "Write the migration tool", "state": "idle",
        "reason": read_only.map(|n| format!("Read-only import: {n}")).unwrap_or_default(),
        "provider": provider, "native_session_id": session_id, "model": "haiku", "effort": "medium", "kind": "code",
        "repo": "demo", "cwd": cwd, "origin": "import", "created": T0, "updated": T0, "started": true, "prepared": true,
        "imported": imported,
    }))
    .expect("build imported ThreadMeta fixture");
    store.save_thread(slug, &meta).expect("save imported thread fixture");
    let item = |n: u64, body: Item| TranscriptItem { n, ts: T0, body };
    let rows = [
        item(1, Item::User { text: "Write the migration tool. The code word is TULIP-42.".into(), status: Delivery::Sent, steer: None }),
        item(2, Item::Assistant { text: "Noted.".into() }),
        item(3, Item::System { text: format!("Imported from the {provider} CLI's session {session_id}."), mark: None }),
    ];
    loom_core::store::write_rows(&store.transcript_path(slug, "t-0001"), &rows).expect("write imported transcript fixture");
    let mut project = store.load_project(slug).expect("load project for imported thread fixture");
    project.next_thread = 2;
    store.save_project(&project).expect("save project for imported thread fixture");
}

/// A row's fields as they are written on disk, so a test reads the stored shape (`kind`,
/// `status`, ...) without matching each variant. A field the row does not have reads empty.
pub trait OnDisk: serde::Serialize {
    fn json(&self) -> Value {
        serde_json::to_value(self).unwrap_or_default()
    }
    fn field<T: serde::de::DeserializeOwned + Default>(&self, key: &str) -> T {
        self.json().get(key).cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
    }
    fn kind(&self) -> String {
        self.field("kind")
    }
    fn status(&self) -> String {
        self.field("status")
    }
    fn detail(&self) -> String {
        self.field("detail")
    }
    fn id(&self) -> String {
        self.field("id")
    }
    fn tool(&self) -> String {
        self.field("tool")
    }
    fn asked(&self) -> String {
        self.field("asked")
    }
    fn title(&self) -> String {
        self.field("title")
    }
    fn question(&self) -> String {
        self.field("question")
    }
    fn items(&self) -> Vec<Suggestion> {
        self.field("items")
    }
    fn options(&self) -> Vec<loom_core::report::Choice> {
        self.field("options")
    }
    fn recommended(&self) -> Option<usize> {
        self.field("recommended")
    }
    fn picked(&self) -> Option<usize> {
        self.field("picked")
    }
    fn safeguards(&self) -> Vec<loom_core::checks::Receipt> {
        self.field("safeguards")
    }
    fn event(&self) -> String {
        self.field("event")
    }
    fn step(&self) -> String {
        self.field("step")
    }
    fn attachments(&self) -> Vec<String> {
        self.field("attachments")
    }
    fn scope(&self) -> Option<loom_core::scope::ScopeReach> {
        self.field("scope")
    }
}

impl OnDisk for ConvEntry {}
impl OnDisk for TranscriptItem {}
