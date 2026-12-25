//! Loom Dev › Rebuild & Relaunch: bring this checkout to the newer of its local branch and the
//! remote one ([`loom_core::devsync`]), build and stage the new `Loom Dev.app` in one step while
//! Loom Dev keeps running, then quit and let a detached `scripts/dev.sh --relaunch=<pid>` open it
//! again. One toast shows the elapsed time, and the error excerpt when the build fails.
//!
//! Only a Loom Dev bundle offers it: [`DevInfo::detect`] reads the running bundle's Info.plist
//! and needs both the dev bundle id ([`DEV_BUNDLE_ID`]) and the checkout `scripts/dev.sh` stamped
//! into it (`LOOM_DEV_REPO`). `scripts/bundle.sh` writes neither, so the installed Loom, tests and
//! headless scenes have `UiState::dev == None` and draw nothing of this.

use crate::state::{Confirm, UiState};
use crate::theme;
use loom_core::devsync::{self, Synced};
use loom_core::model::ThreadState;
use rune::{El, MenuItem, Shortcut, Tx};
use rune_kit::Kit;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

/// `scripts/dev.sh`'s bundle id. The installed Loom's is `dev.loom.app`, a prefix of this one, so
/// it is compared whole.
pub const DEV_BUNDLE_ID: &str = "dev.loom.app.dev";
/// The Info.plist keys `scripts/dev.sh` writes (top level, not in `LSEnvironment`, so they never
/// reach the agents Loom Dev starts).
pub const REPO_KEY: &str = "LOOM_DEV_REPO";
pub const TARGET_KEY: &str = "LOOM_DEV_TARGET";
pub const PATH_KEY: &str = "LOOM_DEV_PATH";
/// The menu item's title, id and shortcut.
pub const MENU_TITLE: &str = "Rebuild & Relaunch";
pub const MENU_ID: &str = "dev-rebuild";
pub const SHORTCUT: &str = "cmd+shift+r";
/// How many output lines a step keeps, and how many the error excerpt shows.
const KEEP_LINES: usize = 600;
const EXCERPT_LINES: usize = 40;
/// How long the toast stays: while a step runs (renewed each second), and for the last word.
const RUNNING_SECS: f64 = 5.0;
const LAST_SECS: f64 = 30.0;

/// What the running Loom Dev bundle says about the checkout it was built from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevInfo {
    pub repo: PathBuf,
    /// `CARGO_TARGET_DIR` at bundle time, passed back as `LOOM_TARGET_DIR` so the rebuild writes
    /// the same `Loom Dev.app`.
    pub target: Option<PathBuf>,
    /// `PATH` at bundle time: an app opened by Finder or `open` has no cargo on its PATH.
    pub path: Option<String>,
}

impl DevInfo {
    /// The running bundle's dev info, once per process. `None` outside a Loom Dev bundle.
    pub fn detect() -> Option<DevInfo> {
        static INFO: std::sync::OnceLock<Option<DevInfo>> = std::sync::OnceLock::new();
        INFO.get_or_init(|| {
            let exe = std::env::current_exe().ok()?;
            // <App>.app/Contents/MacOS/<exe> → <App>.app/Contents/Info.plist
            let plist = exe.parent()?.parent()?.join("Info.plist");
            let info = DevInfo::from_plist(&std::fs::read_to_string(plist).ok()?)?;
            info.repo.join("scripts/dev.sh").is_file().then_some(info)
        })
        .clone()
    }

    /// Parse an Info.plist as `scripts/dev.sh` writes it. `None` unless the bundle id is exactly
    /// [`DEV_BUNDLE_ID`] and `LOOM_DEV_REPO` names an absolute path.
    pub fn from_plist(xml: &str) -> Option<DevInfo> {
        if plist_string(xml, "CFBundleIdentifier")?.trim() != DEV_BUNDLE_ID {
            return None;
        }
        let repo = PathBuf::from(plist_string(xml, REPO_KEY)?.trim());
        if !repo.is_absolute() {
            return None;
        }
        let nonempty = |k: &str| plist_string(xml, k).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
        Some(DevInfo { repo, target: nonempty(TARGET_KEY).map(PathBuf::from), path: nonempty(PATH_KEY) })
    }

