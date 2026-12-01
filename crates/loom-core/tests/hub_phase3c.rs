//! Phase 3 lane C: Q3 session import, against the fake CLI and fixture session stores in the
//! CLIs' real formats (never the real `~/.claude` or `~/.pi`).
//!
//! The fake CLI is pointed at the same stores (`CLAUDE_CONFIG_DIR`, `PI_CODING_AGENT_DIR`), so a
//! resumed session's record grows exactly as the real CLI's does, and resuming a session the fake
//! never ran works from the record alone: listing, import and true resume are proved end to end.

mod common;
use common::*;
use loom_core::checkpoint::Checkpoint;
use loom_core::hub::{self, Command, HubOptions, UiEvent};
use loom_core::model::ThreadState::*;
use loom_core::model::{ImportRow, ThreadMeta};
use loom_core::store::Store;
use loom_engine::testing::WithEnv;
use loom_fakeagent::native;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

const CLAUDE_ID: &str = "c1a0de00-0000-4000-8000-000000000001";
const WT_ID: &str = "c1a0de00-0000-4000-8000-000000000002";
const SUB_ID: &str = "c1a0de00-0000-4000-8000-000000000003";
const GONE_ID: &str = "c1a0de00-0000-4000-8000-000000000004";
const ELSEWHERE_ID: &str = "c1a0de00-0000-4000-8000-000000000005";
const PI_ID: &str = "01a22a48-0000-7000-8000-00000000000a";
const WORD: &str = "TULIP-42";

/// The hub over a fresh home, with providers whose session stores are the test's own.
struct Fx {
    h: H,
    claude_root: PathBuf,
    pi_root: PathBuf,
}

fn providers(scenario: &Path, log: &Path, claude_root: &Path, pi_root: &Path) -> Vec<Arc<dyn loom_engine::Provider>> {
    let (sc, lg, cr, pr) = (scenario.to_string_lossy().into_owned(), log.to_string_lossy().into_owned(), claude_root.to_string_lossy().into_owned(), pi_root.to_string_lossy().into_owned());
    let claude = Arc::new(loom_engine::claude::Claude::at(loom_fakeagent::bin_path()).with_store(claude_root));
    let pi = Arc::new(loom_engine::pi::Pi::at(loom_fakeagent::bin_path()).with_store(pi_root));
    vec![
        Arc::new(WithEnv::new(claude, &[("FAKEAGENT_SCENARIO", &sc), ("FAKEAGENT_LOG", &lg), ("CLAUDE_CONFIG_DIR", &cr)])),
        Arc::new(WithEnv::new(pi, &[("FAKEAGENT_SCENARIO", &sc), ("FAKEAGENT_LOG", &lg), ("PI_CODING_AGENT_DIR", &pr)])),
    ]
}

fn spawn(home: &Path, scenario: &Path, log: &Path, clock: &Arc<AtomicI64>, claude_root: &Path, pi_root: &Path) -> (hub::HubHandle, std::sync::mpsc::Receiver<UiEvent>) {
    let (sink, rx) = hub::channel_sink();
    let mut opts = HubOptions::new(home, sink);
    opts.providers = Some(providers(scenario, log, claude_root, pi_root));
    opts.tick = Duration::from_millis(20);
    let c = clock.clone();
    opts.clock = Some(Arc::new(move || c.load(Ordering::SeqCst)));
    (hub::spawn(opts), rx)
}

impl Fx {
    fn new(tag: &str, rules: Value) -> Fx {
        let root = temp_dir(tag);
        let (home, repo, log, scenario) = (root.join("home"), root.join("demo"), root.join("fakelog"), root.join("scenario.json"));
        let (claude_root, pi_root) = (root.join("claude-config"), root.join("pi-agent"));
        init_repo(&repo);
        std::fs::create_dir_all(&log).unwrap();
        std::fs::write(&scenario, serde_json::to_string_pretty(&json!({ "rules": rules })).unwrap()).unwrap();
        let store = Store::new(&home);
        let mut cfg = loom_core::model::Config { worktree_root: Some(root.join("worktrees").to_string_lossy().into_owned()), keep_awake: false, coordinator_timeout_secs: 20, ..Default::default() };
        cfg.default_coordinator.model = "haiku".into();
        cfg.default_threads.model = "haiku".into();
        store.save_config(&cfg).unwrap();
        let clock = Arc::new(AtomicI64::new(T0));
        let (hub, rx) = spawn(&home, &scenario, &log, &clock, &claude_root, &pi_root);
        let mut h = H { home, repo: repo.clone(), log, scenario, store, hub, rx, events: Vec::new(), clock, slug: "demo".into(), input: None };
        h.hub.send(Command::CreateProject { name: "Demo".into(), goal: "Test goal".into(), repos: vec![repo], files: vec![], explore: false });
        h.wait("project created", 10.0, |h| h.store.load_project("demo").is_ok());
        Fx { h, claude_root, pi_root }
    }

