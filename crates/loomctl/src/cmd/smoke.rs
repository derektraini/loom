//! `loomctl smoke <check>`: the real-CLI product checks from the plan (R2–R9), driven through
//! the real hub against the user's signed-in `claude`. Coordinator and threads run on `haiku` at
//! low effort with a per-call budget, in a throwaway home and repository.
//!
//! The last line is the verdict `scripts/verify.py` reads: `PASS …`, `FAIL …` or `BLOCKED …`.

use crate::args::Args;
use loom_core::hub::{self, Command, HubHandle, HubOptions, PermChoice, ProjectPatch, SendMode, UiEvent};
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
    loom_engine::proc::output_locked(std::process::Command::new("git").arg("-C").arg(dir).args(args)).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned()).unwrap_or_default()
}

impl S {
    fn boot(home: &Path, repo: &Path, fresh: bool) -> anyhow::Result<S> {
        if fresh {
            let _ = std::fs::remove_dir_all(home);
            let _ = std::fs::remove_dir_all(repo);
            // Worktrees of an earlier run live beside the home.
            let _ = std::fs::remove_dir_all(home.with_extension("worktrees"));
            std::fs::create_dir_all(repo)?;
            git(repo, &["init", "-q", "-b", "main"]);
            git(repo, &["config", "user.name", "Loom smoke"]);
            git(repo, &["config", "user.email", "smoke@example.invalid"]);
            std::fs::write(repo.join("README.md"), "# demo\n\nA throwaway repository for Loom's smoke test.\n")?;
            git(repo, &["add", "-A"]);
            git(repo, &["commit", "-q", "-m", "init"]);
        }
        let store = Store::new(home);
        if fresh {
            let mut cfg = Config { worktree_root: Some(home.with_extension("worktrees").to_string_lossy().into_owned()), max_budget_usd: Some(0.25), ..Config::default() };
            cfg.default_coordinator = AgentChoice { provider: "claude".into(), model: "haiku".into(), effort: "low".into() };
            cfg.default_threads = AgentChoice { provider: "claude".into(), model: "haiku".into(), effort: "low".into() };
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
                format!("{} {:?} [{}] turns={} prepared={} worktree={} checkpoints={} run_seq={}", t.id, t.state, t.reason, t.turns, t.prepared, std::path::Path::new(&t.cwd).exists(), dir.join("checkpoints.jsonl").exists(), t.run_seq)
            })
            .collect();
        let conv: Vec<String> = self.conv().iter().rev().take(6).rev().map(|e| format!("{}:{}", e.kind, clip(&e.text.replace('\n', " "), 100))).collect();
        format!("threads: [{}] conversation tail: [{}]", threads.join("; "), conv.join(" | "))
    }

    fn send(&self, text: &str) {
        self.hub.send(Command::SendUser { slug: self.slug.clone(), text: text.into() });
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
        self.conv().iter().skip(after).any(|e| matches!(e.kind.as_str(), "coordinator" | "thread_card" | "route_choice" | "suggestions"))
    }
    /// A routing failure is reported as such, not papered over.
    fn route_failed(&self) -> Option<String> {
        self.conv().iter().find(|e| e.kind == "route_choice").map(|e| format!("the coordinator's envelope failed and the manual chooser was shown for: {}", clip(&e.text, 80)))
    }
    fn settled(&self, tid: &str) -> bool {
        self.thread(tid).is_some_and(|t| t.turns >= 1 && !matches!(t.state, ThreadState::Working | ThreadState::Queued))
    }
}

fn r2(s: &mut S) -> Check {
    s.send("What is 2+2? Answer with just the number.");
    s.wait("an answer", 150, |s| s.replied(1))?;
    if let Some(f) = s.route_failed() {
        return Err(f);
    }
    let conv = s.conv();
    let answer = conv.iter().find(|e| e.kind == "coordinator").map(|e| e.text.clone()).ok_or("no coordinator reply")?;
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
        return Err(format!("hello.txt is not committed with `hi` on the branch (got {committed:?}); state {:?} reason {:?}", t.state, t.reason));
    }
    if s.repo.join("hello.txt").exists() {
        return Err("hello.txt leaked into the main checkout".into());
    }
    if t.state != ThreadState::ReadyForReview {
        return Err(format!("state is {:?} ({}), expected ReadyForReview", t.state, t.reason));
    }
    Ok(format!("one thread on {branch}, commit has hello.txt=hi, state Ready for review, report: {:?}", clip(&t.last_report, 80)))
}

