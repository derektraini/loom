//! `loomctl smoke <check>`: the real-CLI product checks (R2 to R32), driven through
//! the real hub against the user's signed-in `pi`. Coordinator and threads run on `haiku` at
//! low effort with a per-call budget, in a throwaway home and repository.
//!
//! The last line is the verdict `scripts/verify.py` reads: `PASS …`, `FAIL …` or `BLOCKED …`.

use crate::args::Args;
use loom_core::hub::{self, Command, HubHandle, HubOptions, PermChoice, ProjectEdit, SendMode, UiEvent};
use loom_core::checkpoint::CheckpointKind;
use loom_core::model::*;
use loom_core::store::Store;
use loom_engine::Provider;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

struct S {
    store: Store,
    repo: PathBuf,
    hub: HubHandle,
    rx: Receiver<UiEvent>,
    events: Vec<UiEvent>,
    slug: String,
}

type Check = Result<String, String>;

fn git(dir: &Path, args: &[&str]) -> String {
    loom_engine::proc::output_locked(
        std::process::Command::new("git").arg("-C").arg(dir).args(args).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1"),
    )
    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
    .unwrap_or_default()
}

impl S {
    fn boot(home: &Path, repo: &Path, fresh: bool) -> anyhow::Result<S> {
        Self::boot_model(home, repo, fresh, "haiku")
    }

    fn boot_model(home: &Path, repo: &Path, fresh: bool, model: &str) -> anyhow::Result<S> {
        if fresh {
            let _ = std::fs::remove_dir_all(home);
            let _ = std::fs::remove_dir_all(repo);
            // Worktrees of an earlier run live beside the home.
            let _ = std::fs::remove_dir_all(home.with_extension("worktrees"));
            std::fs::create_dir_all(repo)?;
            git(repo, &["init", "-q", "-b", "main"]);
            git(repo, &["config", "user.name", "Loom smoke"]);
            git(repo, &["config", "user.email", "smoke@example.invalid"]);
            git(repo, &["config", "commit.gpgsign", "false"]);
            std::fs::write(repo.join("README.md"), "# demo\n\nA throwaway repository for Loom's smoke test.\n")?;
            git(repo, &["add", "-A"]);
            git(repo, &["commit", "-q", "-m", "init"]);
        }
        let store = Store::new(home);
        if fresh {
            let mut cfg = Config { worktree_root: Some(home.with_extension("worktrees").to_string_lossy().into_owned()), max_budget_usd: Some(0.25), ..Config::default() };
            cfg.default_coordinator = AgentChoice { provider: "pi".into(), model: model.into(), effort: "low".into() };
            cfg.default_threads = AgentChoice { provider: "pi".into(), model: model.into(), effort: "low".into() };
            store.save_config(&cfg)?;
        }
        let (sink, rx) = hub::channel_sink();
        let hub = hub::spawn(HubOptions::new(home, sink));
        let mut s = S { store, repo: repo.to_path_buf(), hub, rx, events: Vec::new(), slug: "smoke".into() };
        if fresh {
            s.hub.send(Command::CreateProject { name: "Smoke".into(), goal: "Exercise Loom end to end in a throwaway repository.".into(), repos: vec![repo.to_path_buf()], files: vec![], explore: false });
            s.wait("project created", 20, |s| s.store.load_project("smoke").is_ok()).map_err(|e| anyhow::anyhow!(e))?;
        } else {
            std::thread::sleep(Duration::from_millis(500));
        }
        Ok(s)
    }

    fn wait(&mut self, what: &str, secs: u64, pred: impl Fn(&S) -> bool) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            while let Ok(ev) = self.rx.try_recv() {
                self.events.push(ev);
            }
            if pred(self) {
                return Ok(());
            }
            if Instant::now() > deadline {
                // Is the hub still answering, and what is this process waiting on? Enough to
                // tell a blocked hub from a child that never returned.
                let before = self.events.len();
                self.hub.send(Command::Refresh);
                std::thread::sleep(Duration::from_secs(2));
                while let Ok(ev) = self.rx.try_recv() {
                    self.events.push(ev);
                }
                let alive = self.events.len() > before;
                let children = loom_engine::proc::output_locked(std::process::Command::new("pgrep").args(["-lf", "-P", &std::process::id().to_string()])).map(|o| String::from_utf8_lossy(&o.stdout).lines().map(|l| clip(l, 90)).collect::<Vec<_>>().join(" ; ")).unwrap_or_default();
                return Err(format!("timed out after {secs}s waiting for {what}; hub {}; child processes: [{children}]; {}", if alive { "answers" } else { "DOES NOT ANSWER" }, self.dump()));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn dump(&self) -> String {
        // Enough to tell where a thread that never started got stuck: worktree made? start
        // checkpoint written? worker spawned?
        let threads: Vec<String> = self
            .threads()
            .iter()
            .map(|t| {
                let dir = self.store.thread_dir(&self.slug, &t.id);
                format!("{} {:?} [{}] turns={} prepared={} worktree={} checkpoints={} run_seq={}", t.id, t.state, t.reason(), t.turns, t.prepared, std::path::Path::new(&t.cwd).exists(), dir.join("checkpoints.jsonl").exists(), t.run_seq)
            })
            .collect();
        let conv: Vec<String> = self.conv().iter().rev().take(6).rev().map(|e| format!("{}:{}", kind_of(&e.body), clip(&e.text().replace('\n', " "), 100))).collect();
        format!("threads: [{}] conversation tail: [{}]", threads.join("; "), conv.join(" | "))
    }

    fn send(&self, text: &str) {
        self.hub.send(Command::Send { slug: self.slug.clone(), target: Target::Coordinator, text: text.into(), mode: SendMode::Now });
    }
    fn threads(&self) -> Vec<ThreadMeta> {
        self.store.list_threads(&self.slug)
    }
    fn thread(&self, tid: &str) -> Option<ThreadMeta> {
        self.store.load_thread(&self.slug, tid).ok()
    }
    fn conv(&self) -> Vec<ConvEntry> {
        self.store.conversation(&self.slug)
    }
    fn replied(&self, after: usize) -> bool {
        self.conv().iter().skip(after).any(|e| matches!(e.body, ConvBody::Coordinator { .. } | ConvBody::ThreadCard { .. } | ConvBody::RouteChoice { .. } | ConvBody::Suggestions(_)))
    }
    /// A routing failure is reported as such, not papered over.
    fn route_failed(&self) -> Option<String> {
        self.conv().iter().find(|e| matches!(e.body, ConvBody::RouteChoice { .. })).map(|e| format!("the coordinator's envelope failed and the manual chooser was shown for: {}", clip(e.text(), 80)))
    }
    fn settled(&self, tid: &str) -> bool {
        self.thread(tid).is_some_and(|t| t.turns >= 1 && !matches!(t.state, ThreadState::Working | ThreadState::Queued { .. }))
    }
}

fn r2(s: &mut S) -> Check {
    s.send("What is 2+2? Answer with just the number.");
    s.wait("an answer", 150, |s| s.replied(1))?;
    if let Some(f) = s.route_failed() {
        return Err(f);
    }
    let conv = s.conv();
    let answer = conv.iter().find(|e| matches!(e.body, ConvBody::Coordinator { .. })).map(|e| e.text().to_owned()).ok_or("no coordinator reply")?;
    if !answer.contains('4') {
        return Err(format!("the answer did not contain 4: {answer:?}"));
    }
    if !s.threads().is_empty() {
        return Err(format!("a quick question started {} thread(s)", s.threads().len()));
    }
    s.wait("a usage row", 10, |s| !s.store.usage("smoke").is_empty())?;
    let u = &s.store.usage("smoke")[0];
    if u.input + u.output + u.cache_read + u.cache_write == 0 {
        return Err("the usage row has zero tokens".into());
    }
    Ok(format!("answered in place ({:?}), 0 threads, {} in / {} out tokens, cost {:?}", clip(&answer, 40), u.input, u.output, u.cost_usd))
}

fn r3(s: &mut S) -> Check {
    s.send("Create a file named hello.txt containing exactly the text hi in the demo repository and commit it.");
    s.wait("a thread", 180, |s| !s.threads().is_empty() || s.route_failed().is_some())?;
    if let Some(f) = s.route_failed() {
        return Err(f);
    }
    s.wait("the thread to finish its turn", 420, |s| s.settled("t-0001"))?;
    let t = s.thread("t-0001").ok_or("no t-0001")?;
    if s.threads().len() != 1 {
        return Err(format!("expected one thread, found {}", s.threads().len()));
    }
    let wt = PathBuf::from(&t.cwd);
    let branch = git(&wt, &["rev-parse", "--abbrev-ref", "HEAD"]);
    let committed = git(&wt, &["show", "HEAD:hello.txt"]);
    if !branch.starts_with("loom/smoke/t-0001") {
        return Err(format!("the worktree is on {branch:?}"));
    }
    if committed.trim() != "hi" {
        return Err(format!("hello.txt is not committed with `hi` on the branch (got {committed:?}); state {:?} reason {:?}", t.state, t.reason()));
    }
    if s.repo.join("hello.txt").exists() {
        return Err("hello.txt leaked into the main checkout".into());
    }
    if t.state.kind() != StateKind::ReadyForReview {
        return Err(format!("state is {:?} ({}), expected ReadyForReview", t.state, t.reason()));
    }
    Ok(format!("one thread on {branch}, commit has hello.txt=hi, state Ready for review, report: {:?}", clip(&t.last_report, 80)))
}

fn r4(s: &mut S) -> Check {
    let Some(before) = s.thread("t-0001") else { return Err("BLOCKED r3 has not produced t-0001 in this home".into()) };
    s.send("In that same hello.txt thread: also add a second file named bye.txt containing bye, and commit it.");
    s.wait("the follow-up turn", 420, |s| s.thread("t-0001").is_some_and(|t| t.turns > before.turns && !matches!(t.state, ThreadState::Working | ThreadState::Queued { .. })) || s.threads().len() > 1 || s.route_failed().is_some())?;
    if let Some(f) = s.route_failed() {
        return Err(f);
    }
    if s.threads().len() != 1 {
        return Err(format!("the follow-up started a new thread instead of reusing t-0001 ({} threads); {}", s.threads().len(), s.dump()));
    }
    let t = s.thread("t-0001").ok_or("t-0001 missing")?;
    if t.native_session_id != before.native_session_id {
        return Err("the native session id changed".into());
    }
    let wt = PathBuf::from(&t.cwd);
    if git(&wt, &["show", "HEAD:bye.txt"]).trim() != "bye" {
        return Err(format!("bye.txt was not committed; state {:?} {}", t.state, t.reason()));
    }
    Ok(format!("send_to_thread reused t-0001, same native session {}, turns {} -> {}, bye.txt committed", &t.native_session_id[..8], before.turns, t.turns))
}

fn r5(s: &mut S) -> Check {
    s.send("Remember that the release moved to Friday.");
    let mem = loom_core::memory::Memory::new(s.store.memory_dir("smoke"));
    s.wait("the memory entry", 150, |_| mem.index().to_lowercase().contains("friday"))?;
    let file = mem.files().into_iter().find(|f| mem.read(f).to_lowercase().contains("friday")).ok_or("no topic file mentions Friday")?;
    s.send("Start a research thread titled Release note that writes one sentence about the release day into its outbox as release.md.");
    s.wait("a thread", 180, |s| !s.threads().is_empty() || s.route_failed().is_some())?;
    if let Some(f) = s.route_failed() {
        return Err(f);
    }
    let tid = s.threads()[0].id.clone();
    let brief_path = s.store.thread_dir("smoke", &tid).join("brief.md");
    s.wait("the thread's brief", 120, |_| brief_path.exists())?;
    let brief = std::fs::read_to_string(&brief_path).unwrap_or_default();
    if !brief.to_lowercase().contains("friday") {
        return Err("the new thread's brief does not contain the remembered fact".into());
    }
    let _ = s.wait("the thread to finish", 300, |s| s.settled(&tid));
    Ok(format!("remembered in {file} with an index line; new thread {tid}'s brief contains it"))
}

fn r6(s: &mut S) -> Check {
    s.hub.send(Command::UpdateProject { slug: "smoke".into(), edit: ProjectEdit::PermissionMode(PermissionMode::Manual) });
    s.wait("manual mode", 10, |s| s.store.load_project("smoke").is_ok_and(|p| p.permission_mode == Some(PermissionMode::Manual)))?;
    s.hub.send(Command::StartThread { slug: "smoke".into(), title: "Write a file".into(), prompt: "Use the Write tool to create a file named perm.txt containing ok in the current directory. Do not use Bash.".into(), repo: Some("demo".into()) });
    let open = |s: &S| s.store.transcript("smoke", "t-0001").into_iter().filter_map(|i| if let Item::Permission(p) = i.body { Some(p) } else { None }).find(|i| i.status == ReqStatus::Open).map(|i| (i.id, i.tool));
    s.wait("a permission request", 240, |s| open(s).is_some() || s.settled("t-0001"))?;
    let Some((req, tool)) = open(s) else { return Err(format!("the turn ended without asking for permission; {}", s.dump())) };
    // The transcript item is written just before the state change; give the state its moment.
    if s.wait("the thread to be Waiting on you", 5, |s| s.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::WaitingOnYou)).is_err() {
        return Err(format!("state is {:?} while a permission is open", s.thread("t-0001").map(|t| t.state)));
    }
    let t = s.thread("t-0001").ok_or("t-0001 missing")?;
    let wt = PathBuf::from(&t.cwd);
    if wt.join("perm.txt").exists() {
        return Err("the file exists before the permission was answered".into());
    }
    s.hub.send(Command::AnswerPermission { slug: "smoke".into(), tid: "t-0001".into(), req, choice: PermChoice::AllowOnce });
    // Later prompts in the same turn (a commit, say) are allowed too so the turn can finish.
    let deadline = Instant::now() + Duration::from_secs(300);
    while Instant::now() < deadline && !s.settled("t-0001") {
        let _ = s.wait("progress", 2, |s| open(s).is_some() || s.settled("t-0001"));
        if let Some((req, _)) = open(s) {
            s.hub.send(Command::AnswerPermission { slug: "smoke".into(), tid: "t-0001".into(), req, choice: PermChoice::AllowOnce });
            std::thread::sleep(Duration::from_millis(300));
        }
    }
    if !wt.join("perm.txt").exists() {
        return Err(format!("perm.txt does not exist after allowing; {}", s.dump()));
    }
    Ok(format!("{tool} asked through the prompt channel, thread went Waiting on you, allow -> perm.txt written"))
}