    /// Quit and relaunch over the same home and stores.
    fn restart(&mut self) {
        self.h.hub.shutdown();
        let (hub, rx) = spawn(&self.h.home, &self.h.scenario, &self.h.log, &self.h.clock, &self.claude_root, &self.pi_root);
        self.h.hub = hub;
        self.h.rx = rx;
        self.h.events.clear();
    }

    fn s(p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }

    /// A claude session "the user made earlier" in `cwd`: two turns, the code word in the first,
    /// $0.25 a turn so far (a cumulative $0.50 in its last cost-state).
    fn claude_session(&self, cwd: &Path, id: &str, first: &str) -> PathBuf {
        native::write_claude_session(&self.claude_root, &Self::s(cwd), id, &[(first, "Noted."), ("Which tests are flaky?", "checkout_total, twice in five runs.")], T0 - 3600, 0.25)
    }

    fn pi_session(&self, cwd: &Path, id: &str, first: &str) -> PathBuf {
        native::write_pi_session(&self.pi_root, &Self::s(cwd), id, &[(first, "OK"), ("And the deadline?", "Friday.")], T0 - 1800, 0.002)
    }

    /// A linked worktree of the repository on its own branch, with one commit (made by the user).
    fn worktree(&self) -> PathBuf {
        let wt = self.h.repo.parent().unwrap().join("demo-spike");
        git(&self.h.repo, &["worktree", "add", "-q", "-b", "spike", &Self::s(&wt)]);
        std::fs::write(wt.join("spike.txt"), "spike\n").unwrap();
        git(&wt, &["add", "-A"]);
        git(&wt, &["commit", "-q", "-m", "spike"]);
        std::fs::canonicalize(wt).unwrap()
    }

    fn list(&mut self) -> Vec<ImportRow> {
        let before = self.h.events.len();
        self.h.cmd(Command::ListImports { slug: "demo".into() });
        self.h.wait("the import list", 15.0, move |h| h.events.iter().skip(before).any(|e| matches!(e, UiEvent::Imports { loading: false, .. })));
        self.h.events.iter().skip(before).rev().find_map(|e| if let UiEvent::Imports { rows, loading: false, .. } = e { Some(rows.clone()) } else { None }).unwrap()
    }

    /// Import a listed session; returns the new thread.
    fn import(&mut self, provider: &str, id: &str, file: &Path) -> ThreadMeta {
        self.h.cmd(Command::ImportSession { slug: "demo".into(), provider: provider.into(), session_id: id.into(), file: file.to_path_buf() });
        let id2 = id.to_owned();
        self.h.wait("the imported thread", 15.0, move |h| h.threads().iter().any(|t| t.imported.as_ref().is_some_and(|i| i.session_id == id2)));
        self.h.threads().into_iter().find(|t| t.imported.as_ref().is_some_and(|i| i.session_id == id)).unwrap()
    }
}

/// Lines in a record file.
fn lines(p: &Path) -> usize {
    std::fs::read_to_string(p).map(|s| s.lines().count()).unwrap_or(0)
}

fn files_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    v.sort();
    v
}