fn r4(s: &mut S) -> Check {
    let Some(before) = s.thread("t-0001") else { return Err("BLOCKED r3 has not produced t-0001 in this home".into()) };
    let n = s.conv().len();
    s.send("In that same hello.txt thread: also add a second file named bye.txt containing bye, and commit it.");
    s.wait("the follow-up turn", 420, |s| s.thread("t-0001").is_some_and(|t| t.turns > before.turns && !matches!(t.state, ThreadState::Working | ThreadState::Queued)) || s.threads().len() > 1 || s.route_failed().is_some())?;
    if let Some(f) = s.route_failed() {
        return Err(f);
    }
    if s.threads().len() != 1 {
        return Err(format!("the follow-up started a new thread instead of reusing t-0001 ({} threads); {}", s.threads().len(), s.dump()));
    }
    let t = s.thread("t-0001").unwrap();
    if t.native_session_id != before.native_session_id {
        return Err("the native session id changed".into());
    }
    let wt = PathBuf::from(&t.cwd);
    if git(&wt, &["show", "HEAD:bye.txt"]).trim() != "bye" {
        return Err(format!("bye.txt was not committed; state {:?} {}", t.state, t.reason));
    }
    let _ = n;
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
    s.hub.send(Command::UpdateProject { slug: "smoke".into(), patch: ProjectPatch { permission_mode: Some("manual".into()), ..ProjectPatch::default() } });
    s.wait("manual mode", 10, |s| s.store.load_project("smoke").is_ok_and(|p| p.permission_mode == "manual"))?;
    s.hub.send(Command::StartThread { slug: "smoke".into(), title: "Write a file".into(), prompt: "Use the Write tool to create a file named perm.txt containing ok in the current directory. Do not use Bash.".into(), repo: Some("demo".into()) });
    let open = |s: &S| s.store.transcript("smoke", "t-0001").into_iter().find(|i| i.kind == "permission" && i.status == "open").map(|i| (i.id, i.tool));
    s.wait("a permission request", 240, |s| open(s).is_some() || s.settled("t-0001"))?;
    let Some((req, tool)) = open(s) else { return Err(format!("the turn ended without asking for permission; {}", s.dump())) };
    // The transcript item is written just before the state change; give the state its moment.
    if s.wait("the thread to be Waiting on you", 5, |s| s.thread("t-0001").is_some_and(|t| t.state == ThreadState::WaitingOnYou)).is_err() {
        return Err(format!("state is {:?} while a permission is open", s.thread("t-0001").map(|t| t.state)));
    }
    let t = s.thread("t-0001").unwrap();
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
    let running = |s: &S| s.thread("t-0001").is_some_and(|t| t.state == ThreadState::Working && t.started) && s.store.transcript("smoke", "t-0001").iter().any(|i| i.kind == "tool" && i.status == "running");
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
    let sid = s.thread("t-0001").unwrap().native_session_id;
    let t0 = Instant::now();
    s.hub.send(Command::StopThread { slug: "smoke".into(), tid: "t-0001".into() });
    s.wait("the interrupt", 30, |s| s.thread("t-0001").is_some_and(|t| t.state == ThreadState::Stopped))?;
    let took = t0.elapsed().as_secs_f64();
    if took > 5.0 {
        return Err(format!("the interrupt took {took:.1}s"));
    }
    let turns = s.thread("t-0001").unwrap().turns;
    s.hub.send(Command::SendThread { slug: "smoke".into(), tid: "t-0001".into(), text: "Do not run anything. Reply with the single word RESUMED.".into() });
    s.wait("the next turn", 240, |s| s.thread("t-0001").is_some_and(|t| t.turns > turns && t.state != ThreadState::Working))?;
    let t = s.thread("t-0001").unwrap();
    if t.native_session_id != sid {
        return Err("the session id changed after the interrupt".into());
    }
    let said = s.store.transcript("smoke", "t-0001").iter().rev().find(|i| i.kind == "assistant" || i.kind == "report").map(|i| i.text.clone()).unwrap_or_default();
    Ok(format!("interrupted in {took:.2}s -> Idle; next message resumed session {} (reply {:?})", &sid[..8], clip(&said, 40)))
}

fn r8a(s: &mut S) -> Check {
    long_running(s)?;
    // Die like a crash: no shutdown, the worker is left running for the next launch to find.
    println!("PASS thread t-0001 is Working; exiting abruptly to simulate a kill");
    std::process::exit(0);
}

fn r8b(s: &mut S) -> Check {
    let Some(t) = s.thread("t-0001") else { return Err("BLOCKED r8a has not run in this home".into()) };
    s.wait("recovery", 20, |s| s.thread("t-0001").is_some_and(|t| t.state == ThreadState::Stopped))?;
    let children = std::fs::read_to_string(s.store.run_dir().join("children.json")).unwrap_or_default();
    if children.contains("\"pgid\"") {
        return Err(format!("stale children are still registered: {children}"));
    }
    let asleep = loom_engine::proc::output_locked(std::process::Command::new("pgrep").args(["-f", "time.sleep(90)"])).map(|o| !o.stdout.is_empty()).unwrap_or(false);
    let turns = t.turns;
    s.hub.send(Command::SendThread { slug: "smoke".into(), tid: "t-0001".into(), text: "Do not run anything. Reply with the single word BACK.".into() });
    s.wait("the resumed turn", 240, |s| s.thread("t-0001").is_some_and(|x| x.turns > turns && x.state != ThreadState::Working))?;
    let now = s.thread("t-0001").unwrap();
    if now.native_session_id != t.native_session_id {
        return Err("the session id changed across the restart".into());
    }
    let reason = now.reason.clone();
    let _ = reason;
    let recovered = s.store.transcript("smoke", "t-0001").iter().any(|i| i.kind == "system" && i.text.contains("Nothing was re-sent"));
    if !recovered {
        return Err("the transcript has no recovery note".into());
    }
    Ok(format!("after a kill mid-turn the thread came back Idle with a \"nothing was re-sent\" note{}{}, and a message resumed the same session", "",  if asleep { "; the tool call's own child process was still visible to pgrep" } else { "; the orphaned worker group was reaped" }))
}