    /// `scripts/dev.sh <args>` in the checkout, with a clean build environment.
    fn dev_sh(&self, args: &[&str]) -> Command {
        let mut c = Command::new("/bin/bash");
        c.arg(self.repo.join("scripts/dev.sh")).args(args).current_dir(&self.repo).stdin(Stdio::null());
        // Never inherit another checkout's build folders (env.sh recomputes them).
        for k in ["CARGO_TARGET_DIR", "LOOM_BUILD_ROOT", "LOOM_TARGET_DIR"] {
            c.env_remove(k);
        }
        if let Some(t) = &self.target {
            c.env("LOOM_TARGET_DIR", t);
        }
        if let Some(p) = &self.path {
            c.env("PATH", p);
        }
        c.env("CARGO_TERM_COLOR", "never");
        c
    }
}

/// The `<string>` right after `<key>name</key>`, unescaped.
fn plist_string(xml: &str, name: &str) -> Option<String> {
    let at = xml.find(&format!("<key>{name}</key>"))? + name.len() + 11;
    let rest = xml[at..].trim_start();
    let body = rest.strip_prefix("<string>")?;
    let end = body.find("</string>")?;
    Some(body[..end].replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&"))
}

/// Which step of the flow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Fetch and maybe fast-forward the checkout. If the remote could not be reached or
    /// fast-forwarded (`Synced::is_blocked`), the flow pauses with [`Confirm::DevSyncBlocked`]
    /// instead of silently building a stale local checkout.
    Sync,
    /// `scripts/dev.sh --stage`: build, then stage `Loom Dev.app`.
    Build,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    /// A step runs in the background.
    Running(Step),
    /// Sync could not fast-forward; waiting for the user to cancel or build local anyway.
    SyncBlocked,
    /// Built and staged, waiting for the user to accept relaunching over busy threads.
    Ready,
    /// The relauncher is started and Loom Dev is quitting.
    Relaunching,
}

/// One background step's output and outcome, shared with its thread.
#[derive(Default)]
struct Job {
    lines: Vec<String>,
    /// `Some(success)` once the process exited.
    done: Option<bool>,
    /// What [`Step::Sync`] did.
    synced: Option<Synced>,
}

pub struct Dev {
    pub info: DevInfo,
    pub phase: Phase,
    /// When the running step started (UI clock), for the elapsed time.
    pub started: f64,
    /// The user accepted relaunching although threads were mid-turn.
    pub approved: bool,
    /// What this run's sync did, said in the toast from the build on.
    pub synced: Option<Synced>,
    /// The toast this run shows. It is `None` until the run says its first word.
    toast: Option<u64>,
    job: Arc<Mutex<Job>>,
    /// The pid the relauncher waits for (this process; a test may set another).
    pub pid: u32,
}

impl Dev {
    pub fn new(info: DevInfo) -> Dev {
        Dev { info, phase: Phase::Idle, started: 0.0, approved: false, synced: None, toast: None, job: Arc::default(), pid: std::process::id() }
    }
    pub fn running(&self) -> bool {
        matches!(self.phase, Phase::Running(_) | Phase::Relaunching)
    }
}

/// How many worker threads, in every project, are mid-turn (or merging) right now.
pub fn busy_threads(s: &UiState) -> usize {
    s.views.values().flat_map(|v| v.threads.iter()).filter(|t| matches!(t.state, ThreadState::Working | ThreadState::Landing)).count()
}

/// The menu item and the toolbar button: start the flow, asking first when threads are mid-turn.
pub fn request(s: &mut UiState, _tx: &mut Tx) {
    let Some(dev) = s.dev.as_ref() else { return };
    if dev.running() {
        return;
    }
    let busy = busy_threads(s);
    if busy > 0 {
        s.confirm = Some(Confirm::DevRelaunch { busy });
        return;
    }
    start(s, false);
}

/// Build (from the start), with `approved` saying the user already accepted stopping busy threads.
pub fn start(s: &mut UiState, approved: bool) {
    let clock = s.clock;
    let waker = s.waker.clone();
    let Some(dev) = s.dev.as_mut() else { return };
    dev.approved = approved;
    dev.started = clock;
    dev.synced = None;
    dev.toast = None;
    spawn_step(dev, Step::Sync, waker);
    say(s, false);
}