fn argv(c: &Value) -> Vec<String> {
    c["argv"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

fn has_pair(a: &[String], k: &str, v: &str) -> bool {
    a.windows(2).any(|w| w[0] == k && w[1] == v)
}

fn checkpoints(h: &H, tid: &str) -> Vec<Checkpoint> {
    loom_core::store::read_jsonl(&h.store.thread_dir("demo", tid).join("checkpoints.jsonl"))
}

fn turn_done(h: &mut H, tid: &str, n: u32) {
    let tid2 = tid.to_owned();
    h.wait(&format!("turn {n} of {tid}"), 30.0, move |h| h.thread(&tid2).is_some_and(|t| t.turns == n && !matches!(t.state, Working | Queued)) && checkpoints(h, &tid2).iter().any(|c| c.kind == "turn" && c.turn == n));
}

fn rows_for<'a>(rows: &'a [ImportRow], id: &str) -> Option<&'a ImportRow> {
    rows.iter().find(|r| r.session_id == id)
}

#[test]
fn the_import_list_shows_the_projects_cli_sessions_newest_first() {
    let mut fx = Fx::new("q3-list", json!([quiet_reports()]));
    let repo = fx.h.repo.clone();
    let wt = fx.worktree();
    let a = fx.claude_session(&repo, CLAUDE_ID, "Fix the flaky checkout test");
    let b = fx.claude_session(&repo.join("web"), SUB_ID, "Speed up the web build");
    std::fs::create_dir_all(repo.join("web")).unwrap();
    let c = fx.claude_session(&wt, WT_ID, "Spike the new cart");
    let gone = fx.claude_session(&repo.join("old-tool"), GONE_ID, "Write the migration tool");
    fx.claude_session(&repo.parent().unwrap().join("elsewhere"), ELSEWHERE_ID, "Not this project");
    let p = fx.pi_session(&repo, PI_ID, "Draft the release notes");
    // Last active: the pi session, then the worktree, the subfolder, the repo, the gone one.
    for (f, ago) in [(&p, 100u64), (&c, 200), (&b, 300), (&a, 400), (&gone, 500)] {
        std::fs::OpenOptions::new().append(true).open(f).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(ago)).unwrap();
    }
    // A thread Loom runs itself also leaves a record in the store (its worktree is a linked
    // worktree of the repository): it already belongs to Loom and is not offered.
    fx.h.cmd(Command::StartThread { slug: "demo".into(), title: "Loom's own".into(), prompt: "Do a small thing".into(), repo: Some("demo".into()) });
    turn_done(&mut fx.h, "t-0001", 1);
    let own = fx.h.thread("t-0001").unwrap();
    assert!(native::claude_path(&fx.claude_root, &own.cwd, &own.native_session_id).exists(), "the fake CLI recorded Loom's own session in the store");

    let rows = fx.list();
    let ids: Vec<&str> = rows.iter().map(|r| r.session_id.as_str()).collect();
    assert_eq!(ids, [PI_ID, WT_ID, SUB_ID, CLAUDE_ID, GONE_ID], "newest first, this project's repositories only, Loom's own session left out");
    let r = rows_for(&rows, CLAUDE_ID).unwrap();
    assert_eq!((r.provider.as_str(), r.first_prompt.as_str(), r.cwd.as_str(), r.place.as_str(), r.differs, r.resumable), ("claude", "Fix the flaky checkout test", repo.to_str().unwrap(), "main checkout", false, true));
    assert_eq!(r.kind, "resumes the claude session");
    assert!(r.last_active > 0);
    let r = rows_for(&rows, SUB_ID).unwrap();
    assert_eq!((r.place.as_str(), r.differs, r.resumable), ("subfolder", true, true));
    let r = rows_for(&rows, WT_ID).unwrap();
    assert_eq!((r.place.as_str(), r.differs, r.resumable, r.cwd.as_str()), ("linked worktree", true, true, wt.to_str().unwrap()));
    let r = rows_for(&rows, GONE_ID).unwrap();
    assert_eq!((r.resumable, r.kind.as_str()), (false, "read-only: its folder no longer exists"));
    let r = rows_for(&rows, PI_ID).unwrap();
    assert_eq!((r.provider.as_str(), r.resumable, r.kind.as_str(), r.first_prompt.as_str()), ("pi", true, "resumes the pi session", "Draft the release notes"));
    // Listing reads; it never writes.
    assert_eq!(lines(&a), 12);
    // An imported session is not offered again.
    fx.import("claude", CLAUDE_ID, &a);
    let rows = fx.list();
    assert!(rows_for(&rows, CLAUDE_ID).is_none());
    assert_eq!(rows.len(), 4);
}