fn r9(s: &mut S) -> Check {
    s.send("Two separate tasks for the demo repository, one thread each: (1) create a.txt containing A and commit it; (2) create b.txt containing B and commit it.");
    s.wait("two threads", 180, |s| s.threads().len() >= 2 || s.route_failed().is_some())?;
    if let Some(f) = s.route_failed() {
        return Err(f);
    }
    s.wait("both threads to finish", 600, |s| s.threads().iter().all(|t| t.turns >= 1 && !matches!(t.state, ThreadState::Working | ThreadState::Queued)))?;
    let ts = s.threads();
    if ts.len() != 2 {
        return Err(format!("expected two threads, found {}", ts.len()));
    }
    let (a, b) = (&ts[0], &ts[1]);
    if a.cwd == b.cwd || a.branch == b.branch {
        return Err("the threads share a worktree or branch".into());
    }
    let files = |t: &ThreadMeta| git(Path::new(&t.cwd), &["ls-tree", "--name-only", "HEAD"]);
    let (fa, fb) = (files(a), files(b));
    let ok = (fa.contains("a.txt") && fb.contains("b.txt") && !fa.contains("b.txt") && !fb.contains("a.txt")) || (fa.contains("b.txt") && fb.contains("a.txt") && !fa.contains("a.txt") && !fb.contains("b.txt"));
    if !ok {
        return Err(format!("cross-talk or missing commits: {} has [{}], {} has [{}]", a.id, fa.replace('\n', " "), b.id, fb.replace('\n', " ")));
    }
    Ok(format!("two threads, distinct worktrees and branches ({} / {}), each with only its own file", a.branch.clone().unwrap_or_default(), b.branch.clone().unwrap_or_default()))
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
    s.hub.send(Command::UpdateProject { slug: "smoke".into(), patch: ProjectPatch { threads: Some(choice), ..ProjectPatch::default() } });
    s.wait("pi as the thread provider", 10, |s| s.store.load_project("smoke").is_ok_and(|p| p.threads.provider == "pi"))?;
    s.hub.send(Command::StartThread { slug: "smoke".into(), title: "Pi ping".into(), prompt: "Do not use any tools. Reply with the single word PONG and remember the word BANANA.".into(), repo: None });
    s.wait("the pi turn", 240, |s| s.settled("t-0001"))?;
    let t = s.thread("t-0001").ok_or("no thread")?;
    if t.provider != "pi" {
        return Err(format!("the thread ran on {}", t.provider));
    }
    let tr = s.store.transcript("smoke", "t-0001");
    let said: String = tr.iter().filter(|i| i.kind == "assistant" || i.kind == "report").map(|i| i.text.clone()).collect::<Vec<_>>().join(" ");
    if !said.to_uppercase().contains("PONG") {
        return Err(format!("no PONG in the transcript; state {:?} ({}); said {:?}", t.state, t.reason, clip(&said, 200)));
    }
    let rows: Vec<UsageRow> = s.store.usage("smoke").into_iter().filter(|r| r.scope == "thread").collect();
    let Some(u) = rows.first() else { return Err("no usage row for the pi thread".into()) };
    if u.provider != "pi" || u.input + u.output + u.cache_read + u.cache_write == 0 {
        return Err(format!("usage row is wrong: provider {} tokens {}", u.provider, u.input + u.output));
    }
    // A follow-up reopens the same pi session and still knows the word.
    s.hub.send(Command::SendThread { slug: "smoke".into(), tid: "t-0001".into(), text: "Do not use any tools. What word did I ask you to remember? Reply with just that word.".into() });
    s.wait("the second pi turn", 240, |s| s.thread("t-0001").is_some_and(|x| x.turns >= 2 && x.state != ThreadState::Working))?;
    let tr = s.store.transcript("smoke", "t-0001");
    let last = tr.iter().rev().find(|i| i.kind == "assistant" || i.kind == "report").map(|i| i.text.clone()).unwrap_or_default();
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
    let a = named(s).unwrap();
    if a.turn_started <= 0 || a.last_event < a.turn_started {
        return Err(format!("activity times are wrong: {a:?}"));
    }
    s.hub.send(Command::StopThread { slug: "smoke".into(), tid: "t-0001".into() });
    s.wait("the interrupt", 30, |s| s.thread("t-0001").is_some_and(|t| t.state == ThreadState::Stopped))?;
    s.wait("the activity list to empty", 10, |s| s.events.iter().rev().find_map(|e| if let UiEvent::Activity { items, .. } = e { Some(items.is_empty()) } else { None }).unwrap_or(false))?;
    Ok(format!("a real Bash call was named {:?} with its turn start; the list emptied when the turn ended", a.action))
}