/// A dev-rebuild dialog (`DevRelaunch` or `DevSyncBlocked`) was accepted.
pub fn accept(s: &mut UiState, tx: &mut Tx) {
    s.confirm = None;
    let clock = s.clock;
    let waker = s.waker.clone();
    match s.dev.as_ref().map(|d| d.phase) {
        Some(Phase::Ready) => {
            if let Some(d) = s.dev.as_mut() {
                d.approved = true;
            }
            relaunch(s, tx);
        }
        Some(Phase::SyncBlocked) => {
            if let Some(d) = s.dev.as_mut() {
                d.started = clock;
                d.toast = None;
                spawn_step(d, Step::Build, waker);
            }
            say(s, false);
        }
        Some(Phase::Idle) => start(s, true),
        _ => {}
    }
}

/// A dev-rebuild dialog was dismissed: a staged build stays staged for next time.
pub fn cancel(s: &mut UiState) {
    s.confirm = None;
    if let Some(d) = s.dev.as_mut().filter(|d| matches!(d.phase, Phase::Ready | Phase::SyncBlocked)) {
        d.phase = Phase::Idle;
    }
}

fn spawn_step(dev: &mut Dev, step: Step, waker: Arc<Mutex<Option<rune::Waker>>>) {
    let job: Arc<Mutex<Job>> = Arc::default();
    dev.job = job.clone();
    dev.phase = Phase::Running(step);
    let mut cmd = dev.info.dev_sh(&["--stage"]);
    let repo = dev.info.repo.clone();
    let path = dev.info.path.clone();
    if std::thread::Builder::new()
        .name(format!("loom-dev-{step:?}").to_lowercase())
        .spawn(move || {
            let ok = match step {
                Step::Sync => {
                    let synced = devsync::sync_with_path(&repo, path.as_deref(), devsync::FETCH_TIMEOUT, |l| push_line(&job, l));
                    job.lock().unwrap_or_else(|e| e.into_inner()).synced = Some(synced);
                    true
                }
                Step::Build => run_capturing(&mut cmd, &job),
            };
            job.lock().unwrap_or_else(|e| e.into_inner()).done = Some(ok);
            let w = waker.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(w) = w {
                w();
            }
        })
        .is_err()
    {
        dev.phase = Phase::Idle;
    }
}

/// Run `cmd` with stdout and stderr merged into `job.lines`. True when it exits 0.
fn run_capturing(cmd: &mut Command, job: &Arc<Mutex<Job>>) -> bool {
    use std::io::{BufRead, BufReader};
    let push = |line: String| push_line(job, line);
    let mut child = match cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
        Ok(c) => c,
        Err(e) => {
            push(format!("could not run scripts/dev.sh: {e}"));
            return false;
        }
    };
    let err = child.stderr.take().map(|e| {
        let job = job.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(e).lines().map_while(Result::ok) {
                push_line(&job, line);
            }
        })
    });
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            push(line);
        }
    }
    if let Some(t) = err {
        let _ = t.join();
    }
    child.wait().is_ok_and(|s| s.success())
}

fn push_line(job: &Mutex<Job>, line: String) {
    let mut j = job.lock().unwrap_or_else(|e| e.into_inner());
    j.lines.push(line);
    let over = j.lines.len().saturating_sub(KEEP_LINES);
    j.lines.drain(..over);
}

/// The part of a failed step's output worth reading: from cargo's first `error` line on, or the
/// tail when there is none.
pub fn excerpt(lines: &[String]) -> String {
    let first = lines.iter().position(|l| l.starts_with("error"));
    let picked: Vec<&str> = match first {
        Some(i) => lines[i..].iter().take(EXCERPT_LINES).map(String::as_str).collect(),
        None => lines[lines.len().saturating_sub(EXCERPT_LINES)..].iter().map(String::as_str).collect(),
    };
    let text = picked.join("\n").trim_end().to_owned();
    if text.is_empty() { "scripts/dev.sh exited with an error and printed nothing.".to_owned() } else { text }
}

/// First `--> file:line[:col]` location from cargo output, if present.
pub fn error_location(lines: &[String]) -> Option<String> {
    lines.iter().find_map(|l| l.trim().strip_prefix("--> ").map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()))
}