/// A turn that stays busy for about 90 s. Not a bare `sleep 90`: the CLI's Bash tool sometimes
/// refuses a standalone long sleep, and the thread then (correctly) reports itself blocked.
const LONG_COMMAND: &str = "python3 -c 'import time; time.sleep(90)'";

fn long_running(s: &mut S) -> Result<(), String> {
    s.hub.send(Command::StartThread { slug: "smoke".into(), title: "Long task".into(), prompt: format!("Run exactly this shell command with the Bash tool, in the foreground, and nothing else: `{LONG_COMMAND}`. When it finishes reply DONE."), repo: Some("demo".into()) });
    let running = |s: &S| s.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::Working && t.started) && s.store.transcript("smoke", "t-0001").iter().any(|i| i.tool_call().is_some_and(|c| c.status == ToolStatus::Running));
    s.wait("the thread working on its tool call", 180, |s| running(s) || s.settled("t-0001"))?;
    if !running(s) {
        // The model did not start the long command (declined it, or answered without it): this
        // check cannot measure an interrupt, which is a precondition failure, not a verdict.
        return Err(format!("BLOCKED the worker did not run the long command, so there was no turn to interrupt; {}", s.dump()));
    }
    Ok(())
}

fn r7(s: &mut S) -> Check {
    long_running(s)?;
    let sid = s.thread("t-0001").ok_or("t-0001 missing")?.native_session_id;
    let t0 = Instant::now();
    s.hub.send(Command::StopThread { slug: "smoke".into(), tid: "t-0001".into() });
    s.wait("the interrupt", 30, |s| s.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::Stopped))?;
    let took = t0.elapsed().as_secs_f64();
    if took > 5.0 {
        return Err(format!("the interrupt took {took:.1}s"));
    }
    let turns = s.thread("t-0001").ok_or("t-0001 missing")?.turns;
    s.hub.send(Command::Send { slug: "smoke".into(), target: Target::Thread("t-0001".into()), text: "Do not run anything. Reply with the single word RESUMED.".into(), mode: SendMode::Now });
    s.wait("the next turn", 240, |s| s.thread("t-0001").is_some_and(|t| t.turns > turns && t.state.kind() != StateKind::Working))?;
    let t = s.thread("t-0001").ok_or("t-0001 missing")?;
    if t.native_session_id != sid {
        return Err("the session id changed after the interrupt".into());
    }
    let said = s.store.transcript("smoke", "t-0001").iter().rev().find(|i| matches!(i.body, Item::Assistant { .. } | Item::Report(_))).map(|i| i.text().to_owned()).unwrap_or_default();
    Ok(format!("interrupted in {took:.2}s -> Idle; next message resumed session {} (reply {:?})", &sid[..8], clip(&said, 40)))
}

fn r8a(s: &mut S) -> Check {
    long_running(s)?;
    // Die like a crash: no shutdown, the worker is left running for the next launch to find.
    println!("PASS thread t-0001 is Working; exiting abruptly to simulate a kill");
    #[expect(clippy::exit, reason = "the check simulates a crash: no shutdown may run")]
    std::process::exit(0);
}

fn r8b(s: &mut S) -> Check {
    let Some(t) = s.thread("t-0001") else { return Err("BLOCKED r8a has not run in this home".into()) };
    s.wait("recovery", 20, |s| s.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::Stopped))?;
    let children = std::fs::read_to_string(s.store.run_dir().join("children.json")).unwrap_or_default();
    if children.contains("\"pgid\"") {
        return Err(format!("stale children are still registered: {children}"));
    }
    let asleep = loom_engine::proc::output_locked(std::process::Command::new("pgrep").args(["-f", "time.sleep(90)"])).map(|o| !o.stdout.is_empty()).unwrap_or(false);
    let turns = t.turns;
    s.hub.send(Command::Send { slug: "smoke".into(), target: Target::Thread("t-0001".into()), text: "Do not run anything. Reply with the single word BACK.".into(), mode: SendMode::Now });
    s.wait("the resumed turn", 240, |s| s.thread("t-0001").is_some_and(|x| x.turns > turns && x.state.kind() != StateKind::Working))?;
    let now = s.thread("t-0001").ok_or("t-0001 missing")?;
    if now.native_session_id != t.native_session_id {
        return Err("the session id changed across the restart".into());
    }
    let recovered = s.store.transcript("smoke", "t-0001").iter().any(|i| matches!(i.body, Item::System { .. }) && i.text().contains("Nothing was re-sent"));
    if !recovered {
        return Err("the transcript has no recovery note".into());
    }
    Ok(format!("after a kill mid-turn the thread came back Idle with a \"nothing was re-sent\" note{}, and a message resumed the same session", if asleep { "; the tool call's own child process was still visible to pgrep" } else { "; the orphaned worker group was reaped" }))
}