#[test]
fn an_imported_claude_session_resumes_in_place_and_its_record_grows() {
    let mut fx = Fx::new("q3-claude", json!([quiet_reports(), thread_rule("code word", json!([{"text": format!("The code word is {WORD}.")}, {"report": {"status": "done", "summary": format!("Answered {WORD}")}}]))]));
    let repo = fx.h.repo.clone();
    let file = fx.claude_session(&repo, CLAUDE_ID, &format!("The code word is {WORD}. Remember it."));
    let folder = file.parent().unwrap().to_path_buf();
    let before_files = files_in(&folder);
    let before_lines = lines(&file);

    let t = fx.import("claude", CLAUDE_ID, &file);
    // Bound to the native session: the next spawn is a resume of that id, in its own folder.
    assert_eq!((t.native_session_id.as_str(), t.provider.as_str(), t.started, t.cwd.as_str(), t.origin.as_str()), (CLAUDE_ID, "claude", true, repo.to_str().unwrap(), "import"));
    let imp = t.imported.clone().unwrap();
    assert_eq!((imp.session_id.as_str(), imp.provider.as_str(), imp.read_only, imp.source.as_str()), (CLAUDE_ID, "claude", false, file.to_str().unwrap()));
    assert_eq!(t.state, Idle);
    assert!(t.branch.is_none(), "the main checkout has no branch of the thread's own");
    assert_eq!(t.cost_checkpoint_usd, 0.5, "the usage baseline is the cumulative cost the record holds");
    // Importing by itself sends nothing.
    std::thread::sleep(Duration::from_millis(200));
    assert!(fx.h.calls().is_empty(), "nothing was spawned: {:?}", fx.h.calls());
    assert_eq!(lines(&file), before_lines, "the record is untouched by the import");
    // The transcript renders from the record.
    let tr = fx.h.transcript(&t.id);
    let shown: Vec<(&str, &str)> = tr.iter().map(|i| (i.kind.as_str(), i.text.as_str())).collect();
    assert_eq!(shown[0], ("user", &*format!("The code word is {WORD}. Remember it.")));
    assert_eq!(shown[1], ("assistant", "Noted."));
    assert_eq!(shown[3], ("assistant", "checkout_total, twice in five runs."));
    assert_eq!(tr[4].kind, "import");
    assert!(tr[4].text.contains(CLAUDE_ID) && tr[4].text.contains("continues that same claude session"));
    // Checkpoints begin at the import: the chat only, never the files of a folder Loom did not create.
    let cps = checkpoints(&fx.h, &t.id);
    assert_eq!(cps.len(), 1);
    assert_eq!((cps[0].kind.as_str(), cps[0].transcript_n, cps[0].oid.as_deref()), ("import", 5, None));
    fx.h.wait("the event the UI is sent", 5.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::Checkpoints { tid, files_note: Some(n), .. } if *tid == t.id && n.contains("Loom did not create") && n.contains("never creates, removes or cleans"))));

    // The next message resumes that same session through the CLI's own resume.
    fx.h.send_thread(&t.id, "What is the code word?");
    turn_done(&mut fx.h, &t.id, 1);
    let calls = fx.h.thread_calls(&t.id);
    assert_eq!(calls.len(), 1);
    let a = argv(&calls[0]);
    assert!(has_pair(&a, "--resume", CLAUDE_ID), "resumed by id: {a:?}");
    assert!(!a.iter().any(|x| x == "--session-id" || x.starts_with("--name")), "no new session, no rename: {a:?}");
    assert_eq!(calls[0]["cwd"].as_str(), repo.to_str());
    assert_eq!(calls[0]["resumed_from_record"].as_str(), file.to_str(), "the fake CLI continued the record it found");
    assert_eq!(calls[0]["turns"][0]["turn"], 3, "the session's third user message: a continuation, not a fresh session");
    // True resume: the record for that id grew (with Loom's message), and no other file appeared.
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(lines(&file) > before_lines);
    assert!(text.contains("What is the code word?"));
    assert_eq!(files_in(&folder), before_files, "no new session file");
    let said: String = fx.h.transcript(&t.id).iter().filter(|i| i.kind == "assistant" || i.kind == "report").map(|i| i.text.clone()).collect();
    assert!(said.contains(WORD));
    // The first usage row after the import is this turn's cost only, not the session's $0.50.
    let rows: Vec<_> = fx.h.usage().into_iter().filter(|r| r.thread.as_deref() == Some(t.id.as_str())).collect();
    assert_eq!(rows.len(), 1);
    let cost = rows[0].cost_usd.unwrap();
    assert!((cost - 0.001).abs() < 1e-9, "the new turn's cost only: {cost}");
    // Checkpoints: the import, then the first Loom-run turn.
    let kinds: Vec<String> = checkpoints(&fx.h, &t.id).iter().map(|c| c.kind.clone()).collect();
    assert_eq!(kinds, ["import", "turn"]);
}