/// Show a "Build failed" toast with middle-truncated `file:line` and a "Copy error" recovery button.
pub fn build_failed_toast(s: &mut UiState, lines: &[String]) {
    let (full, loc) = (excerpt(lines), error_location(lines));
    let headline = lines.iter().find(|l| l.starts_with("error")).map(|l| l.trim().to_owned()).unwrap_or_else(|| full.lines().next().unwrap_or("Build failed").to_owned());
    let (title, due) = (format!("Build failed\n{headline}"), s.clock + LAST_SECS);
    if let Some(t) = s.dev.as_ref().and_then(|d| d.toast).and_then(|id| s.toasts.iter_mut().find(|t| t.id == id)) {
        (t.text, t.due, t.error_loc, t.copy_error) = (title, due, loc, Some(full));
    } else {
        s.toast_copy_error(title, loc, full, LAST_SECS);
        let seq = s.toast_seq;
        if let Some(dev) = s.dev.as_mut() { dev.toast = Some(seq); }
    }
}

/// `bridge::poll`: move to the next step when one ends. True when something visible changed.
pub fn tick(s: &mut UiState, clock: f64, before: f64, tx: &mut Tx) -> bool {
    let busy = busy_threads(s);
    let waker = s.waker.clone();
    let Some(dev) = s.dev.as_mut() else { return false };
    let Phase::Running(step) = dev.phase else { return false };
    // The elapsed time ticks once a second.
    tx.wake_at(clock.floor() + 1.0);
    let done = dev.job.lock().unwrap_or_else(|e| e.into_inner()).done;
    match done {
        None => {
            let second = clock.floor() != before.floor();
            if second {
                say(s, false);
            }
            second
        }
        Some(false) => {
            let lines = dev.job.lock().unwrap_or_else(|e| e.into_inner()).lines.clone();
            dev.phase = Phase::Idle;
            build_failed_toast(s, &lines);
            true
        }
        Some(true) if step == Step::Sync => {
            let synced = dev.job.lock().unwrap_or_else(|e| e.into_inner()).synced.take();
            let blocked = synced.as_ref().is_some_and(Synced::is_blocked);
            dev.synced = synced;
            if blocked {
                dev.phase = Phase::SyncBlocked;
                dismiss_toast(s);
                s.confirm = Some(Confirm::DevSyncBlocked);
            } else {
                spawn_step(dev, Step::Build, waker);
                say(s, false);
            }
            true
        }
        Some(true) => {
            if busy > 0 && !dev.approved {
                dev.phase = Phase::Ready;
                s.confirm = Some(Confirm::DevRelaunch { busy });
                say_text(s, "Loom Dev is built. It waits for your answer.".to_owned(), RUNNING_SECS, true);
            } else {
                relaunch(s, tx);
            }
            true
        }
    }
}

/// What the toast says: the step with its elapsed time (or the relaunch), and what the sync did.
fn progress(dev: &Dev, clock: f64) -> String {
    let elapsed = (clock - dev.started).max(0.0) as u64;
    let step = match dev.phase {
        Phase::Running(Step::Sync) => format!("Checking for newer commits… {elapsed}s"),
        Phase::Running(Step::Build) => format!("Building Loom Dev… {elapsed}s"),
        Phase::Idle | Phase::SyncBlocked | Phase::Ready | Phase::Relaunching => "Relaunching Loom Dev…".to_owned(),
    };
    match &dev.synced {
        Some(synced) => format!("{step} · {}", synced.summary()),
        None => step,
    }
}

/// The running step's toast, with its elapsed time.
fn say(s: &mut UiState, last: bool) {
    let Some(dev) = s.dev.as_ref() else { return };
    let text = progress(dev, s.clock);
    say_text(s, text, RUNNING_SECS, last);
}

/// Put `text` in this run's one toast and keep it `secs` more. A toast the user closed stays
/// closed while a step runs; the last word of a run (`last`) always shows.
fn say_text(s: &mut UiState, text: String, secs: f64, last: bool) {
    let Some(id) = s.dev.as_ref().map(|d| d.toast) else { return };
    let due = s.clock + secs;
    if let Some(t) = id.and_then(|id| s.toasts.iter_mut().find(|t| t.id == id)) {
        t.text = text;
        t.due = due;
    } else if id.is_none() || last {
        s.toast(text);
        let seq = s.toast_seq;
        if let Some(t) = s.toasts.last_mut() {
            t.due = due;
        }
        if let Some(dev) = s.dev.as_mut() {
            dev.toast = Some(seq);
        }
    }
}