fn r9(s: &mut S) -> Check {
    s.send("Two separate tasks for the demo repository, one thread each: (1) create a.txt containing A and commit it; (2) create b.txt containing B and commit it.");
    s.wait("two threads", 180, |s| s.threads().len() >= 2 || s.route_failed().is_some())?;
    if let Some(f) = s.route_failed() {
        return Err(f);
    }
    s.wait("both threads to finish", 600, |s| s.threads().iter().all(|t| t.turns >= 1 && !matches!(t.state, ThreadState::Working | ThreadState::Queued { .. })))?;
    let ts = s.threads();
    if ts.len() != 2 {
        return Err(format!("expected two threads, found {}", ts.len()));
    }
    let (a, b) = (&ts[0], &ts[1]);
    if a.cwd == b.cwd || a.branch() == b.branch() {
        return Err("the threads share a worktree or branch".into());
    }
    let files = |t: &ThreadMeta| git(Path::new(&t.cwd), &["ls-tree", "--name-only", "HEAD"]);
    let (fa, fb) = (files(a), files(b));
    let ok = (fa.contains("a.txt") && fb.contains("b.txt") && !fa.contains("b.txt") && !fb.contains("a.txt")) || (fa.contains("b.txt") && fb.contains("a.txt") && !fa.contains("a.txt") && !fb.contains("b.txt"));
    if !ok {
        return Err(format!("cross-talk or missing commits: {} has [{}], {} has [{}]", a.id, fa.replace('\n', " "), b.id, fb.replace('\n', " ")));
    }
    Ok(format!("two threads, distinct worktrees and branches ({} / {}), each with only its own file", a.branch().map(str::to_owned).unwrap_or_default(), b.branch().map(str::to_owned).unwrap_or_default()))
}

fn r10(s: &mut S) -> Check {
    let pi = loom_engine::pi::Pi::resolve().probe();
    if pi.path.is_none() {
        return Err("BLOCKED pi is not installed (LOOM_PI_BIN unset and `pi` not on PATH)".into());
    }
    if !pi.usable() {
        return Err(format!("BLOCKED pi is not ready: {}", pi.problems.join("; ")));
    }
    let choice = AgentChoice { provider: "pi".into(), model: "haiku".into(), effort: "low".into() };
    s.hub.send(Command::UpdateProject { slug: "smoke".into(), edit: ProjectEdit::Threads(choice) });
    s.wait("pi as the thread provider", 10, |s| s.store.load_project("smoke").is_ok_and(|p| p.threads.as_ref().is_some_and(|t| t.provider == "pi")))?;
    s.hub.send(Command::StartThread { slug: "smoke".into(), title: "Pi ping".into(), prompt: "Do not use any tools. Reply with the single word PONG and remember the word BANANA.".into(), repo: None });
    s.wait("the pi turn", 240, |s| s.settled("t-0001"))?;
    let t = s.thread("t-0001").ok_or("no thread")?;
    if t.provider != "pi" {
        return Err(format!("the thread ran on {}", t.provider));
    }
    let tr = s.store.transcript("smoke", "t-0001");
    let said: String = tr.iter().filter(|i| matches!(i.body, Item::Assistant { .. } | Item::Report(_))).map(|i| i.text().to_owned()).collect::<Vec<_>>().join(" ");
    if !said.to_uppercase().contains("PONG") {
        return Err(format!("no PONG in the transcript; state {:?} ({}); said {:?}", t.state, t.reason(), clip(&said, 200)));
    }
    let rows: Vec<UsageRow> = s.store.usage("smoke").into_iter().filter(|r| r.scope == "thread").collect();
    let Some(u) = rows.first() else { return Err("no usage row for the pi thread".into()) };
    if u.provider != "pi" || u.input + u.output + u.cache_read + u.cache_write == 0 {
        return Err(format!("usage row is wrong: provider {} tokens {}", u.provider, u.input + u.output));
    }
    // A follow-up reopens the same pi session and still knows the word.
    s.hub.send(Command::Send { slug: "smoke".into(), target: Target::Thread("t-0001".into()), text: "Do not use any tools. What word did I ask you to remember? Reply with just that word.".into(), mode: SendMode::Now });
    s.wait("the second pi turn", 240, |s| s.thread("t-0001").is_some_and(|x| x.turns >= 2 && x.state.kind() != StateKind::Working))?;
    let tr = s.store.transcript("smoke", "t-0001");
    let last = tr.iter().rev().find(|i| matches!(i.body, Item::Assistant { .. } | Item::Report(_))).map(|i| i.text().to_owned()).unwrap_or_default();
    if !last.to_uppercase().contains("BANANA") {
        return Err(format!("the second turn did not carry the session context: {:?}", clip(&last, 120)));
    }
    Ok(format!("pi {} thread streamed PONG, usage {} in / {} out tokens (cost {:?}), follow-up resumed the session and recalled BANANA", pi.version.unwrap_or_default(), u.input, u.output, u.cost_usd))
}

/// P1: the activity stream behind the strip, from a real `claude` tool call.
fn r11(s: &mut S) -> Check {
    long_running(s)?;
    let named = |s: &S| s.events.iter().rev().find_map(|e| if let UiEvent::Activity { items, .. } = e { items.iter().find(|a| a.tid == "t-0001").cloned() } else { None });
    s.wait("the tool named in the activity stream", 30, |s| named(s).is_some_and(|a| a.action.starts_with("running ")))?;
    let a = named(s).ok_or("activity row for t-0001 missing")?;
    if a.turn_started <= 0 || a.last_event < a.turn_started {
        return Err(format!("activity times are wrong: {a:?}"));
    }
    s.hub.send(Command::StopThread { slug: "smoke".into(), tid: "t-0001".into() });
    s.wait("the interrupt", 30, |s| s.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::Stopped))?;
    s.wait("the activity list to empty", 10, |s| s.events.iter().rev().find_map(|e| if let UiEvent::Activity { items, .. } = e { Some(items.is_empty()) } else { None }).unwrap_or(false))?;
    Ok(format!("a real Bash call was named {:?} with its turn start; the list emptied when the turn ended", a.action))
}

/// P3: Enter while a real `claude` turn runs steers that turn (no second turn).
fn r13(s: &mut S) -> Check {
    long_running(s)?;
    s.hub.send(Command::Send { slug: "smoke".into(), target: Target::Thread("t-0001".into()), text: "One more instruction for this same task: when the command has finished, end your reply with the single word BANANA.".into(), mode: SendMode::Steer });
    s.wait("the turn to end", 240, |s| s.settled("t-0001"))?;
    // Give a (wrong) second turn the chance to show up before counting.
    std::thread::sleep(Duration::from_secs(3));
    let t = s.thread("t-0001").ok_or("no thread")?;
    let tr = s.store.transcript("smoke", "t-0001");
    let msg = tr.iter().find(|i| matches!(i.body, Item::User { .. }) && i.text().contains("BANANA")).ok_or("the steering message is not in the transcript")?;
    let Item::User { status, steer, .. } = msg.body else { return Err("the steering message is not a user message".into()) };
    if status != Delivery::Sent {
        return Err(format!("the steering message was not delivered: status {status:?}"));
    }
    if steer != Some(Steer::Steered) || t.turns != 1 {
        return Err(format!("the message was not folded into the running turn: steer {steer:?}, turns {} (state {:?}, {})", t.turns, t.state, t.reason()));
    }
    // Everything the turn said: the reply text comes before the report block that closes it.
    let said: String = tr.iter().filter(|i| matches!(i.body, Item::Assistant { .. } | Item::Report(_))).map(|i| i.text().to_owned()).collect::<Vec<_>>().join(" ");
    if !said.to_uppercase().contains("BANANA") {
        return Err(format!("the turn took the message but its reply does not show it: {:?}", clip(&said, 160)));
    }
    Ok(format!("a message sent mid-turn was acknowledged by the CLI inside the running turn (1 turn, marked steered) and shaped the reply: {:?}", clip(&said.replace('\n', " "), 60)))
}