#[test]
fn a_session_in_a_linked_worktree_works_there_and_is_reviewable() {
    let mut fx = Fx::new("q3-worktree", json!([quiet_reports()]));
    let wt = fx.worktree();
    let file = fx.claude_session(&wt, WT_ID, "Spike the new cart");
    let t = fx.import("claude", WT_ID, &file);
    assert_eq!(t.cwd, wt.to_string_lossy());
    let base_oid = git(&fx.h.repo, &["merge-base", "main", "spike"]);
    assert_eq!((t.branch.as_deref(), t.base.as_deref(), t.base_oid.as_deref()), (Some("spike"), Some("main"), Some(base_oid.as_str())), "reviewable against the base from where they meet");
    fx.h.send_thread(&t.id, "Carry on");
    turn_done(&mut fx.h, &t.id, 1);
    let calls = fx.h.thread_calls(&t.id);
    assert_eq!(calls[0]["cwd"].as_str(), wt.to_str(), "it runs in the session's own folder");
    // The review shows the user's branch against main.
    fx.h.cmd(Command::LoadReview { slug: "demo".into(), tid: t.id.clone() });
    let tid = t.id.clone();
    fx.h.wait("the review", 10.0, move |h| h.events.iter().any(|e| matches!(e, UiEvent::Review { tid: x, .. } if *x == tid)));
    let diff = fx.h.events.iter().rev().find_map(|e| if let UiEvent::Review { diff, .. } = e { Some(diff.clone()) } else { None }).unwrap();
    assert!(diff.contains("spike.txt"), "{diff}");
    // No file checkpoint was taken in it, and no Loom ref was written into the user's repository.
    assert!(checkpoints(&fx.h, &t.id).iter().all(|c| c.oid.is_none()));
    assert_eq!(git(&fx.h.repo, &["for-each-ref", "--format=%(refname)", "refs/loom/"]).lines().filter(|l| l.contains(&t.id)).count(), 0);
    // Deleting the project (with "remove worktrees") leaves a worktree Loom did not create.
    fx.h.cmd(Command::Delete { slug: "demo".into(), remove_worktrees: true });
    fx.h.wait("project deleted", 10.0, |h| h.store.load_project("demo").is_err());
    assert!(wt.join("spike.txt").exists(), "the user's worktree is still there");
}

#[test]
fn an_imported_pi_session_resumes_by_file_and_its_record_grows() {
    let mut fx = Fx::new("q3-pi", json!([quiet_reports()]));
    let repo = fx.h.repo.clone();
    let file = fx.pi_session(&repo, PI_ID, &format!("The code word is {WORD}."));
    let folder = file.parent().unwrap().to_path_buf();
    let (before_lines, before_files) = (lines(&file), files_in(&folder));
    let t = fx.import("pi", PI_ID, &file);
    assert_eq!((t.provider.as_str(), t.native_session_id.as_str(), t.started), ("pi", PI_ID, true));
    assert_eq!(t.imported.as_ref().and_then(|i| i.session_file.as_deref()), file.to_str());
    assert!((t.cost_checkpoint_usd - 0.004).abs() < 1e-9, "baseline: what get_session_stats will report: {}", t.cost_checkpoint_usd);
    fx.h.send_thread(&t.id, "And now?");
    turn_done(&mut fx.h, &t.id, 1);
    let calls = fx.h.thread_calls(&t.id);
    let a = argv(&calls[0]);
    assert!(has_pair(&a, "--session", file.to_str().unwrap()), "pi continues the record by file: {a:?}");
    assert!(!a.iter().any(|x| x == "--session-dir" || x == "--session-id" || x == "--name"), "{a:?}");
    assert!(lines(&file) > before_lines && std::fs::read_to_string(&file).unwrap().contains("And now?"));
    assert_eq!(files_in(&folder), before_files);
    let rows: Vec<_> = fx.h.usage().into_iter().filter(|r| r.thread.as_deref() == Some(t.id.as_str())).collect();
    let cost = rows[0].cost_usd.unwrap();
    assert!(cost > 0.0 && cost <= 0.0021, "only this turn's spend, not the session's earlier $0.004: {cost}");
}