/// Remove this run's progress toast when pausing on a dialog.
fn dismiss_toast(s: &mut UiState) {
    if let Some(id) = s.dev.as_mut().and_then(|d| d.toast.take()) {
        s.toasts.retain(|t| t.id != id);
    }
}

/// Start the detached relauncher, then quit (on_quit stops the hub and frees `hub.lock`).
fn relaunch(s: &mut UiState, tx: &mut Tx) {
    let Some(dev) = s.dev.as_mut() else { return };
    let arg = format!("--relaunch={}", dev.pid);
    let mut cmd = dev.info.dev_sh(&[&arg]);
    let log = std::env::temp_dir().join("loom-dev-relaunch.log");
    let out = std::fs::File::create(&log).ok();
    cmd.stdout(out.as_ref().and_then(|f| f.try_clone().ok()).map_or(Stdio::null(), Stdio::from));
    cmd.stderr(out.map_or(Stdio::null(), Stdio::from));
    {
        use std::os::unix::process::CommandExt;
        // Its own process group: the hub's shutdown and this app's exit never take it along.
        cmd.process_group(0);
    }
    match cmd.spawn() {
        Ok(_) => {
            dev.phase = Phase::Relaunching;
            say(s, true);
            tx.quit();
        }
        Err(e) => {
            dev.phase = Phase::Idle;
            say_text(s, format!("Could not start the relauncher\n{e}"), LAST_SECS, true);
        }
    }
}

/// The `Loom Dev` menu's item. Empty for anything but a Loom Dev bundle.
pub fn menu_items(info: Option<&DevInfo>) -> Vec<MenuItem<UiState>> {
    let Some(_) = info else { return Vec::new() };
    let mut item = MenuItem::new(MENU_TITLE, request).id(MENU_ID);
    if let Ok(sc) = SHORTCUT.parse::<Shortcut>() {
        // keys_first: `on_key` takes the chord, so the menu and the key do the same one thing.
        item = item.key_equivalent(sc).keys_first();
    }
    vec![item]
}

/// The quiet toolbar button (dev bundles only).
pub fn toolbar_button(s: &UiState, k: &Kit) -> Option<El> {
    let dev = s.dev.as_ref()?;
    let label = if dev.running() { "Rebuilding Loom Dev…" } else { "Rebuild & Relaunch Loom Dev (⇧⌘R)" };
    Some(theme::icon_button(k, &theme::REBUILD, label).on_press(request).build().key("dev-rebuild"))
}

/// The text of the sync-blocked dialog: why `git pull` could not fast-forward, so the user can
/// either cancel and fix the checkout or explicitly build local as-is.
pub fn sync_blocked_copy(synced: &Synced) -> (String, String) {
    let n = |k: usize| loom_core::words::plural(k, "commit");
    match synced {
        Synced::Dirty { branch, upstream, behind, changes, files } => (
            format!("Could not pull {upstream}"),
            format!(
                "{branch} has {}, so Loom Dev could not fast-forward to {upstream} ({} ahead). Commit or discard your changes to pull, or build your local checkout as it is.",
                Synced::dirty_files_note(*changes, files),
                n(*behind)
            ),
        ),
        Synced::Diverged { branch, upstream, ahead, behind } => (
            format!("Could not pull {upstream}"),
            format!(
                "{branch} has diverged from {upstream} ({ahead} local, {behind} remote), so Loom Dev could not fast-forward. Reconcile the branch to pull, or build your local checkout as it is."
            ),
        ),
        Synced::Refused { branch, upstream, behind, reason } => (
            format!("Could not pull {upstream}"),
            format!(
                "git refused to fast-forward {branch} to {upstream} ({} ahead): {reason}. Resolve it to pull, or build your local checkout as it is.",
                n(*behind)
            ),
        ),
        Synced::Offline { branch, remote, reason } => (
            format!("Could not reach {remote}"),
            format!(
                "Could not fetch {branch} from {remote} ({reason}). Check your connection to pull, or build your local checkout as it is."
            ),
        ),
        other @ (Synced::Pulled { .. } | Synced::UpToDate { .. } | Synced::LocalAhead { .. } | Synced::Skipped { .. }) => {
            ("Could not pull latest commits".to_owned(), other.summary())
        }
    }
}