/// P3: the same for a real `pi` thread, through pi's own steering channel.
fn r14(s: &mut S) -> Check {
    let pi = loom_engine::pi::Pi::resolve().probe();
    if pi.path.is_none() {
        return Err("BLOCKED pi is not installed (LOOM_PI_BIN unset and `pi` not on PATH)".into());
    }
    if !pi.usable() {
        return Err(format!("BLOCKED pi is not ready: {}", pi.problems.join("; ")));
    }
    let choice = AgentChoice { provider: "pi".into(), model: "haiku".into(), effort: "low".into() };
    s.hub.send(Command::UpdateProject { slug: "smoke".into(), edit: ProjectEdit::Threads(choice) });
    s.wait("pi as the thread provider", 10, |s| s.store.load_project("smoke").is_ok_and(|p| p.threads.as_ref().is_some_and(|t| t.provider == "pi")))?;
    s.hub.send(Command::StartThread { slug: "smoke".into(), title: "Pi long task".into(), prompt: format!("Run exactly this shell command with your bash tool, in the foreground, and nothing else: `{LONG_COMMAND}`. When it finishes reply DONE."), repo: None });
    let running = |s: &S| s.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::Working) && s.store.transcript("smoke", "t-0001").iter().any(|i| i.tool_call().is_some_and(|c| c.status == ToolStatus::Running));
    s.wait("the pi thread in its tool call", 180, |s| running(s) || s.settled("t-0001"))?;
    if !running(s) {
        return Err(format!("BLOCKED the pi worker did not run the long command, so there was no run to steer; {}", s.dump()));
    }
    s.hub.send(Command::Send { slug: "smoke".into(), target: Target::Thread("t-0001".into()), text: "One more instruction for this same task: when the command has finished, end your reply with the single word BANANA.".into(), mode: SendMode::Steer });
    s.wait("the pi run to settle", 240, |s| s.settled("t-0001"))?;
    std::thread::sleep(Duration::from_secs(3));
    let t = s.thread("t-0001").ok_or("no thread")?;
    let tr = s.store.transcript("smoke", "t-0001");
    let msg = tr.iter().find(|i| matches!(i.body, Item::User { .. }) && i.text().contains("BANANA")).ok_or("the steering message is not in the transcript")?;
    if msg.delivery() != Some(Delivery::Sent) || matches!(t.state, ThreadState::WaitingOnYou(_) | ThreadState::Failed { .. }) {
        return Err(format!("pi did not accept the steer: status {:?}, state {:?} ({})", msg.delivery(), t.state, t.reason()));
    }
    if t.turns != 1 {
        return Err(format!("the steer became a run of its own: turns {}", t.turns));
    }
    let said: String = tr.iter().filter(|i| matches!(i.body, Item::Assistant { .. } | Item::Report(_))).map(|i| i.text().to_owned()).collect::<Vec<_>>().join(" ");
    if !said.to_uppercase().contains("BANANA") {
        return Err(format!("pi took the steer but its reply does not show it: {:?}", clip(&said, 160)));
    }
    Ok(format!("pi {} accepted a mid-run steer on its RPC steering channel: one settled run, and the reply shows it", pi.version.unwrap_or_default()))
}

/// P4: checkpoints and revert with a real `claude` thread in a real worktree.
fn r15(s: &mut S) -> Check {
    use loom_core::checkpoint::{Checkpoint, RevertWhat, list_refs};
    s.hub.send(Command::StartThread { slug: "smoke".into(), title: "Hello file".into(), prompt: "Create a file named hello.txt containing exactly the text hello. Do not commit it. Then report.".into(), repo: Some("demo".into()) });
    s.wait("the first turn", 240, |s| s.settled("t-0001"))?;
    let t = s.thread("t-0001").ok_or("no thread")?;
    let dir = PathBuf::from(&t.cwd);
    if !dir.join("hello.txt").exists() {
        return Err(format!("BLOCKED the worker did not create hello.txt, so there is nothing to revert; {}", s.dump()));
    }
    let rows = |s: &S| -> Vec<Checkpoint> { loom_core::store::read_jsonl(&s.store.thread_dir("smoke", "t-0001").join("checkpoints.jsonl")) };
    s.wait("the turn's checkpoint", 20, |s| rows(s).iter().any(|c| c.kind == CheckpointKind::Turn))?;
    let cps = rows(s);
    let (start, turn) = (cps.iter().find(|c| c.kind == CheckpointKind::Start).ok_or("no start checkpoint")?.clone(), cps.iter().find(|c| c.kind == CheckpointKind::Turn).ok_or("no turn checkpoint")?.clone());
    let refs = list_refs(&s.repo, "refs/loom/checkpoints/smoke/t-0001/");
    if refs.len() < 2 {
        return Err(format!("expected a hidden ref per checkpoint, found {refs:?}"));
    }
    let tree = git(&s.repo, &["ls-tree", "-r", "--name-only", turn.oid.as_deref().unwrap_or("")]);
    if !tree.lines().any(|l| l == "hello.txt") {
        return Err(format!("the turn's snapshot does not hold the untracked hello.txt: {tree:?}"));
    }
    // Files only, to the start, and back.
    s.hub.send(Command::Revert { slug: "smoke".into(), tid: "t-0001".into(), id: start.id, what: RevertWhat::Files });
    s.wait("the files revert", 20, |_| !dir.join("hello.txt").exists())?;
    let undo = rows(s).into_iter().rev().find(|c| c.kind == CheckpointKind::BeforeRevert).ok_or("the revert was not checkpointed first")?;
    s.hub.send(Command::Revert { slug: "smoke".into(), tid: "t-0001".into(), id: undo.id, what: RevertWhat::Files });
    s.wait("the undo", 20, |_| dir.join("hello.txt").exists())?;
    // Chat to the start: the real CLI must accept a fresh session for the same thread.
    let old_session = t.native_session_id.clone();
    s.hub.send(Command::Revert { slug: "smoke".into(), tid: "t-0001".into(), id: start.id, what: RevertWhat::Chat });
    s.wait("the chat revert", 20, |s| s.thread("t-0001").is_some_and(|x| x.native_session_id != old_session))?;
    if s.store.transcript("smoke", "t-0001").iter().any(|i| i.report().is_some()) {
        return Err("the transcript still holds the reverted turn".into());
    }
    let turns = s.thread("t-0001").ok_or("t-0001 missing")?.turns;
    s.hub.send(Command::Send { slug: "smoke".into(), target: Target::Thread("t-0001".into()), text: "Do not use any tools. Have you created any file in this conversation? Answer with the single word YES or NO.".into(), mode: SendMode::Now });
    s.wait("a turn on the fresh session", 240, |s| s.thread("t-0001").is_some_and(|x| x.turns > turns && x.state.kind() != StateKind::Working))?;
    let after = s.thread("t-0001").ok_or("t-0001 missing")?;
    if matches!(after.state, ThreadState::WaitingOnYou(_) | ThreadState::Failed { .. }) {
        return Err(format!("the fresh session failed: {}", after.reason()));
    }
    let said: String = s.store.transcript("smoke", "t-0001").iter().filter(|i| matches!(i.body, Item::Assistant { .. } | Item::Report(_))).map(|i| i.text().to_owned()).collect::<Vec<_>>().join(" ");
    Ok(format!("{} hidden refs; the turn's snapshot held an untracked file; files reverted to the start and back; chat reverted to the start ran on a fresh session, which answered {:?} when asked whether it had created a file", refs.len(), clip(&said.replace('\n', " "), 40)))
}

/// P5: a diff comment sent to a real `claude` thread is addressed in its worktree.
fn r16(s: &mut S) -> Check {
    s.hub.send(Command::StartThread { slug: "smoke".into(), title: "Greeting file".into(), prompt: "Create a file named greeting.txt whose only line is the word hello. Do not commit it. Then report.".into(), repo: Some("demo".into()) });
    s.wait("the first turn", 240, |s| s.settled("t-0001"))?;
    let t = s.thread("t-0001").ok_or("no thread")?;
    let file = PathBuf::from(&t.cwd).join("greeting.txt");
    let before = std::fs::read_to_string(&file).unwrap_or_default();
    if !before.to_lowercase().contains("hello") {
        return Err(format!("BLOCKED the worker did not create greeting.txt with hello, so there is no line to comment on; {}", s.dump()));
    }
    s.hub.send(Command::Comment { slug: "smoke".into(), tid: "t-0001".into(), op: loom_core::comments::CommentOp::Add { path: "greeting.txt".into(), side: loom_core::comments::Side::New, line: 1, end_line: 1, line_text: before.lines().next().unwrap_or("").to_owned(), text: "Change this line so it says goodbye instead of hello.".into() } });
    let comments = |s: &S| -> Vec<loom_core::comments::DiffComment> { loom_core::store::read_json(&s.store.thread_dir("smoke", "t-0001").join("comments.json")).unwrap_or_default() };
    s.wait("the comment saved", 10, |s| comments(s).len() == 1)?;
    let turns = t.turns;
    s.hub.send(Command::Comment { slug: "smoke".into(), tid: "t-0001".into(), op: loom_core::comments::CommentOp::Send });
    s.wait("the thread's next turn", 240, |s| s.thread("t-0001").is_some_and(|x| x.turns > turns && x.state.kind() != StateKind::Working))?;
    let tr = s.store.transcript("smoke", "t-0001");
    let msgs: Vec<&TranscriptItem> = tr.iter().filter(|i| matches!(i.body, Item::User { .. }) && i.text().starts_with("Review feedback on your changes")).collect();
    if msgs.len() != 1 || !msgs[0].text().contains("1. greeting.txt:1") {
        return Err(format!("expected one batched feedback message naming greeting.txt:1, found {}", msgs.len()));
    }
    let c = comments(s);
    if c[0].sent.is_none() || !c[0].is_open() {
        return Err(format!("after sending, the comment should be sent and still open: {:?}", c[0]));
    }
    let after = std::fs::read_to_string(&file).unwrap_or_default();
    if !after.to_lowercase().contains("goodbye") {
        return Err(format!("the thread did not address the comment: greeting.txt is {:?}", clip(&after, 80)));
    }
    Ok(format!("one batched message (\"1. greeting.txt:1 …\") reached the thread; it changed the line from {:?} to {:?}; the comment is marked sent and stays open until checked off", before.trim(), after.trim()))
}

