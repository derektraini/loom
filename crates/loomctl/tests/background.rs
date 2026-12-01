//! `loomctl background tick` end to end: a schedule whose window passed while Loom was closed is
//! fired once by the windowless runner (against `fakeagent`), which then stops on its own.

use loom_core::background::{self, HubLock};
use loom_core::hub::{self, Command, HubOptions};
use loom_core::model::*;
use loom_core::store::Store;
use loom_engine::testing::WithEnv;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Fx {
    root: PathBuf,
    home: PathBuf,
    scenario: PathBuf,
    log: PathBuf,
    store: Store,
}

fn git(dir: &Path, args: &[&str]) {
    let out = loom_engine::proc::output_locked(std::process::Command::new("git").arg("-C").arg(dir).args(args)).unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

impl Fx {
    /// A home with one project ("demo") and one weekly schedule, made by a real hub that has quit.
    fn new(tag: &str) -> Fx {
        Self::with_thread(tag, json!([{"text": "Writing.", "delay_ms": 5}, {"report": {"status": "done", "summary": "Report written"}}]))
    }

    fn with_thread(tag: &str, script: serde_json::Value) -> Fx {
        let root = std::env::temp_dir().join(format!("loomctl-bg-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (home, repo, log, scenario) = (root.join("home"), root.join("demo"), root.join("fakelog"), root.join("scenario.json"));
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&log).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.name", "Test"]);
        git(&repo, &["config", "user.email", "test@example.invalid"]);
        std::fs::write(repo.join("README.md"), "hello\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "-m", "init"]);
        let rules = json!([
            {"when": {"role": "coordinator", "event": "schedule_fired"}, "envelope": {"say": "Running the weekly report.", "actions": [{"type": "start_thread", "title": "Weekly report", "prompt": "write the report", "repo": null, "kind": "research"}]}},
            {"when": {"role": "coordinator", "event": "thread_reports"}, "envelope": {"say": "", "actions": []}},
            {"when": {"role": "thread", "contains": "write the report"}, "script": script},
        ]);
        std::fs::write(&scenario, serde_json::to_string(&json!({ "rules": rules })).unwrap()).unwrap();
        let store = Store::new(&home);
        let mut cfg = Config { worktree_root: Some(root.join("worktrees").to_string_lossy().into_owned()), keep_awake: false, coordinator_timeout_secs: 20, background_schedules: true, ..Config::default() };
        cfg.default_coordinator.model = "haiku".into();
        cfg.default_threads.model = "haiku".into();
        store.save_config(&cfg).unwrap();

        let fx = Fx { root, home, scenario, log, store };
        let env = [("FAKEAGENT_SCENARIO", fx.scenario.to_string_lossy().into_owned()), ("FAKEAGENT_LOG", fx.log.to_string_lossy().into_owned())];
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let claude: Arc<dyn loom_engine::Provider> = Arc::new(WithEnv::new(Arc::new(loom_engine::claude::Claude::at(loom_fakeagent::bin_path())), &env));
        let (sink, _rx) = hub::channel_sink();
        let mut opts = HubOptions::new(&fx.home, sink);
        opts.providers = Some(vec![claude]);
        let h = hub::spawn(opts);
        h.send(Command::CreateProject { name: "Demo".into(), goal: "Test goal".into(), repos: vec![repo], files: vec![], explore: false });
        fx.wait("project created", 10, || fx.store.load_project("demo").is_ok());
        h.send(Command::AddSchedule { slug: "demo".into(), title: "Weekly report".into(), prompt: "List outdated dependencies".into(), cron: "0 9 * * 1".into() });
        fx.wait("schedule saved", 10, || fx.store.schedules("demo").len() == 1);
        h.shutdown();
        fx
    }

    fn wait(&self, what: &str, secs: u64, pred: impl Fn() -> bool) {
        let t = Instant::now();
        while !pred() {
            assert!(t.elapsed() < Duration::from_secs(secs), "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The window passed an hour ago, while nothing was running.
    fn make_due(&self) {
        let mut all = self.store.schedules("demo");
        all[0].next_run = Some(loom_core::now() - 3600);
        self.store.save_schedules("demo", &all).unwrap();
    }

    fn loomctl(&self, args: &[&str]) -> std::process::Command {
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_loomctl"));
        c.args(args)
            .arg("--home")
            .arg(&self.home)
            // The launchd plist goes under this HOME, never the real one.
            .env("HOME", &self.root)
            .env("LOOM_CLAUDE_BIN", loom_fakeagent::bin_path())
            .env("LOOM_PI_BIN", self.root.join("no-pi-here"))
            .env("LOOM_NO_LOGIN_SHELL", "1")
            .env("FAKEAGENT_SCENARIO", &self.scenario)
            .env("FAKEAGENT_LOG", &self.log)
            .env_remove("LOOM_ROLE");
        c
    }

    /// Run `tick` with a deadline; returns (seconds taken, stdout).
    fn tick(&self) -> (f64, String) {
        self.tick_with(&[], || {})
    }

    /// `during` runs once the runner is started (the runner's stdout is collected at the end).
    fn tick_with(&self, extra: &[&str], during: impl FnOnce()) -> (f64, String) {
        let t = Instant::now();
        let mut args = vec!["background", "tick", "--max-minutes", "1"];
        args.extend_from_slice(extra);
        let mut child = self.loomctl(&args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        during();
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                let out = child.wait_with_output().unwrap();
                assert!(status.success(), "tick failed: {}", String::from_utf8_lossy(&out.stderr));
                return (t.elapsed().as_secs_f64(), String::from_utf8_lossy(&out.stdout).into_owned());
            }
            if t.elapsed() > Duration::from_secs(90) {
                let _ = child.kill();
                panic!("tick did not stop on its own");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn coordinator_prompts(&self) -> Vec<String> {
        loom_fakeagent::invocations(&self.log).into_iter().filter(|c| c["role"] == "coordinator").filter_map(|c| c["prompt"].as_str().map(str::to_owned)).collect()
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

#[test]
fn a_missed_schedule_runs_once_while_loom_is_closed_and_the_runner_stops_by_itself() {
    let fx = Fx::new("run");
    // Nothing due: the tick only reads the schedules and leaves.
    let (secs, out) = fx.tick();
    assert!(secs < 5.0 && out.is_empty(), "{secs}s: {out}");
    assert!(fx.coordinator_prompts().is_empty());

    fx.make_due();
    let before = loom_core::now();
    let (_, out) = fx.tick();
    assert!(out.contains("running \"Weekly report\" (Demo)"), "{out}");
    assert!(out.contains("finished"), "{out}");
    let s = fx.store.schedules("demo")[0].clone();
    assert!(s.last_run.is_some_and(|t| t >= before), "{s:?}");
    assert!(s.next_run.is_some_and(|t| t > loom_core::now()), "the next window is in the future: {s:?}");
    let prompts = fx.coordinator_prompts();
    assert_eq!(prompts.iter().filter(|p| p.contains("<event type=\"schedule_fired\">")).count(), 1, "fired once");
    assert!(prompts.iter().any(|p| p.contains("List outdated dependencies")));
    let threads = fx.store.list_threads("demo");
    assert_eq!(threads.len(), 1, "{threads:?}");
    assert!(!matches!(threads[0].state, ThreadState::Queued | ThreadState::Working | ThreadState::Landing), "the runner waited for the thread: {:?}", threads[0].state);
    assert!(!background::is_locked(&fx.home), "the lock is released");

    // Right after: nothing is due again, so nothing runs.
    let (_, out) = fx.tick();
    assert!(out.is_empty(), "{out}");
    assert_eq!(fx.store.list_threads("demo").len(), 1);
}

#[test]
fn the_runner_leaves_a_home_another_hub_owns_and_does_nothing_when_turned_off() {
    let fx = Fx::new("busy");
    fx.make_due();
    let before = fx.store.schedules("demo")[0].clone();
    {
        // The app is open: its own hub fires the schedule, the runner stays out.
        let _app = HubLock::try_acquire(&fx.home, background::ROLE_APP).unwrap().unwrap();
        let (secs, out) = fx.tick();
        assert!(secs < 5.0 && out.is_empty(), "{secs}s: {out}");
    }
    let mut cfg = fx.store.load_config();
    cfg.background_schedules = false;
    fx.store.save_config(&cfg).unwrap();
    let (_, out) = fx.tick();
    assert!(out.is_empty(), "{out}");
    assert_eq!(fx.store.schedules("demo")[0], before, "nothing fired");
    assert!(fx.coordinator_prompts().is_empty());
}

#[test]
fn on_and_off_write_and_remove_the_agent() {
    let fx = Fx::new("agent");
    let plist = fx.root.join("Library/LaunchAgents").join(format!("{}.plist", background::AGENT_LABEL));
    let mut cfg = fx.store.load_config();
    cfg.background_schedules = false;
    fx.store.save_config(&cfg).unwrap();
    let out = fx.loomctl(&["background", "on"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(fx.store.load_config().background_schedules);
    let text = std::fs::read_to_string(&plist).unwrap();
    assert!(text.contains(env!("CARGO_BIN_EXE_loomctl")) || text.contains("loomctl</string>"), "{text}");
    assert!(text.contains(&*fx.home.to_string_lossy()), "{text}");
    let status = String::from_utf8_lossy(&fx.loomctl(&["background", "status"]).output().unwrap().stdout).into_owned();
    assert!(status.contains("background schedules: on") && status.contains("launchd agent: installed") && status.contains("Weekly report"), "{status}");
    let out = fx.loomctl(&["background", "off"]).output().unwrap();
    assert!(out.status.success());
    assert!(!plist.exists());
    assert!(!fx.store.load_config().background_schedules);
}

#[test]
fn opening_loom_during_a_background_run_makes_the_runner_hand_over() {
    // A thread that would work for about 30 s.
    let fx = Fx::with_thread("handoff", json!([{"text": "Working.", "delay_ms": 500, "repeat": 60}, {"report": {"status": "done", "summary": "Report written"}}]));
    fx.make_due();
    let mut asked = Instant::now();
    let (_, out) = fx.tick_with(&["--handoff-grace", "3"], || {
        fx.wait("the scheduled thread is working", 20, || fx.store.list_threads("demo").first().is_some_and(|t| t.state == ThreadState::Working));
        // What a waiting app writes (`background::acquire_waiting`).
        std::fs::write(background::handoff_path(&fx.home), "1").unwrap();
        asked = Instant::now();
    });
    let took = asked.elapsed();
    assert!(out.contains("handed over to the app (work in flight was interrupted)"), "{out}");
    assert!(took < Duration::from_secs(12), "handed over within the grace period, not at the end of the work: {took:?}");
    assert!(!background::is_locked(&fx.home));
    // The app's hub then takes the home and reconciles the cut-off turn as after any quit.
    let (sink, _rx) = hub::channel_sink();
    let h = hub::spawn(HubOptions::new(&fx.home, sink));
    fx.wait("the app took the home and cleared the request", 10, || !background::handoff_path(&fx.home).exists());
    fx.wait("the interrupted thread is reconciled", 10, || fx.store.list_threads("demo").first().is_some_and(|t| t.state != ThreadState::Working));
    h.shutdown();
}