/// P2: the plan-limit meters behind the Overview's limits strip, from a real `claude` turn.
fn r12(s: &mut S) -> Check {
    let before = s.conv().len();
    s.send("What is 2+2? Answer with just the number.");
    s.wait("the coordinator's reply", 180, |s| s.replied(before))?;
    if let Some(why) = s.route_failed() {
        return Err(why);
    }
    let limits = |s: &S| s.events.iter().rev().find_map(|e| if let UiEvent::Limits(l) = e { l.iter().find(|m| m.provider == "claude").cloned() } else { None });
    s.wait("the limits event", 20, |s| limits(s).is_some())?;
    let m = limits(s).unwrap();
    let now = loom_core::now();
    let (Some(five), Some(seven)) = (m.five_hour, m.seven_day) else { return Err(format!("the CLI reported no window utilisation: {m:?}")) };
    let (Some(r5), Some(r7)) = (m.five_hour_resets_at, m.seven_day_resets_at) else { return Err(format!("the CLI reported no per-window reset times: {m:?}")) };
    if r5 <= now || r7 <= now || r7 < r5 {
        return Err(format!("reset times are not in the future or out of order: 5h {r5}, 7d {r7}, now {now}"));
    }
    if !s.store.home.join("limits.json").exists() {
        return Err("limits.json was not written".into());
    }
    Ok(format!("claude reported 5h {:.0}% (resets in {} min) and 7d {:.0}% (resets in {:.1} d), status {}; persisted to limits.json", five * 100.0, (r5 - now) / 60, seven * 100.0, (r7 - now) as f64 / 86_400.0, m.status))
}