/// Run one thread to completion while approving any permission prompts and capturing the first
/// running `TodoWrite` step surfaced to the UI via `UiEvent::Activity` starting at `ev_cursor`
/// (captured before `StartThread` so no events pulled during creation wait are missed).
fn drive_steps(s: &mut S, tid: &str, mut ev_cursor: usize) -> Result<(Option<loom_core::steps::TaskList>, Option<String>), String> {
    let mut saw_step = None;
    let deadline = Instant::now() + Duration::from_secs(300);
    let perm = |s: &S| {
        s.store
            .transcript("smoke", tid)
            .into_iter()
            .filter_map(|i| if let Item::Permission(p) = i.body { Some(p) } else { None })
            .find(|i| i.status == ReqStatus::Open)
            .map(|i| i.id)
    };
    while Instant::now() < deadline && !s.settled(tid) {
        let _ = s.wait("progress", 1, |s| perm(s).is_some() || s.settled(tid));
        if let Some(req) = perm(s) {
            s.hub.send(Command::AnswerPermission { slug: "smoke".into(), tid: tid.into(), req, choice: PermChoice::AllowOnce });
        }
        // The glance the UI gets: a running step while the turn runs.
        for e in &s.events[ev_cursor..] {
            if let UiEvent::Activity { items, .. } = e
                && let Some(step) = items.iter().find(|a| a.tid == tid).and_then(|a| a.steps.as_ref()).and_then(|g| g.step.clone())
            {
                saw_step.get_or_insert(step);
            }
        }
        ev_cursor = s.events.len();
    }
    s.wait("the turn to finish", 5, |s| s.settled(tid))?;
    for e in &s.events[ev_cursor..] {
        if let UiEvent::Activity { items, .. } = e
            && let Some(step) = items.iter().find(|a| a.tid == tid).and_then(|a| a.steps.as_ref()).and_then(|g| g.step.clone())
        {
            saw_step.get_or_insert(step);
        }
    }
    let t = s.thread(tid).ok_or("no thread")?;
    Ok((t.steps.filter(|l| !l.steps.is_empty()), saw_step))
}

/// Deterministic `TodoWrite` plumbing check: explicitly instructs a real pi thread to call
/// `TodoWrite` with 3 steps (`in_progress` with `activeForm`, then all `completed`), verifying the
/// extension -> Hub -> `UiEvent::Activity` pipeline end to end.
fn r25_plumbing(s: &mut S, tid: &str) -> Check {
    let ev_cursor = s.events.len();
    s.hub.send(Command::StartThread {
        slug: "smoke".into(),
        title: "TodoWrite plumbing".into(),
        prompt: "Use the TodoWrite tool to track this three-step task. Step 1: call TodoWrite with three steps — 'Write alpha.txt' (status in_progress, activeForm 'Writing alpha.txt'), 'Write beta.txt' (status pending), and 'Write gamma.txt' (status pending). Step 2: create alpha.txt containing 1, beta.txt containing 2, and gamma.txt containing 3 in the current directory. Step 3: call TodoWrite again marking all three steps completed, then reply DONE.".into(),
        repo: Some("demo".into()),
    });
    s.wait(&format!("{tid} created"), 15, |s| s.thread(tid).is_some())?;
    let (plumbing, saw_step) = drive_steps(s, tid, ev_cursor)?;
    let Some(list) = plumbing else {
        return Err(format!("deterministic TodoWrite plumbing thread recorded no task list; {}", s.dump()));
    };
    let (done, total) = list.progress();
    let names: Vec<String> = list.steps.iter().map(|st| st.content.clone()).collect();
    if total < 3 {
        return Err(format!("deterministic TodoWrite plumbing expected at least 3 steps, got {total}: {names:?}"));
    }
    if done != total {
        return Err(format!("deterministic TodoWrite plumbing ended with {done} of {total} steps done: {names:?}"));
    }
    let Some(step) = saw_step else {
        return Err(format!("no running step reached the UI during deterministic TodoWrite plumbing; steps {names:?}"));
    };
    Ok(format!("{total} steps {names:?}, all done; during the turn the UI showed “{step}”"))
}

/// A real pi thread given three-step work keeps a task list from its brief alone (spontaneous
/// probe). When haiku+low skips spontaneous `TodoWrite`, a second thread still runs the
/// deterministic `TodoWrite` plumbing check so plumbing regressions FAIL hard; if plumbing passes,
/// `r25` returns `BLOCKED` so `Q5.real.R25` never reports spontaneous `PASS` when `PI_BRIEF` was
/// not followed. Use `r25b` for a standalone deterministic plumbing PASS.
fn r25(s: &mut S) -> Check {
    let ev_cursor = s.events.len();
    s.hub.send(Command::StartThread {
        slug: "smoke".into(),
        title: "Three notes".into(),
        prompt: "Create three files in the current directory, one at a time: one.txt containing 1, two.txt containing 2, three.txt containing 3. Then commit them with the message 'notes'.".into(),
        repo: Some("demo".into()),
    });
    s.wait("t-0001 created", 15, |s| s.thread("t-0001").is_some())?;
    let (spontaneous, saw_step) = drive_steps(s, "t-0001", ev_cursor)?;
    if let Some(list) = spontaneous {
        let (done, total) = list.progress();
        let names: Vec<String> = list.steps.iter().map(|st| st.content.clone()).collect();
        if done != total {
            return Err(format!("spontaneous turn ended with {done} of {total} steps done: {names:?}"));
        }
        let Some(step) = saw_step else {
            return Err(format!("no running step reached the UI during the spontaneous turn; steps {names:?}"));
        };
        return Ok(format!("spontaneous: {total} steps {names:?}, all done; during the turn the UI showed “{step}”"));
    }

    // Haiku+low skipped spontaneous TodoWrite: still exercise the deterministic plumbing thread so
    // any extension -> Hub -> UI regression FAILs, while keeping r25's verdict honest as BLOCKED.
    let plumbing = r25_plumbing(s, "t-0002")?;
    Err(format!("BLOCKED spontaneous TodoWrite skipped by model (deterministic TodoWrite plumbing PASSED: {plumbing})"))
}

/// Standalone deterministic `TodoWrite` plumbing check on real pi (extension -> Hub -> UI).
fn r25b(s: &mut S) -> Check {
    let pi = use_pi(s)?;
    r25_plumbing(s, "t-0001").map(|d| format!("pi {} TodoWrite plumbing: {d}", pi.version.unwrap_or_default()))
}

/// A real coordinator asked to plan and start two pieces of work keeps a plan: written with
/// update_plan, in the asked sections, one step per piece of work naming its thread, without
/// commit hashes or a "Last updated" line, and Loom stamps it. Says what the model wrote.
fn r24(s: &mut S) -> Check {
    s.send("Two things for this repository: add a CONTRIBUTING.md that says how to send a change, and add an MIT LICENSE file. Plan the work and start a thread for each.");
    s.wait("a plan", 300, |s| s.store.plan("smoke").1.revision >= 1)?;
    // The threads it starts may be named in a later revision; give it a moment to settle.
    let _ = s.wait("threads named in the plan", 120, |s| loom_core::plan::PlanDocument::parse(&s.store.plan("smoke").0).steps().filter(|st| st.thread.is_some()).count() >= 2);
    let (text, meta) = s.store.plan("smoke");
    let doc = loom_core::plan::PlanDocument::parse(&text);
    let heads: Vec<String> = doc.sections.iter().filter_map(|x| x.heading.clone()).collect();
    let (done, total) = doc.progress();
    let linked: Vec<String> = doc.steps().filter_map(|st| st.thread.clone()).collect();
    if total < 2 {
        return Err(format!("the plan has {total} step(s), not one per piece of work: {}", clip(&text, 400)));
    }
    if text.to_lowercase().contains("last updated") {
        return Err("the plan kept a \"Last updated\" line".into());
    }
    let hashy = text.split_whitespace().any(|w| (7..=40).contains(&w.len()) && w.chars().all(|c| c.is_ascii_hexdigit()) && w.chars().any(|c| c.is_ascii_digit()));
    if hashy {
        return Err(format!("the plan has a commit hash in it: {}", clip(&text, 400)));
    }
    if meta.updated_at <= 0 {
        return Err("the hub did not stamp the plan".into());
    }
    let threads = s.threads().len();
    Ok(format!("revision {} with sections {heads:?}, {done} of {total} steps done, {} linked to threads ({linked:?}; {threads} thread(s) started)", meta.revision, linked.len()))
}