/// The text of the busy-threads dialog.
pub fn confirm_copy(busy: usize, ready: bool) -> (String, String, &'static str) {
    let n = loom_core::words::plural(busy, "thread");
    let title = if ready { "Relaunch Loom Dev now?" } else { "Rebuild and relaunch Loom Dev?" };
    let body = format!("{n} {} mid-turn. Relaunching quits Loom Dev, which stops {}.", if busy == 1 { "is" } else { "are" }, if busy == 1 { "it" } else { "them" });
    (title.to_owned(), body, if ready { "Relaunch now" } else { "Rebuild & Relaunch" })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plist(id: &str, repo: Option<&str>) -> String {
        let repo = repo.map(|r| format!("<key>LOOM_DEV_REPO</key><string>{r}</string>\n  <key>LOOM_DEV_PATH</key><string>/opt/bin:/usr/bin</string>")).unwrap_or_default();
        format!("<plist><dict>\n  <key>CFBundleIdentifier</key><string>{id}</string>\n  <key>LSEnvironment</key>\n  <dict><key>LOOM_TITLE</key><string>Loom Dev</string></dict>\n  {repo}\n</dict></plist>")
    }

    #[test]
    fn only_a_dev_bundle_with_a_checkout_offers_rebuild() {
        // The installed Loom: its id is a prefix of the dev id, and it records no checkout.
        assert_eq!(DevInfo::from_plist(&plist("dev.loom.app", None)), None);
        assert_eq!(DevInfo::from_plist(&plist("dev.loom.app", Some("/src/loom"))), None, "a prod id never qualifies, even with a repo key");
        assert_eq!(DevInfo::from_plist(&plist("dev.loom.app.dev", None)), None, "an older dev bundle without the key");
        assert_eq!(DevInfo::from_plist(&plist("dev.loom.app.dev", Some("relative/loom"))), None);
        let info = DevInfo::from_plist(&plist("dev.loom.app.dev", Some("/Users/me/Dev &amp; Co/loom"))).expect("a dev bundle");
        assert_eq!(info.repo, PathBuf::from("/Users/me/Dev & Co/loom"));
        assert_eq!(info.path.as_deref(), Some("/opt/bin:/usr/bin"));
        assert_eq!(info.target, None);
        assert!(menu_items(None).is_empty());
        assert_eq!(menu_items(Some(&info)).len(), 1);
        // A test binary is not in a bundle.
        assert_eq!(DevInfo::detect(), None);
    }

    #[test]
    fn the_excerpt_starts_at_the_first_error() {
        let lines: Vec<String> = ["   Compiling loom-app v0.1.0", "error[E0425]: cannot find value `x` in this scope", " --> crates/loom-app/src/lib.rs:3:5", "error: could not compile `loom-app`"].iter().map(|s| s.to_string()).collect();
        let e = excerpt(&lines);
        assert!(e.starts_with("error[E0425]"), "{e}");
        assert!(e.contains("lib.rs:3:5") && !e.contains("Compiling"));
        assert_eq!(excerpt(&["dev.sh: no debug binaries".into()]), "dev.sh: no debug binaries");
        assert!(excerpt(&[]).contains("printed nothing"));
    }

    #[test]
    fn the_busy_dialog_counts_threads() {
        let (_, body, _) = confirm_copy(1, false);
        assert_eq!(body, "1 thread is mid-turn. Relaunching quits Loom Dev, which stops it.");
        let (title, body, accept) = confirm_copy(3, true);
        assert_eq!((title.as_str(), accept), ("Relaunch Loom Dev now?", "Relaunch now"));
        assert!(body.starts_with("3 threads are"));
    }

    #[test]
    fn sync_blocked_copy_names_the_blocker() {
        let (title, body) = sync_blocked_copy(&Synced::Dirty {
            branch: "main".into(),
            upstream: "origin/main".into(),
            behind: 2,
            changes: 1,
            files: vec![".env.local".into()],
        });
        assert_eq!(title, "Could not pull origin/main");
        assert!(body.contains(".env.local") && body.contains("2 commits ahead"), "{body}");

        let (title, body) = sync_blocked_copy(&Synced::Diverged {
            branch: "main".into(),
            upstream: "origin/main".into(),
            ahead: 1,
            behind: 3,
        });
        assert_eq!(title, "Could not pull origin/main");
        assert!(body.contains("1 local, 3 remote"), "{body}");
    }
}