#[test]
fn a_read_only_import_cannot_be_sent_to_and_continues_as_a_new_thread() {
    let summary = json!({"goal": "Write the migration tool", "decisions": ["Use SQL files"], "state": format!("Started; the code word is {WORD}"), "open_questions": []});
    let mut fx = Fx::new("q3-readonly", json!([quiet_reports(), {"when": {"role": "handoff"}, "envelope": summary}]));
    let repo = fx.h.repo.clone();
    let file = fx.claude_session(&repo.join("old-tool"), GONE_ID, &format!("Write the migration tool. The code word is {WORD}."));
    let rows = fx.list();
    assert!(!rows_for(&rows, GONE_ID).unwrap().resumable);
    let t = fx.import("claude", GONE_ID, &file);
    let imp = t.imported.clone().unwrap();
    assert!(imp.read_only && imp.note == "its folder no longer exists", "{imp:?}");
    assert!(t.reason.starts_with("Read-only import"));
    assert!(fx.h.transcript(&t.id).iter().any(|i| i.kind == "user" && i.text.contains(WORD)), "the transcript is shown");
    // It cannot be sent to, in words, and nothing is spawned.
    fx.h.send_thread(&t.id, "Hello?");
    fx.h.wait("the refusal", 5.0, |h| h.toasts().iter().any(|t| t.contains("read-only import")));
    std::thread::sleep(Duration::from_millis(150));
    assert!(fx.h.calls().is_empty());
    assert!(!fx.h.transcript(&t.id).iter().any(|i| i.text == "Hello?"), "the refused message was not persisted as pending");
    // Nor can it be handed off (Q1) in place.
    fx.h.cmd(Command::Handoff { slug: "demo".into(), tid: t.id.clone(), to: None });
    fx.h.wait("the handoff refusal", 5.0, |h| h.toasts().iter().any(|t| t.contains("read-only import")));

    // Continue as new thread: the Q1 summary one-shot, then a fresh ordinary thread whose first
    // message carries the packet built from the imported transcript.
    fx.h.cmd(Command::ContinueImport { slug: "demo".into(), tid: t.id.clone() });
    fx.h.wait("the new thread's first turn", 30.0, |h| h.threads().len() == 2 && h.thread("t-0002").is_some_and(|x| x.turns == 1));
    let new = fx.h.thread("t-0002").unwrap();
    assert!(new.imported.is_none() && new.started && new.native_session_id != GONE_ID, "an ordinary thread on a fresh session");
    assert_eq!(new.title, format!("{} (continued)", t.title));
    assert!(new.seed_packet.is_none(), "delivered once");
    let summary_calls: Vec<Value> = fx.h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "handoff").collect();
    assert_eq!(summary_calls.len(), 1, "one stripped summary call");
    let calls = fx.h.thread_calls("t-0002");
    let first = calls[0]["stdin"].as_array().unwrap().iter().find(|l| l["type"] == "user").unwrap().to_string();
    assert!(first.contains("<handoff_packet>") && first.contains(WORD) && first.contains("Write the migration tool"), "{first}");
    assert!(has_pair(&argv(&calls[0]), "--session-id", &new.native_session_id));
    let item = fx.h.transcript(&t.id).into_iter().rev().find(|i| i.kind == "handoff").unwrap();
    assert_eq!(item.status, "done");
    assert!(item.detail.starts_with("Continued as a new thread, t-0002."), "{}", item.detail);
    // The read-only import itself never ran.
    assert!(fx.h.thread_calls(&t.id).iter().all(|c| c["env"]["LOOM_ROLE"] == "handoff"));
}