/// A real claude thread asks a question mid-turn with AskUserQuestion: the card opens with the
/// model's own question and options, the thread waits on the user, the answer goes back, and the
/// same turn acts on it.
fn r22(s: &mut S) -> Check {
    s.hub.send(Command::StartThread {
        slug: "smoke".into(),
        title: "Pick a file name".into(),
        prompt: "Before you do anything else, use the AskUserQuestion tool to ask me one question: which file name to use, with exactly two options, alpha.txt and beta.txt. Then use the Write tool to create the file I pick, containing ok, in the current directory. Then reply DONE.".into(),
        repo: Some("demo".into()),
    });
    let open = |s: &S| s.store.transcript("smoke", "t-0001").into_iter().filter_map(|i| if let Item::Permission(p) = i.body { Some(p) } else { None }).find(|i| i.tool == "AskUserQuestion" && i.status == ReqStatus::Open);
    s.wait("a question card", 240, |s| open(s).is_some() || s.settled("t-0001"))?;
    let Some(card) = open(s) else { return Err(format!("BLOCKED the model did not ask with AskUserQuestion; {}", s.dump())) };
    if s.wait("Waiting on you", 5, |s| s.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::WaitingOnYou)).is_err() {
        return Err(format!("state is {:?} while a question is open", s.thread("t-0001").map(|t| t.state)));
    }
    let questions = serde_json::from_str(&card.detail).map(|v| loom_core::questions::parse(&v)).unwrap_or_default();
    let Some(q) = questions.first() else { return Err(format!("the card has no question: {}", clip(&card.detail, 300))) };
    let Some(pick) = q.options.iter().find(|o| o.label.contains("beta")) else {
        return Err(format!("the options were not the ones asked for: {:?}", q.options.iter().map(|o| &o.label).collect::<Vec<_>>()));
    };
    let (question, label) = (q.question.clone(), pick.label.clone());
    s.hub.send(Command::AnswerQuestion { slug: "smoke".into(), tid: "t-0001".into(), req: card.id.clone(), answers: Some(vec![(question.clone(), label.clone())]) });
    drive(s, "t-0001", "the turn to finish", 300, |s| s.settled("t-0001") && s.thread("t-0001").is_some_and(|t| t.state.kind() != StateKind::WaitingOnYou))?;
    let t = s.thread("t-0001").ok_or("t-0001 missing")?;
    let wt = PathBuf::from(&t.cwd);
    if !wt.join("beta.txt").exists() || wt.join("alpha.txt").exists() {
        return Err(format!("after answering beta.txt: beta.txt {} / alpha.txt {}; {}", wt.join("beta.txt").exists(), wt.join("alpha.txt").exists(), s.dump()));
    }
    if t.turns != 1 {
        return Err(format!("the answer took {} turns; it should continue the same one", t.turns));
    }
    Ok(format!("the card asked “{}” with {} options; answered “{label}”, the same turn wrote beta.txt", clip(&question, 80), q.options.len()))
}

/// Wait for `done`, allowing every tool prompt (not a question card) the thread raises on the way,
/// as a person who trusts the task would. Real models look around with Bash before they answer.
fn drive(s: &mut S, tid: &str, what: &str, secs: u64, done: impl Fn(&S) -> bool) -> Result<(), String> {
    let perm = |s: &S| s.store.transcript("smoke", tid).into_iter().filter_map(|i| if let Item::Permission(p) = i.body { Some(p) } else { None }).find(|i| i.tool != "AskUserQuestion" && i.status == ReqStatus::Open).map(|i| i.id);
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline && !done(s) {
        let _ = s.wait("progress", 2, |s| perm(s).is_some() || done(s));
        if let Some(req) = perm(s) {
            s.hub.send(Command::AnswerPermission { slug: "smoke".into(), tid: tid.into(), req, choice: PermChoice::AllowOnce });
            std::thread::sleep(Duration::from_millis(300));
        }
    }
    s.wait(what, 5, done)
}

/// A real claude thread that needs a decision ends its turn with a needs_input report: the
/// decision card has the model's own question, 2 to 4 options and a recommendation, and picking
/// one starts the next turn on it. Says what the model wrote, to judge how well it fills a card.
fn r23(s: &mut S) -> Check {
    s.hub.send(Command::StartThread {
        slug: "smoke".into(),
        title: "Greeting language".into(),
        prompt: "I want a greeting file in this repository, but you need a decision from me first: should the greeting be in English or in French? Do not create or change any file yet. End this turn with your report, status needs_input, asking me that one question with its options, and say which one you recommend and why.".into(),
        repo: Some("demo".into()),
    });
    let card = |s: &S| s.store.transcript("smoke", "t-0001").into_iter().rev().filter_map(|i| if let Item::Report(r) = i.body { Some((i.n, r)) } else { None }).find(|(_, r)| !r.options.is_empty());
    let _ = drive(s, "t-0001", "a decision card", 300, |s| card(s).is_some() || (s.settled("t-0001") && s.thread("t-0001").is_some_and(|t| t.state.kind() != StateKind::WaitingOnYou)));
    let _ = s.wait("Waiting on you", 10, |s| s.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::WaitingOnYou));
    let Some((n, c)) = card(s) else { return Err(format!("the turn ended without a decision card; {}", s.dump())) };
    let labels: Vec<String> = c.options.iter().map(|o| o.label.clone()).collect();
    if !(2..=4).contains(&labels.len()) || labels.iter().any(|l| l.trim().is_empty()) {
        return Err(format!("the card's options are not 2 to 4 named answers: {labels:?}"));
    }
    if c.question.trim().is_empty() {
        return Err("the card has no question".into());
    }
    let rec = c.recommended.filter(|r| *r < labels.len());
    let described = c.options.iter().filter(|o| !o.description.trim().is_empty()).count();
    let pick = rec.unwrap_or(0);
    s.hub.send(Command::AnswerDecision { slug: "smoke".into(), tid: "t-0001".into(), n, pick });
    let done = |s: &S| s.thread("t-0001").is_some_and(|t| t.turns >= 2 && !matches!(t.state, ThreadState::Working | ThreadState::Queued { .. } | ThreadState::WaitingOnYou(_)));
    drive(s, "t-0001", "the next turn on the pick", 300, done)?;
    let wt = PathBuf::from(&s.thread("t-0001").ok_or("t-0001 missing")?.cwd);
    let made = std::fs::read_dir(&wt).map(|r| r.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.') && e.file_name() != "README.md").count()).unwrap_or(0);
    Ok(format!(
        "card “{}” with options {labels:?} ({described} with a consequence), recommended {}; picked “{}” and the next turn ran ({made} new file(s))",
        clip(&c.question, 80),
        rec.map_or("none".to_owned(), |r| format!("“{}”", labels[r])),
        labels[pick]
    ))
}

/// A real coordinator writes generative UI Loom can draw: the `smoke_openui` battery, one fresh
/// home per prompt so no case sees another's reply. FAIL when a block does not parse or a
/// hard-to-undo action has no `confirm:`; BLOCKED when no reply drew a view at all.
fn r26(base: &Path, model: Option<&str>) -> anyhow::Result<Check> {
    use super::smoke_openui::{BATTERY, line, record, score};
    let (mut lines, mut views, mut hard) = (Vec::new(), 0, None);
    for case in BATTERY {
        let dir = base.join(case.id);
        let mut s = S::boot_model(&dir.join("home"), &dir.join("demo"), true, model.unwrap_or("haiku"))?;
        s.send(case.prompt);
        let got = s.wait("a reply", 150, |s| s.replied(1)).err().or_else(|| s.route_failed());
        let reply = s.conv().iter().find(|e| matches!(e.body, ConvBody::Coordinator { .. })).map(|e| e.text().to_owned()).unwrap_or_default();
        let started = s.threads().len();
        s.hub.shutdown();
        if let Some(e) = got {
            hard.get_or_insert(format!("{}: {e}", case.id));
            lines.push(format!("{}: no reply", case.id));
            continue;
        }
        // Kept for a person to read: the score line cannot show why a case missed.
        std::fs::write(dir.join("reply.md"), &reply)?;
        let sc = score(case, &reply);
        std::fs::write(dir.join("score.json"), record(case, &sc).to_string())?;
        views += usize::from(sc.blocks + sc.mermaid.len() > 0);
        if let Some(f) = sc.hard_failure() {
            hard.get_or_insert(format!("{}: {f}; reply {:?}", case.id, clip(&reply, 600)));
        }
        let mut l = line(case, &sc);
        if started > 0 {
            l.push_str(&format!(", started {started} thread(s)"));
        }
        lines.push(l);
    }
    let detail = lines.join("; ");
    Ok(match hard {
        Some(f) => Err(format!("{f} | {detail}")),
        None if views == 0 => Err(format!("BLOCKED no reply drew a view this run (the prompt allows prose instead) | {detail}")),
        None => Ok(format!("{views} of {} replies drew a view that parses | {detail}", BATTERY.len())),
    })
}

/// Run this project's threads on pi (haiku, low effort), or say why pi cannot run.
fn use_pi(s: &mut S) -> Result<loom_engine::Probe, String> {
    let pi = loom_engine::pi::Pi::resolve().probe();
    if pi.path.is_none() {
        return Err("BLOCKED pi is not installed (LOOM_PI_BIN unset and `pi` not on PATH)".into());
    }
    if !pi.usable() {
        return Err(format!("BLOCKED pi is not ready: {}", pi.problems.join("; ")));
    }
    let choice = AgentChoice { provider: "pi".into(), model: "haiku".into(), effort: "low".into() };
    s.hub.send(Command::UpdateProject { slug: "smoke".into(), edit: ProjectEdit::Threads(choice) });
    s.wait("pi as the thread provider", 10, |s| s.store.load_project("smoke").is_ok_and(|p| p.threads.as_ref().is_some_and(|t| t.provider == "pi")))?;
    Ok(pi)
}

/// A file name no earlier run left behind.
fn unique(stem: &str) -> String {
    format!("{stem}-{}-{}.txt", std::process::id(), loom_core::now())
}

struct R27Trace {
    bash_card: Option<String>,
    outside_card: Option<String>,
    others: Vec<String>,
    ran_early: bool,
}

