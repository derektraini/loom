//! Schedules while Loom is closed.
//!
//! A per-user launchd agent runs `loomctl background tick` once a minute (and at login). The tick
//! reads the schedules on disk and exits at once when nothing is due. When something is due it
//! takes the hub lock, starts a hub without a window, lets the normal schedule path fire (a
//! missed window fires once, never a backlog), waits for the work to go quiet, and stops.
//!
//! Only one hub may own a Loom home at a time: the app and the background runner both hold
//! [`HubLock`]. An app opened during a background run asks it to hand over and waits.

use crate::model::{ProjectStatus, Schedule};
use crate::store::Store;
use anyhow::{Context, Result};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

/// The launchd label, also the plist's file name.
pub const AGENT_LABEL: &str = "dev.loom.schedules";
/// How often launchd starts the tick, in seconds. A tick with nothing due only reads JSON.
pub const TICK_SECS: u32 = 60;

pub const ROLE_APP: &str = "app";
pub const ROLE_BACKGROUND: &str = "background";

fn lock_path(home: &Path) -> PathBuf {
    home.join("hub.lock")
}

/// Present while an app waits for a background run to finish.
pub fn handoff_path(home: &Path) -> PathBuf {
    home.join("hub.handoff")
}

/// Exclusive ownership of a Loom home. Released when dropped or when the process dies.
pub struct HubLock {
    _file: File,
}

impl HubLock {
    /// Take the lock without waiting. `None` if another process holds it.
    pub fn try_acquire(home: &Path, role: &str) -> Result<Option<HubLock>> {
        std::fs::create_dir_all(home).with_context(|| format!("creating {}", home.display()))?;
        let path = lock_path(home);
        let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path).with_context(|| format!("opening {}", path.display()))?;
        // SAFETY: flock on a descriptor we own; LOCK_NB makes it return at once.
        let rc = unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&file), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            return Ok(None);
        }
        let _ = file.set_len(0);
        let _ = file.rewind();
        let _ = writeln!(file, "{} {role}", std::process::id());
        let _ = file.flush();
        Ok(Some(HubLock { _file: file }))
    }
}

/// Who holds the lock, as it wrote itself down: `(pid, role)`. Advisory; `None` if unknown.
pub fn holder(home: &Path) -> Option<(u32, String)> {
    let mut s = String::new();
    File::open(lock_path(home)).ok()?.read_to_string(&mut s).ok()?;
    let (pid, role) = s.trim().split_once(' ')?;
    Some((pid.parse().ok()?, role.to_owned()))
}

/// Is the lock held right now (by anyone, this process included)?
pub fn is_locked(home: &Path) -> bool {
    matches!(HubLock::try_acquire(home, "probe"), Ok(None))
}