/// P3: Enter while a real `claude` turn runs steers that turn (no second turn).
fn r13(s: &mut S) -> Check {
    long_running(s)?;
    s.hub.send(Command::SendThreadWith { slug: "smoke".into(), tid: "t-0001".into(), text: "One more instruction for this same task: when the command has finished, end your reply with the single word BANANA.".into(), mode: SendMode::Steer });
    s.wait("the turn to end", 240, |s| s.settled("t-0001"))?;
    // Give a (wrong) second turn the chance to show up before counting.
    std::thread::sleep(Duration::from_secs(3));
    let t = s.thread("t-0001").ok_or("no thread")?;
    let tr = s.store.transcript("smoke", "t-0001");
    let msg = tr.iter().find(|i| i.kind == "user" && i.text.contains("BANANA")).ok_or("the steering message is not in the transcript")?;
    if msg.status != "sent" {
        return Err(format!("the steering message was not delivered: status {}", msg.status));
    }
    if msg.detail != "steered" || t.turns != 1 {
        return Err(format!("the message was not folded into the running turn: detail {:?}, turns {} (state {:?}, {})", msg.detail, t.turns, t.state, t.reason));
    }
    // Everything the turn said: the reply text comes before the report block that closes it.
    let said: String = tr.iter().filter(|i| i.kind == "assistant" || i.kind == "report").map(|i| i.text.clone()).collect::<Vec<_>>().join(" ");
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
    s.hub.send(Command::UpdateProject { slug: "smoke".into(), patch: ProjectPatch { threads: Some(choice), ..ProjectPatch::default() } });
    s.wait("pi as the thread provider", 10, |s| s.store.load_project("smoke").is_ok_and(|p| p.threads.provider == "pi"))?;
    s.hub.send(Command::StartThread { slug: "smoke".into(), title: "Pi long task".into(), prompt: format!("Run exactly this shell command with your bash tool, in the foreground, and nothing else: `{LONG_COMMAND}`. When it finishes reply DONE."), repo: None });
    let running = |s: &S| s.thread("t-0001").is_some_and(|t| t.state == ThreadState::Working) && s.store.transcript("smoke", "t-0001").iter().any(|i| i.kind == "tool" && i.status == "running");
    s.wait("the pi thread in its tool call", 180, |s| running(s) || s.settled("t-0001"))?;
    if !running(s) {
        return Err(format!("BLOCKED the pi worker did not run the long command, so there was no run to steer; {}", s.dump()));
    }
    s.hub.send(Command::SendThreadWith { slug: "smoke".into(), tid: "t-0001".into(), text: "One more instruction for this same task: when the command has finished, end your reply with the single word BANANA.".into(), mode: SendMode::Steer });
    s.wait("the pi run to settle", 240, |s| s.settled("t-0001"))?;
    std::thread::sleep(Duration::from_secs(3));
    let t = s.thread("t-0001").ok_or("no thread")?;
    let tr = s.store.transcript("smoke", "t-0001");
    let msg = tr.iter().find(|i| i.kind == "user" && i.text.contains("BANANA")).ok_or("the steering message is not in the transcript")?;
    if msg.status != "sent" || matches!(t.state, ThreadState::WaitingOnYou | ThreadState::Failed) {
        return Err(format!("pi did not accept the steer: status {}, state {:?} ({})", msg.status, t.state, t.reason));
    }
    if t.turns != 1 {
        return Err(format!("the steer became a run of its own: turns {}", t.turns));
    }
    let said: String = tr.iter().filter(|i| i.kind == "assistant" || i.kind == "report").map(|i| i.text.clone()).collect::<Vec<_>>().join(" ");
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
    s.wait("the turn's checkpoint", 20, |s| rows(s).iter().any(|c| c.kind == "turn"))?;
    let cps = rows(s);
    let (start, turn) = (cps.iter().find(|c| c.kind == "start").ok_or("no start checkpoint")?.clone(), cps.iter().find(|c| c.kind == "turn").unwrap().clone());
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
    let undo = rows(s).into_iter().rev().find(|c| c.kind == "before_revert").ok_or("the revert was not checkpointed first")?;
    s.hub.send(Command::Revert { slug: "smoke".into(), tid: "t-0001".into(), id: undo.id, what: RevertWhat::Files });
    s.wait("the undo", 20, |_| dir.join("hello.txt").exists())?;
    // Chat to the start: the real CLI must accept a fresh session for the same thread.
    let old_session = t.native_session_id.clone();
    s.hub.send(Command::Revert { slug: "smoke".into(), tid: "t-0001".into(), id: start.id, what: RevertWhat::Chat });
    s.wait("the chat revert", 20, |s| s.thread("t-0001").is_some_and(|x| x.native_session_id != old_session))?;
    if s.store.transcript("smoke", "t-0001").iter().any(|i| i.kind == "report") {
        return Err("the transcript still holds the reverted turn".into());
    }
    let turns = s.thread("t-0001").unwrap().turns;
    s.hub.send(Command::SendThread { slug: "smoke".into(), tid: "t-0001".into(), text: "Do not use any tools. Have you created any file in this conversation? Answer with the single word YES or NO.".into() });
    s.wait("a turn on the fresh session", 240, |s| s.thread("t-0001").is_some_and(|x| x.turns > turns && x.state != ThreadState::Working))?;
    let after = s.thread("t-0001").unwrap();
    if matches!(after.state, ThreadState::WaitingOnYou | ThreadState::Failed) {
        return Err(format!("the fresh session failed: {}", after.reason));
    }
    let said: String = s.store.transcript("smoke", "t-0001").iter().filter(|i| i.kind == "assistant" || i.kind == "report").map(|i| i.text.clone()).collect::<Vec<_>>().join(" ");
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
    s.hub.send(Command::AddComment { slug: "smoke".into(), tid: "t-0001".into(), path: "greeting.txt".into(), side: "new".into(), line: 1, end_line: 1, line_text: before.lines().next().unwrap_or("").to_owned(), text: "Change this line so it says goodbye instead of hello.".into() });
    let comments = |s: &S| -> Vec<loom_core::comments::DiffComment> { loom_core::store::read_json(&s.store.thread_dir("smoke", "t-0001").join("comments.json")).unwrap_or_default() };
    s.wait("the comment saved", 10, |s| comments(s).len() == 1)?;
    let turns = t.turns;
    s.hub.send(Command::SendComments { slug: "smoke".into(), tid: "t-0001".into() });
    s.wait("the thread's next turn", 240, |s| s.thread("t-0001").is_some_and(|x| x.turns > turns && x.state != ThreadState::Working))?;
    let tr = s.store.transcript("smoke", "t-0001");
    let msgs: Vec<&TranscriptItem> = tr.iter().filter(|i| i.kind == "user" && i.text.starts_with("Review feedback on your changes")).collect();
    if msgs.len() != 1 || !msgs[0].text.contains("1. greeting.txt:1") {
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

/// Q1: a real thread told a code word on `from` continues on the other provider, which must
/// answer the code word from the handoff packet alone (its session is new).
fn handoff_check(s: &mut S, from: &str) -> Check {
    let to = loom_core::handoff::other_provider(from);
    let pi = loom_engine::pi::Pi::resolve().probe();
    if pi.path.is_none() {
        return Err("BLOCKED pi is not installed (LOOM_PI_BIN unset and `pi` not on PATH)".into());
    }
    if !pi.usable() {
        return Err(format!("BLOCKED pi is not ready: {}", pi.problems.join("; ")));
    }
    if from == "pi" {
        let choice = AgentChoice { provider: "pi".into(), model: "haiku".into(), effort: "low".into() };
        s.hub.send(Command::UpdateProject { slug: "smoke".into(), patch: ProjectPatch { threads: Some(choice), ..ProjectPatch::default() } });
        s.wait("pi as the thread provider", 10, |s| s.store.load_project("smoke").is_ok_and(|p| p.threads.provider == "pi"))?;
    }
    // A word no model could guess: only the earlier conversation holds it.
    let word = format!("ORCHID-{}", loom_core::now() % 100_000);
    s.hub.send(Command::StartThread { slug: "smoke".into(), title: "Code word".into(), prompt: format!("Do not use any tools. The code word for this thread is {word}. Remember it. Reply with just the word NOTED."), repo: None });
    s.wait(&format!("the first turn on {from}"), 240, |s| s.settled("t-0001"))?;
    let first = s.thread("t-0001").ok_or("no thread")?;
    if first.provider != from || matches!(first.state, ThreadState::WaitingOnYou | ThreadState::Failed) {
        return Err(format!("BLOCKED the first turn did not complete on {from}: provider {}, state {:?} ({})", first.provider, first.state, first.reason));
    }
    s.hub.send(Command::Handoff { slug: "smoke".into(), tid: "t-0001".into(), to: None });
    let done = |s: &S| s.store.transcript("smoke", "t-0001").iter().rev().find(|i| i.kind == "handoff").is_some_and(|i| i.status != "preparing");
    s.wait("the handoff", 240, done)?;
    let item = s.store.transcript("smoke", "t-0001").into_iter().rev().find(|i| i.kind == "handoff").unwrap();
    let t = s.thread("t-0001").ok_or("no thread")?;
    if item.status != "done" || t.provider != to {
        return Err(format!("the handoff did not complete: item {} ({}), provider {}", item.status, item.detail, t.provider));
    }
    if t.native_session_id == first.native_session_id || t.started {
        return Err("the receiving side did not get a fresh session".into());
    }
    let turns = t.turns;
    s.hub.send(Command::SendThread { slug: "smoke".into(), tid: "t-0001".into(), text: "Do not use any tools. What is this thread's code word? Reply with just the code word.".into() });
    s.wait(&format!("the turn on {to}"), 240, |s| s.thread("t-0001").is_some_and(|x| x.turns > turns && x.state != ThreadState::Working))?;
    let after = s.thread("t-0001").unwrap();
    if after.provider != to || matches!(after.state, ThreadState::WaitingOnYou | ThreadState::Failed) && after.limit_park.is_none() && after.last_report.is_empty() {
        return Err(format!("the turn on {to} failed: provider {}, state {:?} ({})", after.provider, after.state, after.reason));
    }
    let tr = s.store.transcript("smoke", "t-0001");
    let said: String = tr.iter().filter(|i| i.n > item.n && (i.kind == "assistant" || i.kind == "report")).map(|i| i.text.clone()).collect::<Vec<_>>().join(" ");
    if !said.to_uppercase().contains(&word) {
        return Err(format!("{to} did not know the code word {word}: it said {:?}", clip(&said, 200)));
    }
    let summary_by = if item.detail.starts_with("Summary written by") { "a summary written by the receiving provider's one-shot" } else { "a summary assembled from the record (the one-shot gave none)" };
    let rows: Vec<UsageRow> = s.store.usage("smoke").into_iter().filter(|r| r.thread.as_deref() == Some("t-0001")).collect();
    Ok(format!("a thread told {word} on {from} was handed off to {to} ({summary_by}); the fresh {to} session answered {:?}; usage rows by provider: {from} {}, {to} {}", clip(&said.replace('\n', " "), 60), rows.iter().filter(|r| r.provider == from).count(), rows.iter().filter(|r| r.provider == to).count()))
}

fn r17(s: &mut S) -> Check {
    handoff_check(s, "claude")
}

fn r18(s: &mut S) -> Check {
    handoff_check(s, "pi")
}

/// Q2: a real fan-out of 2 on a trivial task. Both attempts fork from one pinned commit, both are
/// listed with their data, one is picked and merged, the other is archived (worktree removed,
/// branch kept) and reopens with its files.
fn r19(s: &mut S) -> Check {
    let pinned = git(&s.repo, &["rev-parse", "main"]);
    let prompt = "Create a file named greeting.txt whose only line is a short friendly greeting of your choice. Commit it with git (git add greeting.txt && git commit -m greeting). Do not touch any other file. Then report.";
    s.hub.send(Command::FanOut { slug: "smoke".into(), title: "Greeting".into(), prompt: prompt.into(), count: 2, repo: None, entry: None });
    s.wait("the group", 30, |s| s.store.fanouts("smoke").first().is_some_and(|g| g.members.len() == 2))?;
    let g = s.store.fanouts("smoke")[0].clone();
    if g.base_oid != pinned {
        return Err(format!("the group pinned {} but main is at {pinned}", g.base_oid));
    }
    let (a, b) = (g.members[0].clone(), g.members[1].clone());
    s.wait("both attempts", 300, |s| s.settled(&a) && s.settled(&b))?;
    let mut lines = Vec::new();
    for tid in [&a, &b] {
        let t = s.thread(tid).ok_or("no thread")?;
        let first = git(Path::new(&t.cwd), &["rev-list", "--max-parents=0", "--reverse", "HEAD"]);
        let forked = git(Path::new(&t.cwd), &["merge-base", "HEAD", &pinned]);
        if t.base_oid.as_deref() != Some(pinned.as_str()) || forked != pinned || first.is_empty() {
            return Err(format!("{tid} did not fork from the pinned commit (base {:?}, merge-base {forked})", t.base_oid));
        }
        lines.push(format!("{tid} {:?} +{} commit(s)", t.state, t.git.ahead));
    }
    // The compare data, as the hub computes it.
    s.events.clear();
    s.hub.send(Command::LoadCompare { slug: "smoke".into(), group: g.id.clone() });
    s.wait("the compare data", 30, |s| s.events.iter().any(|e| matches!(e, UiEvent::Compare { .. })))?;
    let cands = s.events.iter().rev().find_map(|e| if let UiEvent::Compare { candidates, .. } = e { Some(candidates.clone()) } else { None }).unwrap_or_default();
    if cands.len() != 2 {
        return Err(format!("expected 2 candidates, got {}", cands.len()));
    }
    let listed: Vec<String> = cands.iter().map(|c| format!("{}: +{} -{} {:?} {} {}", c.tid, c.additions, c.deletions, c.files, loom_core::fanout::elapsed_words(c.elapsed_secs), loom_core::fanout::cost_words(c.cost_usd))).collect();
    let Some(winner) = cands.iter().find(|c| c.pick_block.is_none() && !c.dirty && c.files.iter().any(|f| f == "greeting.txt")).map(|c| c.tid.clone()) else {
        return Err(format!("BLOCKED neither attempt committed greeting.txt cleanly, so there is nothing to pick: {}", listed.join("; ")));
    };
    let loser = if winner == a { b.clone() } else { a.clone() };
    let loser_files: Vec<String> = cands.iter().find(|c| c.tid == loser).map(|c| c.files.clone()).unwrap_or_default();
    s.hub.send(Command::PickWinner { slug: "smoke".into(), group: g.id.clone(), tid: winner.clone() });
    s.wait("the pick", 60, |s| s.store.fanouts("smoke")[0].status == "picked" && s.thread(&loser).is_some_and(|t| t.archived))?;
    if !s.repo.join("greeting.txt").exists() {
        return Err("the winner's greeting.txt is not on main after the merge".into());
    }
    let lt = s.thread(&loser).ok_or("no loser")?;
    let branch = lt.branch.clone().unwrap_or_default();
    if Path::new(&lt.cwd).exists() || git(&s.repo, &["branch", "--list", &branch]).is_empty() {
        return Err(format!("the loser was not archived as promised: worktree exists {}, branch kept {}", Path::new(&lt.cwd).exists(), !git(&s.repo, &["branch", "--list", &branch]).is_empty()));
    }
    s.hub.send(Command::ReopenThread { slug: "smoke".into(), tid: loser.clone() });
    s.wait("the reopen", 30, |s| s.thread(&loser).is_some_and(|t| !t.archived))?;
    let back: Vec<String> = loser_files.iter().filter(|f| Path::new(&lt.cwd).join(f).exists()).cloned().collect();
    if back.len() != loser_files.len() {
        return Err(format!("the reopened attempt is missing files: had {loser_files:?}, has {back:?}"));
    }
    Ok(format!("2 attempts from {}: {}; compared [{}]; picked {winner}, merged into main; {loser} archived (worktree removed, branch {branch} kept) and reopened with its files {loser_files:?}", &pinned[..7], lines.join(", "), listed.join("; ")))
}

/// Q3: a real CLI session made in the scratch repository (outside Loom, told a code word) is
/// imported and continued from Loom. Proves true resume: the CLI's own record for that id grows
/// with Loom's message, no other session file appears, and the answer has the code word.
fn import_check(s: &mut S, provider: &str) -> Check {
    use loom_engine::sessions::{self, StoreKind};
    let probe = if provider == "pi" { loom_engine::pi::Pi::resolve().probe() } else { loom_engine::claude::Claude::resolve().probe() };
    let Some(bin) = probe.path.clone() else { return Err(format!("BLOCKED {provider} is not installed")) };
    if !probe.usable() {
        return Err(format!("BLOCKED {provider} is not ready: {}", probe.problems.join("; ")));
    }
    let kind = if provider == "pi" { StoreKind::Pi } else { StoreKind::Claude };
    let root = sessions::default_root(kind).ok_or("BLOCKED no HOME, so the CLI's session store cannot be found")?;
    let store = sessions::SessionStore { kind, root, resumes: true };
    let repo = std::fs::canonicalize(&s.repo).map_err(|e| e.to_string())?;
    // 1. The session, made by the CLI itself in the scratch repository (the cheapest call that
    //    still keeps a session: no tools, haiku, low effort, the budget cap).
    let word = format!("MAGNOLIA-{}", loom_core::now() % 100_000);
    let prompt_file = repo.parent().unwrap_or(&repo).join(format!("{provider}-prompt.txt"));
    std::fs::write(&prompt_file, format!("Do not use any tools. The code word for this session is {word}. Remember it. Reply with just the word NOTED.")).map_err(|e| e.to_string())?;
    let mut cmd = std::process::Command::new(&bin);
    cmd.current_dir(&repo).stdin(std::fs::File::open(&prompt_file).map_err(|e| e.to_string())?).env_remove("LOOM_HOME");
    if provider == "pi" {
        cmd.args(["--mode", "json", "--model", "anthropic/claude-haiku-5-5", "--thinking", "low", "--no-tools", "--no-approve"]);
    } else {
        let id = uuid::Uuid::new_v4().to_string();
        cmd.args(["-p", "--session-id", &id, "--model", "haiku", "--effort", "low", "--tools", "", "--output-format", "json", "--max-budget-usd", "0.25", "--setting-sources", "", "--strict-mcp-config", "--disable-slash-commands"]);
    }
    // The prompt goes in on stdin (`output_locked` would close it).
    cmd.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let out = loom_engine::proc::spawn_locked(&mut cmd).and_then(|c| c.wait_with_output()).map_err(|e| format!("{provider} did not run: {e}"))?;
    if !out.status.success() {
        return Err(format!("creating the {provider} session failed: {}", clip(&String::from_utf8_lossy(&out.stderr), 200)));
    }
    let made = store.list(std::slice::from_ref(&repo)).into_iter().find(|x| x.first_prompt.contains(&word)).ok_or_else(|| format!("the new {provider} session is not in its store for {}", repo.display()))?;
    let folder = made.file.parent().map(Path::to_path_buf).unwrap_or_default();
    let files = |d: &Path| -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        v.sort();
        v
    };
    let lines = |f: &Path| std::fs::read_to_string(f).map(|t| t.lines().count()).unwrap_or(0);
    let (files_before, lines_before) = (files(&folder), lines(&made.file));
    let cost_before = store.read(&made.file).ok().and_then(|r| r.cost_total);
    // 2. Import it into Loom from the list.
    let before = s.events.len();
    s.hub.send(Command::ListImports { slug: "smoke".into() });
    s.wait("the import list", 60, |s| s.events.iter().skip(before).any(|e| matches!(e, UiEvent::Imports { loading: false, .. })))?;
    let rows = s.events.iter().skip(before).rev().find_map(|e| if let UiEvent::Imports { rows, loading: false, .. } = e { Some(rows.clone()) } else { None }).unwrap_or_default();
    let row = rows.iter().find(|r| r.session_id == made.id).ok_or_else(|| format!("the session {} is not in Loom's import list ({} rows)", made.id, rows.len()))?;
    if !row.resumable {
        return Err(format!("the {provider} session was listed as {}", row.kind));
    }
    s.hub.send(Command::ImportSession { slug: "smoke".into(), provider: provider.into(), session_id: made.id.clone(), file: made.file.clone() });
    let id = made.id.clone();
    s.wait("the imported thread", 30, move |s| s.threads().iter().any(|t| t.imported.as_ref().is_some_and(|i| i.session_id == id)))?;
    let t = s.threads().into_iter().find(|t| t.imported.as_ref().is_some_and(|i| i.session_id == made.id)).ok_or("no imported thread")?;
    if t.native_session_id != made.id || !t.started {
        return Err(format!("the thread is not bound to the session: native id {}, started {}", t.native_session_id, t.started));
    }
    if lines(&made.file) != lines_before {
        return Err("importing changed the record before anything was sent".into());
    }
    // 3. A turn from Loom.
    let ask = "Do not use any tools. What is this session's code word? Reply with just the code word.";
    s.hub.send(Command::SendThread { slug: "smoke".into(), tid: t.id.clone(), text: ask.into() });
    let tid = t.id.clone();
    s.wait(&format!("the resumed {provider} turn"), 240, move |s| s.thread(&tid).is_some_and(|x| x.turns >= 1 && x.state != ThreadState::Working))?;
    let after = s.thread(&t.id).ok_or("no thread")?;
    let said: String = s.store.transcript("smoke", &t.id).iter().filter(|i| (i.kind == "assistant" || i.kind == "report") && i.ts >= t.created).filter(|i| i.n > t.imported.as_ref().map(|x| x.items).unwrap_or(0) + 1).map(|i| i.text.clone()).collect::<Vec<_>>().join(" ");
    if !said.to_uppercase().contains(&word) {
        return Err(format!("the resumed session did not know {word}: it said {:?} (state {:?}, {})", clip(&said, 200), after.state, after.reason));
    }
    let record = std::fs::read_to_string(&made.file).unwrap_or_default();
    let grew = lines(&made.file);
    if grew <= lines_before || !record.contains("What is this session's code word?") {
        return Err(format!("the CLI's record for {} did not grow with Loom's message ({lines_before} lines before, {grew} after)", made.id));
    }
    let files_after = files(&folder);
    if files_after != files_before {
        return Err(format!("the store folder changed: before {files_before:?}, after {files_after:?}"));
    }
    let rows: Vec<UsageRow> = s.store.usage("smoke").into_iter().filter(|r| r.thread.as_deref() == Some(t.id.as_str())).collect();
    let first = rows.first().and_then(|r| r.cost_usd);
    let fmt = |c: Option<f64>| c.map(|c| format!("${c:.4}")).unwrap_or_else(|| "not reported".into());
    Ok(format!(
        "a real {provider} session {} told {word} in {} was imported as {} (native id = the session's); a Loom turn resumed it and answered {:?}; the record grew {lines_before} -> {grew} lines with Loom's message; no other file in its store folder ({} file(s)); the record held {} before, the first usage row after the import is {} (state {:?})",
        made.id, repo.display(), t.id, clip(&said.replace('\n', " "), 60), files_after.len(), fmt(cost_before), fmt(first), after.state
    ))
}

fn r20(s: &mut S) -> Check {
    import_check(s, "claude")
}

fn r21(s: &mut S) -> Check {
    import_check(s, "pi")
}

pub fn run(args: &mut Args) -> anyhow::Result<i32> {
    let base = PathBuf::from(std::env::var("LOOM_BUILD_ROOT").unwrap_or_else(|_| "/Volumes/Mini-External/Development/Builds/loom".into())).join("scratch/smoke-real");
    let home = args.opt("--home")?.map(PathBuf::from);
    let repo = args.opt("--repo")?.map(PathBuf::from);
    let rest = std::mem::replace(args, Args::new(Vec::new())).positionals()?;
    let id = rest.first().cloned().unwrap_or_default();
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
        "r12" => r12(&mut s),
        "r13" => r13(&mut s),
        "r14" => r14(&mut s),
        "r15" => r15(&mut s),
        "r16" => r16(&mut s),
        "r17" => r17(&mut s),
        "r18" => r18(&mut s),
        "r19" => r19(&mut s),
        "r20" => r20(&mut s),
        "r21" => r21(&mut s),
        _ => anyhow::bail!("unknown check `{id}` (r2 r3 r4 r5 r6 r7 r8a r8b r9 r10 r11 r12 r13 r14 r15 r16 r17 r18 r19 r20 r21)"),
    };
    s.hub.shutdown();
    match result {
        Ok(detail) => {
            println!("PASS {detail}");
            Ok(0)
        }
        Err(e) if e.starts_with("BLOCKED") => {
            println!("{e}");
            Ok(0)
        }
        Err(e) => {
            println!("FAIL {e}");
            Ok(1)
        }
    }
}