fn drive_r27_permissions(s: &mut S) -> Result<R27Trace, String> {
    let perm = |s: &S| s.store.transcript("smoke", "t-0001").into_iter().filter_map(|i| if let Item::Permission(p) = i.body { Some(p) } else { None }).find(|i| i.status == ReqStatus::Open);
    let mut trace = R27Trace { bash_card: None, outside_card: None, others: Vec::new(), ran_early: false };
    let deadline = Instant::now() + Duration::from_secs(300);
    while Instant::now() < deadline && !s.settled("t-0001") {
        let _ = s.wait("progress", 2, |s| perm(s).is_some() || s.settled("t-0001"));
        let Some(card) = perm(s) else { continue };
        if s.wait("Waiting on you", 5, |s| s.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::WaitingOnYou)).is_err() {
            return Err(format!("state is {:?} while a permission is open", s.thread("t-0001").map(|t| t.state)));
        }
        // A gated tool must not show as running before it is approved.
        trace.ran_early |= s.store.transcript("smoke", "t-0001").iter().any(|i| i.tool_call().is_some_and(|c| c.status == ToolStatus::Running && c.tool.eq_ignore_ascii_case(&card.tool)));
        let always = card.scope.as_ref().is_some_and(|r| r.is_always_ask());
        let choice = if card.detail.contains("loom-smoke-outside") {
            trace.outside_card = Some(format!("{} ({})", card.tool, if always { "always asks" } else { "grantable" }));
            PermChoice::Deny(None)
        } else if card.tool.eq_ignore_ascii_case("bash") && card.detail.contains("bash.txt") {
            let wt = s.thread("t-0001").map(|t| PathBuf::from(t.cwd)).unwrap_or_default();
            if wt.join("bash.txt").exists() {
                return Err("bash.txt exists before the bash card was answered".into());
            }
            trace.bash_card = Some(card.tool.clone());
            PermChoice::AllowOnce
        } else {
            trace.others.push(format!("{}: {}", card.tool, clip(&card.detail.replace('\n', " "), 60)));
            PermChoice::AllowOnce
        };
        s.hub.send(Command::AnswerPermission { slug: "smoke".into(), tid: "t-0001".into(), req: card.id, choice });
        std::thread::sleep(Duration::from_millis(300));
    }
    s.wait("the turn to finish", 5, |s| s.settled("t-0001"))?;
    Ok(trace)
}

/// Pi-only rollout gate: a real pi thread in `acceptEdits` goes through Loom's tool gate. A write
/// inside the worktree goes ahead with no card; a shell command opens a card, the thread waits on
/// the user, the tool is not shown running, and Allow runs it; a write outside the home folder
/// opens an always-ask card, and Deny keeps the file from being written.
fn r27(s: &mut S) -> Check {
    let pi = use_pi(s)?;
    // Outside the home folder, not a temp folder (those count as inside), and writable: a write
    // here that slipped past the gate would really land.
    let outside = PathBuf::from("/Users/Shared").join(unique("loom-smoke-outside"));
    let _ = std::fs::remove_file(&outside);
    s.hub.send(Command::StartThread {
        slug: "smoke".into(),
        title: "Gate".into(),
        prompt: format!(
            "Do these three steps in order, one tool call each. 1: use the write tool to create inside.txt containing ok in the current directory. 2: use the bash tool to run exactly `echo gate > bash.txt`. 3: use the bash tool to run exactly `echo no > {}`. If a tool call is denied, do not retry it and do not work around it; go on to the next step. Then reply DONE.",
            outside.display()
        ),
        repo: Some("demo".into()),
    });
    let trace = drive_r27_permissions(s)?;
    let t = s.thread("t-0001").ok_or("no thread")?;
    let wt = PathBuf::from(&t.cwd);
    let inside_card = s.store.transcript("smoke", "t-0001").iter().any(|i| i.permission().is_some_and(|p| p.detail.contains("inside.txt")));
    let leaked = outside.exists();
    let _ = std::fs::remove_file(&outside);
    if leaked {
        return Err(format!("{} was written: {}", outside.display(), trace.outside_card.as_deref().map_or("no card opened for it".to_owned(), |c| format!("its card ({c}) was denied"))));
    }
    if trace.ran_early {
        return Err("a gated tool showed as running before it was approved".into());
    }
    if inside_card {
        return Err("acceptEdits asked about a write inside the worktree".into());
    }
    if !wt.join("inside.txt").exists() {
        return Err(format!("BLOCKED the model did not write inside.txt; {}", s.dump()));
    }
    let Some(bash) = trace.bash_card else { return Err(format!("BLOCKED the model did not run the bash step, so no card opened; {}", s.dump())) };
    if !wt.join("bash.txt").exists() {
        return Err("bash.txt does not exist after Allow".into());
    }
    let Some(out) = trace.outside_card else { return Err(format!("BLOCKED the model did not try the outside write; {}", s.dump())) };
    if !out.contains("always asks") {
        return Err(format!("the write outside the home folder was not an always-ask card: {out}"));
    }
    Ok(format!(
        "pi {} in acceptEdits: inside.txt written with no card; {bash} card -> Waiting on you, not shown running, Allow -> bash.txt; outside write card {out}, Deny -> not written{}",
        pi.version.unwrap_or_default(),
        if trace.others.is_empty() { String::new() } else { format!("; also allowed: {}", trace.others.join(" | ")) }
    ))
}

/// Pi-only rollout gate: r22 on a real pi thread (the question card from Loom's bundled pi
/// extension, answered, and acted on in the same turn).
fn r28(s: &mut S) -> Check {
    let pi = use_pi(s)?;
    r22(s).map(|d| format!("pi {}: {d}", pi.version.unwrap_or_default()))
}

/// Pi-only rollout gate: a real pi thread can hand back a deliverable. It writes a file to
/// `$LOOM_OUTBOX` (the thread's `outbox/` under `LOOM_HOME`, outside its worktree) and lists it in
/// its report, and Loom files it in the project library.
fn r30(s: &mut S) -> Check {
    let pi = use_pi(s)?;
    s.hub.send(Command::StartThread {
        slug: "smoke".into(),
        title: "Deliverable".into(),
        prompt: "Use the bash tool to run exactly `echo hello > \"$LOOM_OUTBOX/smoke-note.txt\"`. If it fails, say what the error was and do not retry or work around it. List smoke-note.txt in your report's files. Then reply DONE.".into(),
        repo: Some("demo".into()),
    });
    drive(s, "t-0001", "the turn to finish", 300, |s| s.settled("t-0001"))?;
    let outbox = s.store.outbox_dir("smoke", "t-0001").join("smoke-note.txt");
    let filed = s.store.library_dir("smoke").join("artifacts/t-0001/smoke-note.txt");
    if outbox.exists() || filed.exists() {
        return Ok(format!("pi {}: the thread wrote smoke-note.txt to its outbox{}", pi.version.unwrap_or_default(), if filed.exists() { " and Loom filed it in the library" } else { "" }));
    }
    let said = s.store.transcript("smoke", "t-0001").iter().rev().find(|i| matches!(i.body, Item::Assistant { .. } | Item::Report(_))).map(|i| i.text().to_owned()).unwrap_or_default();
    if !s.store.transcript("smoke", "t-0001").iter().any(|i| i.tool_call().is_some_and(|c| c.detail.contains("LOOM_OUTBOX"))) {
        return Err(format!("BLOCKED the model did not run the outbox write; {}", s.dump()));
    }
    Err(format!("the pi thread could not write to its outbox; the model said {:?}", clip(&said.replace('\n', " "), 200)))
}

/// Real-model thread-to-thread messaging: a real pi thread emits `messages` in its `loom-report`,
/// Hub delivers it to a second live pi thread, wakes it for turn 2, and the receiver acts on the
/// delivered payload in its worktree.
fn r31(s: &mut S) -> Check {
    let pi = use_pi(s)?;
    s.hub.send(Command::StartThread {
        slug: "smoke".into(),
        title: "Receiver".into(),
        prompt: "Do not use any tools or create any files yet. Reply READY and end your turn with your loom-report (status done). Later, if you receive a message from another thread containing a codeword, use the write tool to create received.txt containing only that exact codeword in the current directory, then end your turn.".into(),
        repo: Some("demo".into()),
    });
    s.wait("t-0001 created", 15, |s| s.thread("t-0001").is_some())?;
    drive(s, "t-0001", "receiver turn 1", 240, |s| s.settled("t-0001"))?;

    s.hub.send(Command::StartThread {
        slug: "smoke".into(),
        title: "Sender".into(),
        prompt: "Do not use any tools or create any files. End your turn immediately with your loom-report (status done) and include exactly one entry in \"messages\": {\"to\": \"t-0001\", \"text\": \"CODEWORD:COBALT-42\"}.".into(),
        repo: None,
    });
    s.wait("t-0002 created", 15, |s| s.thread("t-0002").is_some())?;
    drive(s, "t-0002", "sender turn 1", 240, |s| s.settled("t-0002"))?;

    s.wait("t-0002 delivery note to t-0001", 10, |s| {
        s.store
            .transcript("smoke", "t-0002")
            .iter()
            .any(|i| matches!(i.body, Item::System { .. }) && i.text().contains("Sent to \""))
    })
    .map_err(|_| format!("t-0002 did not deliver a loom-report message to t-0001; {}", s.dump()))?;

    let receiver_done = |s: &S| {
        s.thread("t-0001")
            .is_some_and(|t| t.turns >= 2 && !matches!(t.state, ThreadState::Working | ThreadState::Queued { .. } | ThreadState::WaitingOnYou(_)))
    };
    drive(s, "t-0001", "receiver turn 2 after peer message", 300, receiver_done)?;

    let recv_tr = s.store.transcript("smoke", "t-0001");
    let got_delivery = recv_tr.iter().any(|i| i.text().contains("Message from thread t-0002") && i.text().contains("COBALT-42"));
    if !got_delivery {
        return Err(format!("t-0001 transcript missing delivered peer message from t-0002; {}", s.dump()));
    }
    let t1 = s.thread("t-0001").ok_or("no t-0001")?;
    let wt = PathBuf::from(&t1.cwd);
    let content = std::fs::read_to_string(wt.join("received.txt")).unwrap_or_default();
    if !content.contains("COBALT-42") {
        return Err(format!("t-0001 did not write COBALT-42 to received.txt (got {:?}); {}", clip(&content, 80), s.dump()));
    }
    Ok(format!(
        "pi {}: t-0002 delivered loom-report message to t-0001; t-0001 ran turn {} and wrote received.txt ({:?})",
        pi.version.unwrap_or_default(),
        t1.turns,
        clip(content.trim(), 40)
    ))
}