#[test]
fn an_import_survives_a_restart_and_resumes_the_same_session() {
    let mut fx = Fx::new("q3-restart", json!([quiet_reports()]));
    let repo = fx.h.repo.clone();
    let file = fx.pi_session(&repo, PI_ID, "Remember the deadline");
    let t = fx.import("pi", PI_ID, &file);
    let shown = fx.h.transcript(&t.id).len();
    fx.restart();
    let after = fx.h.thread(&t.id).unwrap();
    assert_eq!((after.native_session_id.as_str(), after.started, after.state), (PI_ID, true, Idle));
    assert_eq!(fx.h.transcript(&t.id).len(), shown, "the imported transcript is as it was");
    assert!(fx.h.calls().is_empty(), "a relaunch sends nothing either");
    fx.h.send_thread(&t.id, "Still there?");
    turn_done(&mut fx.h, &t.id, 1);
    let a = argv(&fx.h.thread_calls(&t.id)[0]);
    assert!(has_pair(&a, "--session", file.to_str().unwrap()), "{a:?}");
    // The listing after a restart still leaves it out.
    let rows = fx.list();
    assert!(rows_for(&rows, PI_ID).is_none());
}

#[test]
fn an_imported_thread_can_be_handed_off_afterwards() {
    let summary = json!({"goal": "Fix the test", "decisions": [], "state": format!("The code word is {WORD}"), "open_questions": []});
    let mut fx = Fx::new("q3-handoff", json!([quiet_reports(), {"when": {"role": "handoff"}, "text": format!("```json\n{summary}\n```")}]));
    let repo = fx.h.repo.clone();
    let file = fx.claude_session(&repo, CLAUDE_ID, &format!("The code word is {WORD}."));
    let t = fx.import("claude", CLAUDE_ID, &file);
    fx.h.send_thread(&t.id, "One more on claude");
    turn_done(&mut fx.h, &t.id, 1);
    fx.h.cmd(Command::Handoff { slug: "demo".into(), tid: t.id.clone(), to: None });
    let tid = t.id.clone();
    fx.h.wait("the handoff", 30.0, move |h| h.thread(&tid).is_some_and(|x| x.provider == "pi" && x.seed_packet.is_some()));
    let after = fx.h.thread(&t.id).unwrap();
    assert_eq!(after.provider_trail(), ["claude", "pi"]);
    assert_eq!(after.segments[0].native_session_id, CLAUDE_ID, "the imported session is the first segment");
    fx.h.send_thread(&t.id, "Carry on, pi");
    turn_done(&mut fx.h, &t.id, 2);
    let pi_calls: Vec<Value> = fx.h.thread_calls(&t.id).into_iter().filter(|c| c["provider"] == "pi" && c["env"]["LOOM_ROLE"] == "thread").collect();
    let a = argv(&pi_calls[0]);
    // The pi session is Loom's own new one: not the imported record, and named like any thread.
    assert!(!a.iter().any(|x| x == "--session") && has_pair(&a, "--session-id", &after.native_session_id), "{a:?}");
    let first = pi_calls[0]["stdin"].as_array().unwrap().iter().find(|l| l["type"] == "prompt").unwrap().to_string();
    assert!(first.contains("<handoff_packet>") && first.contains(WORD));
    // The imported record got only the claude turn.
    assert!(!std::fs::read_to_string(&file).unwrap().contains("Carry on, pi"));
}

#[test]
fn imports_are_refused_in_words_when_they_cannot_be_read() {
    let mut fx = Fx::new("q3-refused", json!([quiet_reports()]));
    let outside = fx.h.repo.parent().unwrap().join("not-a-store.jsonl");
    std::fs::write(&outside, "{}\n").unwrap();
    fx.h.cmd(Command::ImportSession { slug: "demo".into(), provider: "claude".into(), session_id: "x".into(), file: outside });
    fx.h.wait("refusal", 5.0, |h| h.toasts().iter().any(|t| t.contains("not in the claude session store")));
    let other = fx.claude_session(&fx.h.repo.parent().unwrap().join("elsewhere"), ELSEWHERE_ID, "Not this project");
    fx.h.cmd(Command::ImportSession { slug: "demo".into(), provider: "claude".into(), session_id: ELSEWHERE_ID.into(), file: other });
    fx.h.wait("refusal", 5.0, |h| h.toasts().iter().any(|t| t.contains("not in this project's repositories")));
    assert!(fx.h.threads().is_empty());
}
