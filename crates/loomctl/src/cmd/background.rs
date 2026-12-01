//! `loomctl background on|off|status|tick`: schedules while Loom is closed.
//!
//! `on` / `off` install or remove the launchd agent (the Scheduled tab's switch does the same).
//! `tick` is what the agent runs every minute: it exits at once unless a schedule is due and no
//! other hub owns the home; otherwise it runs a windowless hub until the work goes quiet.

use crate::args::Args;
use loom_core::background::{self, Due, HubLock};
use loom_core::hub::{self, Command, HubOptions, UiEvent};
use loom_core::model::NotifyMode;
use loom_core::store::Store;
use std::path::Path;
use std::time::{Duration, Instant};

pub fn run(args: &mut Args) -> anyhow::Result<i32> {
    let store = match args.opt("--home")? {
        Some(h) => Store::new(h),
        None => Store::open_default(),
    };
    let max_minutes: u64 = args.parsed("--max-minutes")?.unwrap_or(45);
    let grace_secs: u64 = args.parsed("--handoff-grace")?.unwrap_or(120);
    let pos = std::mem::replace(args, Args::new(Vec::new())).positionals()?;
    match pos.first().map(String::as_str) {
        Some("on") => {
            println!("{}", background::set_enabled(&store, true, None)?);
            Ok(0)
        }
        Some("off") => {
            println!("{}", background::set_enabled(&store, false, None)?);
            Ok(0)
        }
        Some("status") => status(&store),
        Some("tick") => tick(&store, Duration::from_secs(max_minutes * 60), Duration::from_secs(grace_secs)),
        _ => anyhow::bail!("usage: loomctl background on|off|status|tick [--home dir] [--max-minutes n] [--handoff-grace secs]"),
    }
}

fn status(store: &Store) -> anyhow::Result<i32> {
    let cfg = store.load_config();
    let agent = background::agent_path();
    println!("background schedules: {}", if cfg.background_schedules { "on" } else { "off" });
    println!("launchd agent: {} ({})", if agent.exists() { "installed" } else { "not installed" }, agent.display());
    if cfg!(target_os = "macos") {
        println!("loaded: {}", if background::agent_loaded() { "yes" } else { "no" });
    }
    match background::holder(&store.home).filter(|_| background::is_locked(&store.home)) {
        Some((pid, role)) => println!("hub: held by {role} (pid {pid})"),
        None => println!("hub: not running"),
    }
    match background::next_run(store) {
        Some((t, project, title)) => println!("next: {} \"{title}\" in {project}", loom_core::schedule::format_local(t)),
        None => println!("next: nothing scheduled"),
    }
    Ok(0)
}

fn log(msg: &str) {
    // The agent sends stdout to `<home>/logs/background.log`.
    println!("{} {msg}", loom_core::schedule::format_local(loom_core::now()));
}