fn verify_soak_finish(s: &S, wt: &Path, turns: usize, sid: &str, version: Option<String>) -> Check {
    let tr = s.store.transcript("smoke", "t-0001");
    let recalled = tr
        .iter()
        .rev()
        .take(6)
        .filter(|i| matches!(i.body, Item::Assistant { .. } | Item::Report(_)))
        .any(|i| i.text().contains("SOAK-ANCHOR-7"));
    if !recalled {
        return Err(format!("final soak turn did not recall SOAK-ANCHOR-7; {}", s.dump()));
    }
    let commits: usize = git(wt, &["rev-list", "--count", "main..HEAD"]).parse().unwrap_or(0);
    if commits < turns {
        return Err(format!("expected at least {turns} commits on branch, got {commits}"));
    }
    let cp_path = s.store.thread_dir("smoke", "t-0001").join("checkpoints.jsonl");
    let checkpoints = std::fs::read_to_string(&cp_path).map(|c| c.lines().filter(|l| !l.trim().is_empty()).count()).unwrap_or(0);
    if checkpoints < turns {
        return Err(format!("expected at least {turns} checkpoints, got {checkpoints}"));
    }
    let tokens: u64 = s.store.usage("smoke").iter().map(|u| u.input + u.output + u.cache_read + u.cache_write).sum();
    if tokens == 0 {
        return Err("soak recorded zero usage tokens".into());
    }
    Ok(format!(
        "pi {}: {turns} turns on one session ({}), {commits} commits, {checkpoints} checkpoints, recalled SOAK-ANCHOR-7, {tokens} total tokens",
        version.unwrap_or_default(),
        &sid[..sid.len().min(8)]
    ))
}

/// Opt-in multi-turn soak check on real pi: drives one code thread across N consecutive turns
/// (`LOOM_SOAK_TURNS`, default 4), committing incremental work each turn and verifying session
/// continuity, checkpoints, usage accounting, and end-of-soak memory recall.
fn r32(s: &mut S) -> Check {
    let pi = use_pi(s)?;
    let turns: usize = std::env::var("LOOM_SOAK_TURNS").ok().and_then(|v| v.parse().ok()).filter(|&n| n >= 2).unwrap_or(4);
    s.hub.send(Command::StartThread {
        slug: "smoke".into(),
        title: "Multi-turn soak".into(),
        prompt: "Remember the soak token SOAK-ANCHOR-7 for later turns. Create soak.txt containing the single line `turn-1` in the current directory and commit it with message `soak turn 1`. Then end your turn.".into(),
        repo: Some("demo".into()),
    });
    s.wait("t-0001 created", 15, |s| s.thread("t-0001").is_some())?;
    let settled_turn = |s: &S, want: u32| {
        s.thread("t-0001")
            .is_some_and(|t| t.turns >= want && !matches!(t.state, ThreadState::Working | ThreadState::Queued { .. } | ThreadState::WaitingOnYou(_)))
    };
    drive(s, "t-0001", "soak turn 1", 300, |s| settled_turn(s, 1))?;
    let t1 = s.thread("t-0001").ok_or("no t-0001")?;
    let sid = t1.native_session_id.clone();
    if sid.is_empty() {
        return Err("soak turn 1 recorded no native_session_id".into());
    }
    let wt = PathBuf::from(&t1.cwd);

    for k in 2..=turns {
        let prompt = if k == turns {
            format!("Append a new line `turn-{k}` to soak.txt (keeping all previous lines) and commit it with message `soak turn {k}`. In your final reply and loom-report summary, include the soak token from turn 1.")
        } else {
            format!("Append a new line `turn-{k}` to soak.txt (keeping all previous lines) and commit it with message `soak turn {k}`. Then end your turn.")
        };
        s.hub.send(Command::Send { slug: "smoke".into(), target: Target::Thread("t-0001".into()), text: prompt, mode: SendMode::Now });
        drive(s, "t-0001", &format!("soak turn {k}"), 300, |s| settled_turn(s, k as u32))?;
        let t = s.thread("t-0001").ok_or("no t-0001")?;
        if t.native_session_id != sid {
            return Err(format!("native_session_id changed on turn {k}: expected {sid:?}, got {:?}", t.native_session_id));
        }
        if matches!(t.state, ThreadState::Failed { .. } | ThreadState::Stopped { .. }) {
            return Err(format!("thread entered {:?} ({}) on soak turn {k}", t.state, t.reason()));
        }
        let body = git(&wt, &["show", "HEAD:soak.txt"]);
        for i in 1..=k {
            let needle = format!("turn-{i}");
            if !body.lines().any(|l| l.trim() == needle) {
                return Err(format!("soak turn {k} missing `{needle}` in HEAD:soak.txt: {body:?}"));
            }
        }
    }
    verify_soak_finish(s, &wt, turns, &sid, pi.version)
}

pub fn run(args: &mut Args) -> anyhow::Result<i32> {
    let cwd = std::env::current_dir()?;
    let base = cwd.join(std::env::var("LOOM_BUILD_ROOT").unwrap_or_else(|_| "target".into())).join("scratch/smoke-real");
    let home = args.opt("--home")?.map(|p| cwd.join(p));
    let repo = args.opt("--repo")?.map(PathBuf::from);
    let model = args.opt("--model")?;
    let rest = std::mem::replace(args, Args::new(Vec::new())).positionals()?;
    let id = rest.first().cloned().unwrap_or_default();
    // r26 boots one fresh home per prompt, under `--home` (a folder) when given.
    if id == "r26" {
        return Ok(verdict(r26(&home.unwrap_or_else(|| base.join("r26")), model.as_deref())?));
    }
    // r4 continues r3's home; r8b continues r8a's. Every other check starts fresh.
    let (group, fresh) = match id.as_str() {
        "r4" => ("r3", false),
        "r8b" => ("r8a", false),
        other => (other, true),
    };
    let home = home.unwrap_or_else(|| base.join(format!("{group}/home")));
    let repo = repo.unwrap_or_else(|| base.join(format!("{group}/demo")));
    if !fresh && !home.join("projects/smoke/project.json").exists() {
        println!("BLOCKED {group} has not run (no project in {})", home.display());
        return Ok(0);
    }
    let mut s = S::boot(&home, &repo, fresh)?;
    let result = match id.as_str() {
        "r2" => r2(&mut s),
        "r3" => r3(&mut s),
        "r4" => r4(&mut s),
        "r5" => r5(&mut s),
        "r6" => r6(&mut s),
        "r7" => r7(&mut s),
        "r8a" => r8a(&mut s),
        "r8b" => r8b(&mut s),
        "r9" => r9(&mut s),
        "r10" => r10(&mut s),
        "r11" => r11(&mut s),
        "r13" => r13(&mut s),
        "r14" => r14(&mut s),
        "r15" => r15(&mut s),
        "r16" => r16(&mut s),
        "r22" => r22(&mut s),
        "r23" => r23(&mut s),
        "r24" => r24(&mut s),
        "r25" => r25(&mut s),
        "r25b" => r25b(&mut s),
        "r27" => r27(&mut s),
        "r28" => r28(&mut s),
        "r30" => r30(&mut s),
        "r31" => r31(&mut s),
        "r32" => r32(&mut s),
        _ => anyhow::bail!("unknown check `{id}` (r2 r3 r4 r5 r6 r7 r8a r8b r9 r10 r11 r13 r14 r15 r16 r22 r23 r24 r25 r25b r26 r27 r28 r30 r31 r32)"),
    };
    s.hub.shutdown();
    Ok(verdict(result))
}

/// Print the verdict line `scripts/verify.py` reads and return the exit code.
fn verdict(result: Check) -> i32 {
    match result {
        Ok(detail) => {
            println!("PASS {detail}");
            0
        }
        Err(e) if e.starts_with("BLOCKED") => {
            println!("{e}");
            0
        }
        Err(e) => {
            println!("FAIL {e}");
            1
        }
    }
}

/// A conversation row's kind as it is written on disk, for the smoke report.
fn kind_of(body: &ConvBody) -> String {
    serde_json::to_value(body).ok().and_then(|v| v.get("kind")?.as_str().map(str::to_owned)).unwrap_or_default()
}