/// Take the lock for the app, waiting while a background run (or another Loom) holds it.
/// `say` is called with a plain sentence when waiting starts and every 20 seconds after.
pub fn acquire_waiting(home: &Path, role: &str, say: &dyn Fn(String)) -> Option<HubLock> {
    let mut said: Option<std::time::Instant> = None;
    loop {
        match HubLock::try_acquire(home, role) {
            Ok(Some(lock)) => {
                let _ = std::fs::remove_file(handoff_path(home));
                if said.is_some() {
                    say("The background run finished. Loom is up to date.".into());
                }
                return Some(lock);
            }
            // The folder cannot be locked at all (read-only, missing): run without the lock
            // rather than not at all, as Loom did before the lock existed.
            Err(_) => return None,
            Ok(None) => {}
        }
        let background = holder(home).is_some_and(|(_, r)| r == ROLE_BACKGROUND);
        if background {
            // Re-created every pass: a runner that started in between removes a stale one.
            let _ = std::fs::write(handoff_path(home), std::process::id().to_string());
        }
        if said.is_none_or(|t| t.elapsed().as_secs() >= 20) {
            say(if background {
                "A scheduled task is running in the background. Loom will open your projects as soon as it reaches a safe stopping point (about two minutes at most).".into()
            } else {
                "Another Loom is using this data folder. Waiting for it to quit.".into()
            });
            said = Some(std::time::Instant::now());
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

/// A schedule that is due now, in a project that may run it.
#[derive(Clone, Debug, PartialEq)]
pub struct Due {
    pub slug: String,
    pub project: String,
    pub schedule: Schedule,
}

/// Every enabled schedule of an active project whose next run is at or before `now`.
pub fn due_now(store: &Store, now: i64) -> Vec<Due> {
    let mut out = Vec::new();
    for p in store.list_projects() {
        if p.status != ProjectStatus::Active {
            continue;
        }
        for s in store.schedules(&p.slug) {
            if s.enabled && s.next_run.is_some_and(|n| n <= now) {
                out.push(Due { slug: p.slug.clone(), project: p.name.clone(), schedule: s });
            }
        }
    }
    out
}

/// The soonest upcoming run across active projects: `(when, project name, schedule title)`.
pub fn next_run(store: &Store) -> Option<(i64, String, String)> {
    store
        .list_projects()
        .into_iter()
        .filter(|p| p.status == ProjectStatus::Active)
        .flat_map(|p| store.schedules(&p.slug).into_iter().filter(|s| s.enabled).filter_map(move |s| s.next_run.map(|n| (n, p.name.clone(), s.title))))
        .min_by_key(|(n, _, _)| *n)
}

// ---- the launchd agent ----------------------------------------------------------------------

/// `~/Library/LaunchAgents/dev.loom.schedules.plist`.
pub fn agent_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Library/LaunchAgents").join(format!("{AGENT_LABEL}.plist"))
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The agent's property list: run `loomctl background tick --home <home>` every minute and at
/// login. launchd does not run user agents while nobody is logged in or the Mac sleeps; the
/// first tick afterwards catches up (each missed schedule fires once).
pub fn agent_plist(loomctl: &Path, home: &Path) -> String {
    let log = home.join("logs").join("background.log");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{label}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{bin}</string>
    <string>background</string>
    <string>tick</string>
    <string>--home</string>
    <string>{home}</string>
  </array>
  <key>StartInterval</key><integer>{secs}</integer>
  <key>RunAtLoad</key><true/>
  <key>StandardOutPath</key><string>{log}</string>
  <key>StandardErrorPath</key><string>{log}</string>
</dict>
</plist>
"#,
        label = AGENT_LABEL,
        bin = xml(&loomctl.to_string_lossy()),
        home = xml(&home.to_string_lossy()),
        secs = TICK_SECS,
        log = xml(&log.to_string_lossy()),
    )
}

fn gui_domain() -> String {
    // SAFETY: getuid cannot fail.
    format!("gui/{}", unsafe { libc::getuid() })
}

fn launchctl(args: &[&str]) -> Result<std::process::Output> {
    loom_engine::proc::output_locked(std::process::Command::new("/bin/launchctl").args(args)).context("running launchctl")
}

/// Write the agent and (re)load it. On anything but macOS this only writes the file.
pub fn install_agent(loomctl: &Path, home: &Path) -> Result<PathBuf> {
    anyhow::ensure!(loomctl.exists(), "loomctl was not found at {}", loomctl.display());
    let path = agent_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::create_dir_all(home.join("logs"))?;
    std::fs::write(&path, agent_plist(loomctl, home))?;
    if cfg!(target_os = "macos") {
        let domain = gui_domain();
        // A previous version may be loaded; replacing it needs a bootout first.
        let _ = launchctl(&["bootout", &format!("{domain}/{AGENT_LABEL}")]);
        let out = launchctl(&["bootstrap", &domain, &path.to_string_lossy()])?;
        anyhow::ensure!(out.status.success(), "launchctl bootstrap failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(path)
}

/// Unload and delete the agent. Fine to call when it is not installed.
pub fn uninstall_agent() -> Result<()> {
    if cfg!(target_os = "macos") {
        let _ = launchctl(&["bootout", &format!("{}/{AGENT_LABEL}", gui_domain())]);
    }
    match std::fs::remove_file(agent_path()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// Whether launchd has the agent loaded (always false off macOS).
pub fn agent_loaded() -> bool {
    cfg!(target_os = "macos") && launchctl(&["print", &format!("{}/{AGENT_LABEL}", gui_domain())]).is_ok_and(|o| o.status.success())
}

/// The `loomctl` beside the running executable (inside `Loom.app/Contents/MacOS`, or a cargo
/// target folder).
pub fn sibling_loomctl() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let exe = exe.canonicalize().unwrap_or(exe);
    if exe.file_stem().is_some_and(|s| s == "loomctl") {
        return Some(exe);
    }
    Some(exe.parent()?.join("loomctl")).filter(|p| p.exists())
}

/// Turn background runs on or off: the config flag plus the agent. Returns what was done.
pub fn set_enabled(store: &Store, on: bool, loomctl: Option<&Path>) -> Result<String> {
    let mut cfg = store.load_config();
    if on {
        let bin = loomctl.map(Path::to_path_buf).or_else(sibling_loomctl).context("loomctl was not found next to Loom")?;
        let path = install_agent(&bin, &store.home)?;
        cfg.background_schedules = true;
        store.save_config(&cfg)?;
        Ok(if cfg!(target_os = "macos") { format!("Schedules now run while Loom is closed ({}).", path.display()) } else { format!("Wrote {} (launchd is macOS-only, so nothing was loaded).", path.display()) })
    } else {
        cfg.background_schedules = false;
        store.save_config(&cfg)?;
        uninstall_agent()?;
        Ok("Schedules run only while Loom is open.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Config, Project};

    fn project(slug: &str, status: &str) -> Project {
        let choice = serde_json::json!({"provider": "claude", "model": "haiku", "effort": "low"});
        serde_json::from_value(serde_json::json!({"id": slug, "slug": slug, "name": slug.to_uppercase(), "status": status, "created": 0, "coordinator": choice, "threads": choice})).unwrap()
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("loom-bg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_lock_is_exclusive_and_records_its_holder() {
        let home = tmp("lock");
        let a = HubLock::try_acquire(&home, ROLE_BACKGROUND).unwrap().expect("first lock");
        assert!(HubLock::try_acquire(&home, ROLE_APP).unwrap().is_none(), "a second open of the lock must fail");
        assert!(is_locked(&home));
        assert_eq!(holder(&home), Some((std::process::id(), ROLE_BACKGROUND.to_owned())));
        drop(a);
        // Another test's fork may hold a copy of the descriptor until its exec closes it.
        let t = std::time::Instant::now();
        let _b = loop {
            if let Some(l) = HubLock::try_acquire(&home, ROLE_APP).unwrap() {
                break l;
            }
            assert!(t.elapsed().as_secs() < 5, "the lock outlived its holder");
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert_eq!(holder(&home).map(|h| h.1), Some(ROLE_APP.to_owned()));
    }

    #[test]
    fn an_app_waits_for_a_background_run_and_asks_it_to_hand_over() {
        let home = tmp("wait");
        let bg = HubLock::try_acquire(&home, ROLE_BACKGROUND).unwrap().unwrap();
        let h2 = home.clone();
        let said = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let s2 = said.clone();
        let app = std::thread::spawn(move || acquire_waiting(&h2, ROLE_APP, &|m| s2.lock().unwrap().push(m)).is_some());
        let t = std::time::Instant::now();
        while !handoff_path(&home).exists() {
            assert!(t.elapsed().as_secs() < 5, "the app never asked for a handoff");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        drop(bg);
        assert!(app.join().unwrap());
        assert!(!handoff_path(&home).exists(), "the handoff request is cleared once the app has the lock");
        let said = said.lock().unwrap();
        assert!(said[0].contains("background"), "{said:?}");
        assert!(said.last().unwrap().contains("finished"), "{said:?}");
    }

    #[test]
    fn only_enabled_overdue_schedules_of_active_projects_are_due() {
        let home = tmp("due");
        let store = Store::new(&home);
        store.save_config(&Config::default()).unwrap();
        let sched = |id: &str, enabled: bool, next: Option<i64>| Schedule { id: id.into(), title: id.into(), prompt: "p".into(), cron: "0 9 * * *".into(), enabled, last_run: None, next_run: next };
        for (slug, status) in [("a", "active"), ("b", "paused")] {
            store.save_project(&project(slug, status)).unwrap();
            store.save_schedules(slug, &[sched("due", true, Some(100)), sched("off", false, Some(100)), sched("later", true, Some(500)), sched("never", true, None)]).unwrap();
        }
        let due = due_now(&store, 200);
        assert_eq!(due.iter().map(|d| (d.slug.as_str(), d.schedule.id.as_str())).collect::<Vec<_>>(), vec![("a", "due")]);
        assert_eq!(next_run(&store), Some((100, "A".into(), "due".into())));
        assert!(due_now(&store, 50).is_empty());
    }

    #[test]
    fn the_agent_runs_the_tick_every_minute_with_escaped_paths() {
        let p = agent_plist(Path::new("/Apps/Loom & Co.app/Contents/MacOS/loomctl"), Path::new("/Users/d/Library/Application Support/Loom"));
        assert!(p.contains("<string>/Apps/Loom &amp; Co.app/Contents/MacOS/loomctl</string>"));
        assert!(p.contains("<string>background</string>\n    <string>tick</string>"));
        assert!(p.contains("<key>StartInterval</key><integer>60</integer>"));
        assert!(p.contains("<key>RunAtLoad</key><true/>"));
        assert!(p.contains("Application Support/Loom/logs/background.log"));
        assert!(p.contains(&format!("<string>{AGENT_LABEL}</string>")));
    }
}