fn tick(store: &Store, cap: Duration, grace: Duration) -> anyhow::Result<i32> {
    if !store.load_config().background_schedules {
        // Turned off in a way that left the agent behind: nothing runs.
        return Ok(0);
    }
    if background::due_now(store, loom_core::now()).is_empty() {
        return Ok(0);
    }
    let Some(lock) = HubLock::try_acquire(&store.home, background::ROLE_BACKGROUND)? else {
        // The app is open (its own hub fires the schedule) or another tick is still running.
        return Ok(0);
    };
    // Due again under the lock: whoever held it a moment ago may just have fired it.
    let due = background::due_now(store, loom_core::now());
    if due.is_empty() {
        return Ok(0);
    }
    // A request left by an app that has since gone (or got the lock first) is stale.
    let _ = std::fs::remove_file(background::handoff_path(&store.home));
    log(&format!("running {}", due.iter().map(|d| format!("\"{}\" ({})", d.schedule.title, d.project)).collect::<Vec<_>>().join(", ")));

    let (sink, rx) = hub::channel_sink();
    let mut opts = HubOptions::new(&store.home, sink);
    // This process already holds the lock.
    opts.exclusive = false;
    let hub = hub::spawn(opts);

    let started = Instant::now();
    let mut notes: Vec<(String, &'static str, String, String)> = Vec::new();
    let mut quiet_streak = 0;
    let mut handoff_at: Option<Instant> = None;
    let why = loop {
        std::thread::sleep(Duration::from_secs(2));
        hub.send(Command::ReportIdle);
        std::thread::sleep(Duration::from_millis(200));
        let mut idle = None;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                UiEvent::Idle(v) => idle = Some(v),
                UiEvent::Notify { slug, kind, title, body } => notes.push((slug, kind, title, body)),
                _ => {}
            }
        }
        // Quiet three checks in a row (about 7 s): thread reports are batched for a few seconds,
        // so one quiet moment between a thread's finish and the coordinator's turn is not the end.
        quiet_streak = if idle == Some(true) { quiet_streak + 1 } else { 0 };
        let elapsed = started.elapsed();
        if elapsed < Duration::from_secs(5) {
            continue;
        }
        if handoff_at.is_none() && background::handoff_path(&store.home).exists() {
            log("Loom was opened; handing over at the next quiet moment");
            handoff_at = Some(Instant::now());
        }
        if quiet_streak >= 3 {
            break "finished";
        }
        if let Some(t) = handoff_at {
            if idle == Some(true) {
                break "handed over to the app";
            }
            if t.elapsed() >= grace {
                break "handed over to the app (work in flight was interrupted)";
            }
        }
        if elapsed >= cap {
            break "stopped at the time limit (work in flight was interrupted)";
        }
    };
    hub.shutdown();
    drop(lock);
    log(why);
    summarize(store, &due, &notes);
    Ok(0)
}

/// One desktop notification for the run, following each project's notification setting.
fn summarize(store: &Store, due: &[Due], notes: &[(String, &'static str, String, String)]) {
    let mode = |slug: &str| store.load_project(slug).map(|p| p.notifications).unwrap_or_default();
    let wanted: Vec<&(String, &'static str, String, String)> = notes.iter().filter(|(slug, kind, _, _)| wants(mode(slug), kind)).collect();
    let ran: Vec<&Due> = due.iter().filter(|d| mode(&d.slug) != NotifyMode::Off).collect();
    if ran.is_empty() {
        return;
    }
    let subtitle = match ran.as_slice() {
        [one] => format!("Ran \"{}\" while closed", one.schedule.title),
        many => format!("Ran {} scheduled tasks while closed", many.len()),
    };
    let body = match wanted.as_slice() {
        [] => "Nothing needs you right now.".to_owned(),
        [(_, _, title, body)] => format!("{title}: {body}"),
        [(_, _, title, body), rest @ ..] => format!("{title}: {body} (+{} more)", rest.len()),
    };
    post("Loom", &subtitle, &body);
}

/// The app's per-project policy (`loom_app::bridge::wants_notification`), repeated here so
/// `loomctl` does not depend on the UI crate.
fn wants(mode: NotifyMode, kind: &str) -> bool {
    match (mode, kind) {
        (NotifyMode::Off, _) => false,
        (NotifyMode::EveryTurn, _) => true,
        (NotifyMode::Default, "thread_turn") => false,
        (NotifyMode::Default, _) => true,
    }
}

fn post(title: &str, subtitle: &str, body: &str) {
    if !cfg!(target_os = "macos") || !Path::new("/usr/bin/osascript").exists() {
        log(&format!("notification: {subtitle}: {body}"));
        return;
    }
    // Arguments, not interpolation: nothing in a title or body is parsed as AppleScript.
    let _ = loom_engine::proc::output_locked(std::process::Command::new("/usr/bin/osascript").args([
        "-e",
        "on run argv",
        "-e",
        "display notification (item 3 of argv) with title (item 1 of argv) subtitle (item 2 of argv)",
        "-e",
        "end run",
        title,
        subtitle,
        body,
    ]));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifications_follow_the_project_setting() {
        assert!(!wants(NotifyMode::Off, "coordinator"));
        assert!(!wants(NotifyMode::Default, "thread_turn"));
        assert!(wants(NotifyMode::Default, "waiting"));
        assert!(wants(NotifyMode::EveryTurn, "thread_turn"));
    }
}
